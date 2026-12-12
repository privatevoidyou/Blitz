//! 清理任务：不可变一次性冻结计划（PlanId + FileIdentity）、重复文件幸存者硬断言、
//! 高熵私有目录 + blake3 完整性校验的一次性 UAC worker，以及由主进程统一落盘事务日志。

use crate::exec;
use crate::journal;
use crate::locks;
use crate::model::{
    CleanProgress, CustomRule, DupGroup, DupSurvivor, FrozenFile, FrozenJob, JobItem, JobResult,
    JournalEntry, Plan, SkipEntry,
};
use crate::scan;
use crate::util::{
    has_reparse_ancestor_or_self, has_reparse_existing_ancestor, now_secs, object_identity,
    private_run_dir, random_token_hex, validate_local_abs_path,
};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};

const PLAN_TTL_SECS: u64 = 300;
const MAX_WORKER_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PROGRESS_FILE_BYTES: u64 = 8 * 1024;
const MAX_SKIPPED_DETAILS: usize = 400;

fn is_supported(it: &JobItem) -> bool {
    matches!(it.cat.as_str(), "sys" | "app" | "lnk" | "big" | "agent" | "dup")
}

/// 严格校验删除模式（拒绝任何未知字符串，绝不静默回落到彻底删除）
pub fn validate_delete_mode(mode: &str) -> Result<String, String> {
    match mode {
        "permanent" | "recycle" => Ok(mode.to_string()),
        other => Err(format!("无效的删除模式「{}」（仅支持 permanent 或 recycle），已中止", other)),
    }
}

/// 生成不可变冻结清理计划：记录每个普通文件的唯一卷号/索引/大小/修改时间
pub fn build_frozen_plan(
    items: &[JobItem],
    delete_mode: &str,
    whitelist: &[String],
    custom_rules: &[CustomRule],
    last_dup_groups: &[DupGroup],
) -> Result<(Plan, FrozenJob), String> {
    let mode = validate_delete_mode(delete_mode)?;
    let plan_id = format!("pl_{}", random_token_hex());
    let batch_id = format!("{}_{}", now_secs(), &random_token_hex()[..8]);

    let mut plan = Plan {
        plan_id: plan_id.clone(),
        delete_mode: mode.clone(),
        ..Default::default()
    };
    let mut frozen_files: Vec<FrozenFile> = Vec::new();
    let mut seen_obj: HashSet<(u32, u64)> = HashSet::new();
    let mut empty_recycle_bin = false;
    let mut recycle_bytes = 0u64;
    let mut recycle_items = 0u64;

    // 建立重复文件映射（强绑定扫描期记录的 FileIdentity，拒绝被替换文件）
    let mut path_to_dup_entry: HashMap<String, (&DupGroup, crate::util::FileIdentity)> = HashMap::new();
    for g in last_dup_groups {
        for f in &g.files {
            if let (Ok(clean), Some(fid)) = (validate_local_abs_path(&f.path), f.identity) {
                path_to_dup_entry.insert(clean.to_lowercase(), (g, fid));
            }
        }
    }

    let mut touched_dup_groups: HashSet<String> = HashSet::new();
    let already_elevated = crate::win::is_elevated();
    let app_roots = crate::chat::installed_app_roots_pub();
    let has_non_recycle_items = items.iter().any(|it| !(it.cat == "sys" && it.id == "sys_recycle"));

    for it in items {
        if !is_supported(it) {
            plan.unsupported.push(it.name.clone());
            continue;
        }
        if it.cat == "sys" && it.id == "sys_recycle" {
            if delete_mode == "recycle" && has_non_recycle_items {
                plan.blocked.push((
                    "系统回收站".into(),
                    "当前为「移入回收站」模式，不能与其他清理项同批清空回收站，请单独勾选回收站再清空".into(),
                ));
                continue;
            }
            let (rb_bytes, rb_items) = crate::win::query_recycle_bin();
            if rb_bytes > 0 || rb_items > 0 {
                empty_recycle_bin = true;
                recycle_bytes = rb_bytes;
                recycle_items = rb_items;
                plan.bytes = plan.bytes.saturating_add(rb_bytes);
                plan.files = plan.files.saturating_add(rb_items.max(1));
            }
            continue;
        }
        if it.cat == "agent"
            && (!crate::chat::agent_path_allowed(&it.path)
                || crate::chat::is_installed_app_root(&it.path, &app_roots))
        {
            plan.blocked
                .push((it.path.clone(), "AI 建议路径未通过安全守卫（或与已安装软件重叠），已拒绝".into()));
            continue;
        }
        if it.cat == "big" {
            plan.big_count += 1;
        }
        if it.cat == "dup" {
            plan.dup_count += 1;
        }

        let candidates = scan::files_for_item_with_rules(
            &it.id,
            &it.cat,
            &it.path,
            whitelist,
            custom_rules,
        );
        for (path, _) in candidates {
            let Some(raw) = crate::util::strict_path_string(&path) else {
                plan.blocked
                    .push((path.to_string_lossy().to_string(), "文件名包含非法 UTF-16 字符，已跳过".into()));
                continue;
            };
            let clean = match exec::verify_regular_file_for_delete(&raw, whitelist, None) {
                Ok(c) => c,
                Err(why) => {
                    plan.blocked.push((raw, why));
                    continue;
                }
            };
            let Some(id) = object_identity(Path::new(&clean)) else {
                plan.blocked.push((clean, "无法读取文件唯一索引，已跳过".into()));
                continue;
            };
            if it.cat == "dup" && id.n_links > 1 {
                plan.blocked.push((clean, "该文件存在 NTFS 硬链接，已保守跳过".into()));
                continue;
            }
            if !seen_obj.insert((id.volume_serial, id.file_index)) {
                // 同一物理文件被多个条目/重叠路径命中时只记录一次
                continue;
            }

            let dup_group_key = if it.cat == "dup" {
                match path_to_dup_entry.get(&clean.to_lowercase()) {
                    Some((g, scanned_id)) => {
                        if id.volume_serial != scanned_id.volume_serial
                            || id.file_index != scanned_id.file_index
                            || id.size != scanned_id.size
                            || id.mtime_low != scanned_id.mtime_low
                            || id.mtime_high != scanned_id.mtime_high
                        {
                            seen_obj.remove(&(id.volume_serial, id.file_index));
                            plan.blocked
                                .push((clean, "该重复文件在查重后发生过修改或替换，请重新查重".into()));
                            continue;
                        }
                        let k = format!("{}:{}", g.hash, g.size_bytes);
                        touched_dup_groups.insert(k.clone());
                        Some(k)
                    }
                    None => {
                        seen_obj.remove(&(id.volume_serial, id.file_index));
                        plan.blocked
                            .push((clean, "重复文件快照缺失或已失效，请重新查重后再删".into()));
                        continue;
                    }
                }
            } else {
                None
            };

            if !already_elevated && exec::needs_admin(&clean) {
                plan.needs_admin = true;
            }
            plan.files += 1;
            plan.bytes = plan.bytes.saturating_add(id.size);
            frozen_files.push(FrozenFile {
                path: clean,
                size: id.size,
                identity: id,
                item_id: it.id.clone(),
                item_name: it.name.clone(),
                cat: it.cat.clone(),
                dup_group: dup_group_key,
            });
        }
    }

    // 重复文件硬性不变量：每组必须至少保留 1 个**未出现在本次任何分类待删列表 (`seen_obj`)** 中且与查重期身份一致的幸存副本
    let mut dup_survivors: HashMap<String, Vec<DupSurvivor>> = HashMap::new();
    let mut rejected_groups: HashSet<String> = HashSet::new();
    for g in last_dup_groups {
        let gkey = format!("{}:{}", g.hash, g.size_bytes);
        if !touched_dup_groups.contains(&gkey) {
            continue;
        }
        let mut survivors = Vec::new();
        for f in &g.files {
            let (Ok(clean), Some(scanned_id)) = (validate_local_abs_path(&f.path), f.identity) else {
                continue;
            };
            let p = Path::new(&clean);
            if has_reparse_ancestor_or_self(p) {
                continue;
            }
            let Some(id) = object_identity(p) else {
                continue;
            };
            if id.volume_serial != scanned_id.volume_serial
                || id.file_index != scanned_id.file_index
                || id.size != g.size_bytes
                || id.mtime_low != scanned_id.mtime_low
                || id.mtime_high != scanned_id.mtime_high
            {
                continue;
            }
            if !seen_obj.contains(&(id.volume_serial, id.file_index)) {
                survivors.push(DupSurvivor {
                    path: clean,
                    identity: id,
                });
            }
        }
        if survivors.is_empty() {
            rejected_groups.insert(gkey);
        } else {
            dup_survivors.insert(gkey, survivors);
        }
    }

    if !rejected_groups.is_empty() {
        let mut kept = Vec::with_capacity(frozen_files.len());
        for f in frozen_files {
            if let Some(ref gk) = f.dup_group {
                if rejected_groups.contains(gk) {
                    plan.files = plan.files.saturating_sub(1);
                    plan.bytes = plan.bytes.saturating_sub(f.size);
                    plan.blocked.push((
                        f.path,
                        "安全拦截：每组重复文件必须至少保留 1 份完好副本，已整组取消删除".into(),
                    ));
                    continue;
                }
            }
            kept.push(f);
        }
        frozen_files = kept;
    }

    plan.requires_ack = plan.big_count > 0 || plan.dup_count > 0;
    let frozen = FrozenJob {
        plan_id,
        batch_id,
        created_at: now_secs(),
        delete_mode: mode,
        needs_admin: plan.needs_admin,
        requires_ack: plan.requires_ack,
        whitelist: whitelist.to_vec(),
        empty_recycle_bin,
        recycle_bytes,
        recycle_items,
        files: frozen_files,
        dup_survivors,
    };
    Ok((plan, frozen))
}

fn file_basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string()
}

fn push_skip(res: &mut JobResult, entry: SkipEntry) {
    match entry.kind.as_str() {
        "in_use" => res.skipped_in_use = res.skipped_in_use.saturating_add(1),
        "no_permission" => res.skipped_no_permission = res.skipped_no_permission.saturating_add(1),
        _ => res.skipped_changed = res.skipped_changed.saturating_add(1),
    }
    if res.skipped_items.len() < MAX_SKIPPED_DETAILS {
        res.skipped_items.push(entry);
    }
}

/// 严格按冻结快照执行删除（`write_journal` 仅在发起操作的主进程置为 true）
#[cfg(test)]
pub fn execute_frozen_job(job: &FrozenJob, elevated: bool, write_journal: bool) -> JobResult {
    execute_frozen_job_with_progress(job, elevated, write_journal, &mut |_| {})
}

pub fn execute_frozen_job_with_progress(
    job: &FrozenJob,
    elevated: bool,
    write_journal: bool,
    emit: &mut dyn FnMut(CleanProgress),
) -> JobResult {
    let mut res = JobResult {
        batch_id: job.batch_id.clone(),
        elevated,
        ..Default::default()
    };
    let mode = match validate_delete_mode(&job.delete_mode) {
        Ok(m) => m,
        Err(e) => {
            res.error = e;
            return res;
        }
    };
    if now_secs().saturating_sub(job.created_at) > PLAN_TTL_SECS {
        res.error = "清理确认计划已过期（超过 5 分钟），请重新点击一键清理核对".into();
        return res;
    }

    let total_files = job
        .files
        .len()
        .saturating_add(if job.empty_recycle_bin {
            job.recycle_items.max(1) as usize
        } else {
            0
        }) as u64;
    let mut done_files = 0u64;
    let mut freed_bytes = 0u64;
    let mut skipped_files = 0u64;
    let mut completed_ids: Vec<String> = Vec::new();

    // 二次核验重复文件组的幸存副本是否依然完好，且不在本次任何分类待删对象集合内
    let scheduled_objs: HashSet<(u32, u64)> = job
        .files
        .iter()
        .map(|f| (f.identity.volume_serial, f.identity.file_index))
        .collect();
    let mut invalid_groups: HashSet<String> = HashSet::new();
    for (gkey, survivors) in &job.dup_survivors {
        let alive = survivors.iter().any(|s| {
            if scheduled_objs.contains(&(s.identity.volume_serial, s.identity.file_index)) {
                return false;
            }
            let p = Path::new(&s.path);
            !has_reparse_ancestor_or_self(p)
                && object_identity(p)
                    .map(|cur| {
                        cur.volume_serial == s.identity.volume_serial
                            && cur.file_index == s.identity.file_index
                            && cur.size == s.identity.size
                            && cur.mtime_low == s.identity.mtime_low
                            && cur.mtime_high == s.identity.mtime_high
                    })
                    .unwrap_or(false)
        });
        if !alive {
            invalid_groups.insert(gkey.clone());
        }
    }

    // 按原始条目分组执行，保持清晰的批次日志
    let mut order: Vec<(String, String, String)> = Vec::new();
    let mut grouped: HashMap<String, Vec<&FrozenFile>> = HashMap::new();
    for f in &job.files {
        if let Some(ref gk) = f.dup_group {
            if invalid_groups.contains(gk) {
                push_skip(
                    &mut res,
                    SkipEntry {
                        path: f.path.clone(),
                        reason: "预留的重复文件副本刚有变动，已安全跳过整组".into(),
                        kind: "changed".into(),
                    },
                );
                done_files = done_files.saturating_add(1);
                skipped_files = skipped_files.saturating_add(1);
                continue;
            }
        }
        if !grouped.contains_key(&f.item_id) {
            order.push((f.item_id.clone(), f.item_name.clone(), f.cat.clone()));
        }
        grouped.entry(f.item_id.clone()).or_default().push(f);
    }

    let time = now_secs();
    if job.empty_recycle_bin {
        let rb_total = job.recycle_items.max(1);
        emit(CleanProgress {
            phase: "recycle".into(),
            item_id: "sys_recycle".into(),
            item_name: "回收站垃圾".into(),
            item_done_files: 0,
            item_total_files: rb_total,
            item_freed_bytes: 0,
            completed_ids: completed_ids.clone(),
            done_files,
            total_files,
            freed_bytes,
            skipped_files,
            current_file: "正在清空系统回收站…".into(),
        });
        let mut rb_cleared_bytes = 0u64;
        match crate::win::empty_recycle_bin() {
            Ok((bytes, items)) => {
                let cleared_bytes = if bytes > 0 { bytes } else { job.recycle_bytes };
                let cleared_items = if items > 0 { items } else { job.recycle_items };
                rb_cleared_bytes = cleared_bytes;
                res.deleted_files = res.deleted_files.saturating_add(cleared_items);
                res.deleted_bytes = res.deleted_bytes.saturating_add(cleared_bytes);
                done_files = done_files.saturating_add(rb_total);
                freed_bytes = freed_bytes.saturating_add(cleared_bytes);
                res.entries.push(JournalEntry {
                    batch_id: job.batch_id.clone(),
                    time,
                    item_id: "sys_recycle".into(),
                    item_name: "回收站垃圾".into(),
                    cat: "sys".into(),
                    files: cleared_items,
                    bytes: cleared_bytes,
                    skipped: 0,
                    failed: 0,
                    elevated,
                    delete_mode: "permanent".into(),
                    sample: vec!["已通过系统回收站接口清空".into()],
                });
            }
            Err(e) => {
                done_files = done_files.saturating_add(rb_total);
                res.failed.push(("系统回收站".into(), e));
            }
        }
        completed_ids.push("sys_recycle".into());
        emit(CleanProgress {
            phase: "cleaning".into(),
            item_id: "sys_recycle".into(),
            item_name: "回收站垃圾".into(),
            item_done_files: rb_total,
            item_total_files: rb_total,
            item_freed_bytes: rb_cleared_bytes,
            completed_ids: completed_ids.clone(),
            done_files,
            total_files,
            freed_bytes,
            skipped_files,
            current_file: String::new(),
        });
    }

    for (item_id, item_name, cat) in order {
        let Some(list) = grouped.get(&item_id) else {
            continue;
        };
        let sizes: HashMap<String, u64> = list.iter().map(|f| (f.path.clone(), f.size)).collect();
        let targets: Vec<(String, Option<crate::util::FileIdentity>)> =
            list.iter().map(|f| (f.path.clone(), Some(f.identity))).collect();
        let item_total_files = list.len() as u64;
        let mut item_done_files = 0u64;
        let mut item_freed_bytes = 0u64;

        emit(CleanProgress {
            phase: "cleaning".into(),
            item_id: item_id.clone(),
            item_name: item_name.clone(),
            item_done_files: 0,
            item_total_files,
            item_freed_bytes: 0,
            completed_ids: completed_ids.clone(),
            done_files,
            total_files,
            freed_bytes,
            skipped_files,
            current_file: list.first().map(|f| file_basename(&f.path)).unwrap_or_default(),
        });
        let mut last_tick = Instant::now();

        let mut on_step = |path: &str, deleted: bool, skipped: bool| {
            done_files = done_files.saturating_add(1);
            item_done_files = item_done_files.saturating_add(1);
            if deleted {
                let sz = sizes.get(path).copied().unwrap_or(0);
                freed_bytes = freed_bytes.saturating_add(sz);
                item_freed_bytes = item_freed_bytes.saturating_add(sz);
            } else if skipped {
                skipped_files = skipped_files.saturating_add(1);
            }
            if last_tick.elapsed().as_millis() >= 55 || item_done_files >= item_total_files {
                emit(CleanProgress {
                    phase: "cleaning".into(),
                    item_id: item_id.clone(),
                    item_name: item_name.clone(),
                    item_done_files,
                    item_total_files,
                    item_freed_bytes,
                    completed_ids: completed_ids.clone(),
                    done_files,
                    total_files,
                    freed_bytes,
                    skipped_files,
                    current_file: file_basename(path),
                });
                last_tick = Instant::now();
            }
        };

        let outcome = if mode == "recycle" {
            exec::delete_to_recycle_bin_checked_with_progress(&targets, &job.whitelist, &mut on_step)
        } else {
            exec::delete_permanently_checked_with_progress(&targets, &job.whitelist, &mut on_step)
        };

        let deleted_bytes: u64 = outcome
            .deleted
            .iter()
            .map(|p| sizes.get(p).copied().unwrap_or(0))
            .sum();
        let skipped_cnt = outcome.skipped.len() as u64;
        res.deleted_files += outcome.deleted.len() as u64;
        res.deleted_bytes = res.deleted_bytes.saturating_add(deleted_bytes);
        for sk in outcome.skipped {
            push_skip(&mut res, sk);
        }
        res.failed.extend(outcome.failed.iter().cloned());
        completed_ids.push(item_id.clone());

        emit(CleanProgress {
            phase: "cleaning".into(),
            item_id: item_id.clone(),
            item_name: item_name.clone(),
            item_done_files: item_total_files,
            item_total_files,
            item_freed_bytes: deleted_bytes,
            completed_ids: completed_ids.clone(),
            done_files,
            total_files,
            freed_bytes: res.deleted_bytes,
            skipped_files,
            current_file: String::new(),
        });

        res.entries.push(JournalEntry {
            batch_id: job.batch_id.clone(),
            time,
            item_id,
            item_name,
            cat,
            files: outcome.deleted.len() as u64,
            bytes: deleted_bytes,
            skipped: skipped_cnt,
            failed: outcome.failed.len() as u64,
            elevated,
            delete_mode: mode.clone(),
            sample: outcome.deleted.iter().take(20).cloned().collect(),
        });
    }

    // 仅存在真实异常时再调用 Restart Manager 查占用，避免常规静默跳过在末尾空等
    let mut probe_paths: Vec<String> = res
        .failed
        .iter()
        .map(|(p, _)| p.clone())
        .filter(|p| p != "-")
        .take(200)
        .collect();
    if !probe_paths.is_empty() {
        probe_paths.dedup();
        res.locked_by = locks::processes_using(&probe_paths);
    }

    if write_journal {
        if let Err(e) = journal::append(&res.entries) {
            res.error = format!("清理已执行，但写入清理记录失败：{e}");
        }
    }
    emit(CleanProgress {
        phase: "done".into(),
        item_id: String::new(),
        item_name: "清理完成".into(),
        item_done_files: 0,
        item_total_files: 0,
        item_freed_bytes: 0,
        completed_ids,
        done_files: total_files,
        total_files,
        freed_bytes: res.deleted_bytes,
        skipped_files,
        current_file: String::new(),
    });
    res
}

/// 提权子进程侧单句柄进度写入器：启动时以 create_new + 禁止跟踪重解析点打开一次，后续仅覆写该句柄（零 TOCTOU）
struct ProgressWriter {
    file: std::fs::File,
    last_emit: Instant,
    last_item_id: String,
    last_completed: usize,
}

impl ProgressWriter {
    fn create(path: &str) -> Option<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        const FILE_SHARE_DELETE: u32 = 0x0000_0004;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let p = Path::new(path);
        if has_reparse_existing_ancestor(p) {
            return None;
        }
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(p)
            .ok()?;
        Some(Self {
            file,
            last_emit: Instant::now() - Duration::from_secs(1),
            last_item_id: String::new(),
            last_completed: 0,
        })
    }

    fn write(&mut self, progress: &CleanProgress) {
        use std::io::Seek;
        let force = progress.phase != "cleaning"
            || progress.item_id != self.last_item_id
            || progress.completed_ids.len() != self.last_completed
            || progress.done_files >= progress.total_files;
        if !force && self.last_emit.elapsed().as_millis() < 55 {
            return;
        }
        if let Ok(bytes) = serde_json::to_vec(progress) {
            if bytes.len() as u64 <= MAX_PROGRESS_FILE_BYTES
                && self.file.seek(std::io::SeekFrom::Start(0)).is_ok()
                && self.file.write_all(&bytes).is_ok()
            {
                let _ = self.file.set_len(bytes.len() as u64);
                self.last_emit = Instant::now();
                self.last_item_id = progress.item_id.clone();
                self.last_completed = progress.completed_ids.len();
            }
        }
    }
}

fn read_progress_snapshot(path: &Path) -> Option<CleanProgress> {
    if has_reparse_ancestor_or_self(path) {
        return None;
    }
    let md = std::fs::symlink_metadata(path).ok()?;
    if !md.file_type().is_file() || md.len() == 0 || md.len() > MAX_PROGRESS_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// 安全的 UAC 提权 worker 调用：私有目录 + 128-bit 随机独占文件 + blake3 命令行哈希锁定 + 退出码校验
pub fn invoke_elevated_worker(flag: &str, payload: &[u8]) -> Result<Vec<u8>, String> {
    invoke_elevated_worker_with_progress(flag, payload, None)
}

fn invoke_elevated_worker_with_progress(
    flag: &str,
    payload: &[u8],
    mut on_progress: Option<&mut dyn FnMut(CleanProgress)>,
) -> Result<Vec<u8>, String> {
    let dir = private_run_dir()?;
    let nonce = random_token_hex();
    let req_path: PathBuf = dir.join(format!("req-{nonce}.json"));
    let res_path: PathBuf = dir.join(format!("res-{nonce}.json"));
    let prog_path: Option<PathBuf> = on_progress
        .as_ref()
        .map(|_| dir.join(format!("prog-{nonce}.json")));
    let sha = blake3::hash(payload).to_hex().to_string();

    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&req_path)
            .map_err(|e| format!("独占创建提权请求失败：{e}"))?;
        f.write_all(payload)
            .and_then(|_| f.sync_all())
            .map_err(|e| {
                let _ = std::fs::remove_file(&req_path);
                format!("写入提权请求失败：{e}")
            })?;
    }

    let exe = std::env::current_exe().map_err(|e| {
        let _ = std::fs::remove_file(&req_path);
        e.to_string()
    })?;
    let params = if let Some(ref pp) = prog_path {
        format!(
            "{} \"{}\" \"{}\" \"{}\" \"{}\"",
            flag,
            req_path.display(),
            res_path.display(),
            sha,
            pp.display()
        )
    } else {
        format!(
            "{} \"{}\" \"{}\" \"{}\"",
            flag,
            req_path.display(),
            res_path.display(),
            sha
        )
    };

    let verb: Vec<u16> = "runas".encode_utf16().chain(Some(0)).collect();
    let file: Vec<u16> = exe.to_string_lossy().encode_utf16().chain(Some(0)).collect();
    let args: Vec<u16> = params.encode_utf16().chain(Some(0)).collect();

    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = PCWSTR(verb.as_ptr());
    info.lpFile = PCWSTR(file.as_ptr());
    info.lpParameters = PCWSTR(args.as_ptr());
    info.nShow = 0;

    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        let _ = std::fs::remove_file(&req_path);
        if let Some(ref pp) = prog_path {
            let _ = std::fs::remove_file(pp);
        }
        return Err(format!("已取消管理员授权或启动失败：{e}"));
    }

    let h: HANDLE = info.hProcess;
    let mut exit_code: u32 = 1;
    if !h.is_invalid() {
        let wait_rc = if let (Some(ref pp), Some(cb)) = (&prog_path, on_progress.as_deref_mut()) {
            loop {
                let rc = unsafe { WaitForSingleObject(h, 75) };
                if let Some(snap) = read_progress_snapshot(pp) {
                    cb(snap);
                }
                if rc != WAIT_TIMEOUT {
                    break rc;
                }
            }
        } else {
            unsafe { WaitForSingleObject(h, INFINITE) }
        };
        let got_code = unsafe { GetExitCodeProcess(h, &mut exit_code) };
        unsafe {
            let _ = CloseHandle(h);
        }
        if wait_rc != WAIT_OBJECT_0 || got_code.is_err() {
            let _ = std::fs::remove_file(&req_path);
            let _ = std::fs::remove_file(&res_path);
            if let Some(ref pp) = prog_path {
                let _ = std::fs::remove_file(pp);
            }
            return Err("无法确认提权子进程退出状态，请刷新界面核对实际磁盘状态".into());
        }
    }

    let _ = std::fs::remove_file(&req_path);
    if let Some(ref pp) = prog_path {
        let _ = std::fs::remove_file(pp);
    }
    if has_reparse_ancestor_or_self(&res_path) {
        let _ = std::fs::remove_file(&res_path);
        return Err("提权结果文件为非法链接，已拒绝读取".into());
    }
    let out = std::fs::read(&res_path).map_err(|e| {
        format!("提权进程结束（退出码 {exit_code}），读取结果失败：{e}")
    })?;
    let _ = std::fs::remove_file(&res_path);
    if exit_code != 0 {
        return Err(format!("提权子进程异常退出（退出码 {exit_code}）"));
    }
    Ok(out)
}

/// 提权子进程侧读取并验证请求文件 blake3 摘要（防止 UAC 批准后被篡改）
pub fn read_verified_worker_request(req_path: &str, expected_sha: &str) -> Result<Vec<u8>, String> {
    if expected_sha.len() != 64 || !expected_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("缺少合法的请求完整性摘要".into());
    }
    let p = Path::new(req_path);
    if has_reparse_ancestor_or_self(p) {
        return Err("请求文件路径包含重解析点，已拒绝".into());
    }
    let md = std::fs::symlink_metadata(p).map_err(|_| "无法访问请求文件".to_string())?;
    if !md.file_type().is_file() || md.len() > MAX_WORKER_FILE_BYTES {
        return Err("请求文件类型或大小异常".into());
    }
    let bytes = std::fs::read(p).map_err(|e| format!("读取请求失败：{e}"))?;
    let actual = blake3::hash(&bytes).to_hex().to_string();
    if actual != expected_sha.to_lowercase() {
        return Err("安全拦截：请求文件完整性摘要不匹配，已拒绝执行".into());
    }
    Ok(bytes)
}

/// 提权子进程独占写出结果文件（拒绝覆盖任何已有文件或符号链接；失败必须返回 Err 以便非零退出）
pub fn write_worker_response_exclusive(res_path: &str, data: &[u8]) -> Result<(), String> {
    let p = Path::new(res_path);
    if has_reparse_existing_ancestor(p) {
        return Err("结果文件父目录包含重解析点".into());
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(p)
        .map_err(|e| format!("独占创建结果文件失败：{e}"))?;
    f.write_all(data)
        .and_then(|_| f.sync_all())
        .map_err(|e| format!("写入结果文件失败：{e}"))
}

pub fn worker_entry(
    job_path: &str,
    result_path: &str,
    expected_sha: &str,
    progress_path: Option<&str>,
) {
    let mut pw = progress_path.and_then(ProgressWriter::create);
    let result = match read_verified_worker_request(job_path, expected_sha)
        .and_then(|b| serde_json::from_slice::<FrozenJob>(&b).map_err(|e| e.to_string()))
    {
        // 日志不在此写入（防止跨账号 UAC 写入管理员 %APPDATA%），返回给发起主进程落盘
        Ok(job) => execute_frozen_job_with_progress(&job, true, false, &mut |p| {
            if let Some(ref mut w) = pw {
                w.write(&p);
            }
        }),
        Err(e) => JobResult {
            error: e,
            ..Default::default()
        },
    };
    drop(pw);
    let bytes = serde_json::to_vec(&result).unwrap_or_else(|_| b"{}".to_vec());
    if write_worker_response_exclusive(result_path, &bytes).is_err() {
        std::process::exit(2);
    }
}

pub fn run_frozen_cleanup_with_progress(
    mut job: FrozenJob,
    emit: &mut dyn FnMut(CleanProgress),
) -> Result<JobResult, String> {
    if job.files.is_empty() && !job.empty_recycle_bin {
        return Err("计划中没有可执行的文件".into());
    }
    let already_elevated = crate::win::is_elevated();
    if job.needs_admin && !already_elevated {
        let do_recycle = job.empty_recycle_bin;
        let rb_bytes = job.recycle_bytes;
        let rb_items = job.recycle_items;
        let total_files = job
            .files
            .len()
            .saturating_add(if do_recycle { rb_items.max(1) as usize } else { 0 }) as u64;
        // 回收站始终在发起操作的当前用户上下文清空，且必须先于其他文件清理，防止刚回收的新文件被一并清空
        job.empty_recycle_bin = false;
        let mut res = JobResult {
            batch_id: job.batch_id.clone(),
            ..Default::default()
        };
        if do_recycle && (job.delete_mode != "recycle" || job.files.is_empty()) {
            let rb_only = FrozenJob {
                batch_id: job.batch_id.clone(),
                created_at: now_secs(),
                delete_mode: job.delete_mode.clone(),
                empty_recycle_bin: true,
                recycle_bytes: rb_bytes,
                recycle_items: rb_items,
                ..Default::default()
            };
            let rb_res = execute_frozen_job_with_progress(&rb_only, false, false, &mut |mut p| {
                p.total_files = total_files;
                emit(p);
            });
            res.deleted_files = res.deleted_files.saturating_add(rb_res.deleted_files);
            res.deleted_bytes = res.deleted_bytes.saturating_add(rb_res.deleted_bytes);
            res.entries.extend(rb_res.entries);
            res.failed.extend(rb_res.failed);
            if res.error.is_empty() && !rb_res.error.is_empty() {
                res.error = rb_res.error;
            }
        }
        if !job.files.is_empty() {
            emit(CleanProgress {
                phase: "elevating".into(),
                item_id: String::new(),
                item_name: "等待管理员授权".into(),
                item_done_files: 0,
                item_total_files: 0,
                item_freed_bytes: 0,
                completed_ids: if do_recycle { vec!["sys_recycle".into()] } else { Vec::new() },
                done_files: if do_recycle { rb_items.max(1) } else { 0 },
                total_files,
                freed_bytes: res.deleted_bytes,
                skipped_files: 0,
                current_file: "请在系统弹窗中点击「是」继续清理".into(),
            });
            let payload = serde_json::to_vec(&job).map_err(|e| e.to_string())?;
            let base_done = if do_recycle { rb_items.max(1) } else { 0 };
            let base_freed = res.deleted_bytes;
            let raw = invoke_elevated_worker_with_progress("--worker", &payload, Some(&mut |mut p| {
                if do_recycle && !p.completed_ids.iter().any(|x| x == "sys_recycle") {
                    p.completed_ids.insert(0, "sys_recycle".into());
                }
                p.done_files = base_done.saturating_add(p.done_files);
                p.freed_bytes = base_freed.saturating_add(p.freed_bytes);
                p.total_files = total_files;
                emit(p);
            }))?;
            let worker_res: JobResult =
                serde_json::from_slice(&raw).map_err(|e| format!("解析提权执行结果失败：{e}"))?;
            res.deleted_files = res.deleted_files.saturating_add(worker_res.deleted_files);
            res.deleted_bytes = res.deleted_bytes.saturating_add(worker_res.deleted_bytes);
            res.skipped_in_use = res.skipped_in_use.saturating_add(worker_res.skipped_in_use);
            res.skipped_no_permission = res
                .skipped_no_permission
                .saturating_add(worker_res.skipped_no_permission);
            res.skipped_changed = res.skipped_changed.saturating_add(worker_res.skipped_changed);
            res.locked_by.extend(worker_res.locked_by);
            res.entries.extend(worker_res.entries);
            res.failed.extend(worker_res.failed);
            if res.error.is_empty() && !worker_res.error.is_empty() {
                res.error = worker_res.error;
            }
        }
        if let Err(e) = journal::append(&res.entries) {
            if res.error.is_empty() {
                res.error = format!("写入清理记录失败：{e}");
            }
        }
        Ok(res)
    } else {
        Ok(execute_frozen_job_with_progress(&job, already_elevated, true, emit))
    }
}

pub fn open_recycle_bin() -> Result<(), String> {
    let verb: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
    let file: Vec<u16> = "shell:RecycleBinFolder".encode_utf16().chain(Some(0)).collect();
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.lpVerb = PCWSTR(verb.as_ptr());
    info.lpFile = PCWSTR(file.as_ptr());
    info.nShow = 1;
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_delete_mode() {
        assert!(validate_delete_mode("permanent").is_ok());
        assert!(validate_delete_mode("recycle").is_ok());
        assert!(validate_delete_mode("trash").is_err());
        assert!(validate_delete_mode("").is_err());
    }

    #[test]
    fn frozen_plan_skips_modified_file_and_keeps_journal_untouched() {
        let dir = std::env::temp_dir().join(format!("cleaner-job-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let f1 = dir.join("ok.bin");
        let f2 = dir.join("changed.bin");
        std::fs::write(&f1, vec![1u8; 2048]).unwrap();
        std::fs::write(&f2, vec![2u8; 2048]).unwrap();

        let items = vec![
            JobItem {
                id: "big_1".into(),
                name: "ok".into(),
                cat: "big".into(),
                path: f1.to_string_lossy().to_string(),
            },
            JobItem {
                id: "big_2".into(),
                name: "changed".into(),
                cat: "big".into(),
                path: f2.to_string_lossy().to_string(),
            },
        ];
        let (plan, frozen) = build_frozen_plan(&items, "permanent", &[], &[], &[]).unwrap();
        assert_eq!(plan.files, 2);
        assert!(plan.requires_ack);

        // 预览后改动 f2
        std::fs::write(&f2, vec![9u8; 4096]).unwrap();

        let res = execute_frozen_job(&frozen, false, false);
        assert_eq!(res.deleted_files, 1);
        assert!(!f1.exists());
        assert!(f2.exists(), "预览后被改动的文件必须保守跳过");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dup_plan_blocks_deleting_all_copies() {
        let dir = std::env::temp_dir().join(format!("cleaner-dupsafe-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.bin");
        let b = dir.join("b.bin");
        std::fs::write(&a, b"same-content").unwrap();
        std::fs::write(&b, b"same-content").unwrap();
        let group = DupGroup {
            hash: "abc".into(),
            size_bytes: 12,
            size_text: "12 B".into(),
            wasted_bytes: 12,
            files: vec![
                crate::model::DupFile {
                    path: a.to_string_lossy().to_string(),
                    name: "a.bin".into(),
                    dir: dir.to_string_lossy().to_string(),
                    modified: "今天".into(),
                    modified_ts: 1,
                    keep_suggested: true,
                    identity: object_identity(&a),
                },
                crate::model::DupFile {
                    path: b.to_string_lossy().to_string(),
                    name: "b.bin".into(),
                    dir: dir.to_string_lossy().to_string(),
                    modified: "今天".into(),
                    modified_ts: 2,
                    keep_suggested: false,
                    identity: object_identity(&b),
                },
            ],
        };
        let items = vec![
            JobItem { id: "d1".into(), name: "a.bin".into(), cat: "dup".into(), path: a.to_string_lossy().to_string() },
            JobItem { id: "d2".into(), name: "b.bin".into(), cat: "dup".into(), path: b.to_string_lossy().to_string() },
        ];
        let (plan, _) = build_frozen_plan(&items, "permanent", &[], &[], &[group.clone()]).unwrap();
        assert_eq!(plan.files, 0, "企图删除重复组全量副本时必须拦截整组");

        // 混合批次企图一个以 dup、另一个以 big 删光全部副本时同样必须拦截 dup
        let mixed = vec![
            JobItem { id: "d1".into(), name: "a.bin".into(), cat: "dup".into(), path: a.to_string_lossy().to_string() },
            JobItem { id: "big_1".into(), name: "b.bin".into(), cat: "big".into(), path: b.to_string_lossy().to_string() },
        ];
        let (mixed_plan, mixed_frozen) = build_frozen_plan(&mixed, "permanent", &[], &[], &[group]).unwrap();
        assert_eq!(mixed_plan.files, 1);
        assert!(mixed_frozen.files.iter().all(|f| f.cat != "dup"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_hash_rejects_tampering() {
        let dir = std::env::temp_dir().join(format!("cleaner-sha-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let req = dir.join("req.json");
        let orig = b"{\"ok\":true}";
        let sha = blake3::hash(orig).to_hex().to_string();
        std::fs::write(&req, b"{\"ok\":false}").unwrap();
        assert!(read_verified_worker_request(&req.to_string_lossy(), &sha).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
