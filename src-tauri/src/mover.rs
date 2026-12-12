//! 软件搬家引擎：基于 NTFS 目录联接（Junction）的保守五步事务流
//! ① 全树安全预检（拒绝嵌套重解析点/云占位/硬链接/非法 UTF-16）→ 独占 staging 目录复制
//! ② 双向文件计数 + 大小 + blake3（≤512 MB 全量哈希）校验
//! ③ 切流前二次严格占用锁检测 → 原子发布目标 + 原目录无覆盖改名 .cleaner-old-<ts>
//! ④ 原路径创建 NTFS Junction 指回目标（失败回滚并仅清理本次独占创建的目录）
//! ⑤ 仅在发起主进程原子落盘搬家台账；还原阶段零破坏性删除，保留改名副本且绝不丢弃观察期新增变更。

use crate::exec;
use crate::job;
use crate::locks;
use crate::model::{MovePreflight, MoveProgress, MoveRecord, MoveWorkerRequest, MoveWorkerResponse};
use crate::util::{
    atomic_write_bytes, canonical_key, has_reparse_ancestor_or_self, has_reparse_existing_ancestor,
    is_cloud_attr, is_fixed_drive_letter, is_in_sync_root, is_reparse_point, is_whitelisted,
    now_secs, object_identity, path_has_component_prefix, random_token_hex,
    remove_reparse_dir_only, rename_no_replace, safe_remove_dir_no_follow, strict_path_string,
    validate_local_abs_path, FileIdentity,
};
use crate::win;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const SAMPLE_CHUNK: usize = 64 * 1024;
const FULL_TREE_HASH_LIMIT: u64 = 512 * 1024 * 1024;
const FULL_FILE_HASH_LIMIT: u64 = 4 * 1024 * 1024;
const MAX_SAMPLE_FILES: usize = 128;
const COPY_BUF_LEN: usize = 256 * 1024;
const MIN_HEADROOM_BYTES: u64 = 128 * 1024 * 1024;

fn records_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("cleaner")
        .join("moves.json")
}

fn load_raw_records() -> Vec<MoveRecord> {
    load_raw_records_strict().unwrap_or_default()
}

fn load_raw_records_strict() -> Result<Vec<MoveRecord>, String> {
    let p = records_path();
    if !p.exists() {
        return Ok(vec![]);
    }
    if has_reparse_ancestor_or_self(&p) {
        return Err("搬家台账路径包含重解析点，已拒绝读写".into());
    }
    let txt = std::fs::read_to_string(&p).map_err(|e| format!("读取搬家台账失败：{e}"))?;
    if txt.trim().is_empty() {
        return Ok(vec![]);
    }
    serde_json::from_str(&txt).map_err(|e| format!("搬家台账 JSON 损坏，已保守中止避免覆盖：{e}"))
}

fn save_raw_records(list: &[MoveRecord]) -> Result<(), String> {
    let p = records_path();
    let txt = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    atomic_write_bytes(&p, txt.as_bytes()).map_err(|e| format!("保存搬家台账失败：{e}"))
}

fn norm_clean_lower(p: &Path) -> String {
    let raw = p.to_string_lossy().replace('/', "\\");
    let stripped = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix(r"\??\"))
        .unwrap_or(&raw);
    stripped.trim_end_matches('\\').to_lowercase()
}

fn verify_junction_points_to(
    src: &Path,
    dst: &Path,
    rec: Option<&MoveRecord>,
    require_recorded_id: bool,
) -> Result<(), String> {
    let src_parent = src.parent().ok_or_else(|| "原路径缺少父目录".to_string())?;
    if has_reparse_ancestor_or_self(src_parent) {
        return Err("原路径父目录包含重解析点，已拒绝操作".into());
    }
    let src_md = std::fs::symlink_metadata(src).map_err(|_| "原路径不存在或无法访问".to_string())?;
    if (src_md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
        return Err("原路径已不是 NTFS 目录联接".into());
    }
    let resolved = junction::get_target(src)
        .map_err(|e| format!("无法读取原路径目录联接指向（可能已损坏）：{e}"))?;
    let res_norm = norm_clean_lower(&resolved);
    let dst_norm = norm_clean_lower(dst);
    if res_norm != dst_norm {
        return Err(format!(
            "原路径目录联接实际指向「{}」，与台账记录「{}」不一致，已中止",
            resolved.display(),
            dst.display()
        ));
    }
    if has_reparse_ancestor_or_self(dst) {
        return Err("目标路径包含重解析点，已中止".into());
    }
    let dst_md = std::fs::symlink_metadata(dst).map_err(|_| "目标目录不存在或无法访问".to_string())?;
    if !dst_md.file_type().is_dir() {
        return Err("目标路径不是有效目录".into());
    }
    let res_id = object_identity(&resolved).ok_or_else(|| "无法读取联接目标身份标识".to_string())?;
    let dst_id = object_identity(dst).ok_or_else(|| "无法读取目标目录身份标识".to_string())?;
    if res_id.volume_serial != dst_id.volume_serial || res_id.file_index != dst_id.file_index {
        return Err("联接目标与台账目标目录不是同一物理对象，已中止".into());
    }
    if let Some(r) = rec {
        let has_recorded = r.target_volume_serial != 0 || r.target_file_index != 0;
        if require_recorded_id && !has_recorded {
            return Err("该历史搬家记录缺少目标目录物理索引，已保守阻止自动操作，请在资源管理器中人工核对".into());
        }
        if has_recorded
            && (dst_id.volume_serial != r.target_volume_serial
                || dst_id.file_index != r.target_file_index)
        {
            return Err("目标目录卷号或文件索引与搬家时记录不符（可能已被替换），已中止".into());
        }
    }
    Ok(())
}

fn validate_backup_dir_for_record(src: &Path, backup: &Path) -> Result<(), String> {
    let Some(src_name) = src.file_name().and_then(|s| s.to_str()) else {
        return Err("源路径缺少合法目录名".into());
    };
    let Some(bk_name) = backup.file_name().and_then(|s| s.to_str()) else {
        return Err("备份路径缺少合法目录名".into());
    };
    let prefix = format!("{}.cleaner-old-", src_name.to_lowercase());
    let bk_low = bk_name.to_lowercase();
    let Some(suffix) = bk_low.strip_prefix(&prefix) else {
        return Err("安全拦截：备份目录名必须严格匹配「<原目录名>.cleaner-old-<时间戳>」".into());
    };
    if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return Err("安全拦截：备份目录时间戳后缀格式不合法".into());
    }
    let src_parent = src.parent().ok_or_else(|| "源路径缺少父目录".to_string())?;
    let bk_parent = backup.parent().ok_or_else(|| "备份路径缺少父目录".to_string())?;
    let sp_id = object_identity(src_parent).ok_or_else(|| "无法读取源父目录标识".to_string())?;
    let bp_id = object_identity(bk_parent).ok_or_else(|| "无法读取备份父目录标识".to_string())?;
    if sp_id.volume_serial != bp_id.volume_serial || sp_id.file_index != bp_id.file_index {
        return Err("安全拦截：备份目录必须与源路径位于同一父目录".into());
    }
    Ok(())
}

fn refresh_record(mut r: MoveRecord) -> MoveRecord {
    let src = Path::new(&r.source_path);
    let dst = Path::new(&r.target_path);
    let bp = Path::new(&r.backup_path);
    r.backup_exists = !r.backup_path.is_empty()
        && std::fs::symlink_metadata(bp)
            .map(|m| m.file_type().is_dir() && (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0)
            .unwrap_or(false);
    r.junction_valid = verify_junction_points_to(src, dst, Some(&r), false).is_ok();
    if r.status == "observing" && !r.backup_exists && r.junction_valid {
        r.status = "completed".into();
    }
    r
}

pub fn list_records() -> Vec<MoveRecord> {
    load_raw_records()
        .into_iter()
        .rev()
        .map(refresh_record)
        .collect()
}

fn upsert_record(rec: &MoveRecord) -> Result<(), String> {
    let mut list = load_raw_records_strict()?;
    if let Some(slot) = list.iter_mut().find(|x| x.id == rec.id) {
        *slot = rec.clone();
    } else {
        list.push(rec.clone());
    }
    save_raw_records(&list)
}

fn remove_record_by_id(id: &str) {
    if let Ok(mut list) = load_raw_records_strict() {
        list.retain(|x| x.id != id);
        let _ = save_raw_records(&list);
    }
}

fn norm_drive(d: &str) -> String {
    let c = d.trim().trim_end_matches('\\').trim_end_matches(':');
    if c.len() == 1 {
        let ch = c.chars().next().unwrap_or(' ');
        if ch.is_ascii_alphabetic() {
            return format!("{}:", ch.to_ascii_uppercase());
        }
    }
    String::new()
}

fn sanitize_folder_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ if c.is_control() => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "MovedApp".into()
    } else {
        trimmed.chars().take(80).collect()
    }
}

fn move_source_forbidden(source: &str, whitelist: &[String]) -> Option<String> {
    let clean = match validate_local_abs_path(source) {
        Ok(c) => c,
        Err(why) => return Some(why),
    };
    if let Some(reason) = exec::forbidden_reason(&clean) {
        return Some(reason.into());
    }
    let p = Path::new(&clean);
    if is_whitelisted(p, whitelist) {
        return Some("该目录命中用户白名单，禁止搬家".into());
    }
    if is_in_sync_root(p) {
        return Some("云同步目录（如 OneDrive）禁止使用目录联接搬家".into());
    }
    let norm = clean.trim_end_matches('\\').to_lowercase();
    let sys_drive = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".into())
        .trim_end_matches('\\')
        .to_lowercase();
    let win_prefix = format!(r"{}\windows", sys_drive);
    if path_has_component_prefix(&norm, &win_prefix) {
        return Some("Windows 系统目录严禁搬家".into());
    }
    let parts: Vec<&str> = norm.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() < 3 {
        return Some("目录层级过浅（禁止直接迁移根目录或顶级文件夹）".into());
    }
    let protected_exact = [
        format!(r"{}\program files", sys_drive),
        format!(r"{}\program files (x86)", sys_drive),
        format!(r"{}\program files\common files", sys_drive),
        format!(r"{}\program files (x86)\common files", sys_drive),
        format!(r"{}\programdata", sys_drive),
        format!(r"{}\users", sys_drive),
    ];
    if protected_exact.iter().any(|x| x == &norm) {
        return Some("系统公共根目录严禁整体搬家".into());
    }
    if let Some(reason) = win::high_risk_move_app_reason(&clean) {
        return Some(reason.into());
    }
    const PROTECTED_USER_TAILS: &[&str] = &[
        r"\desktop",
        r"\documents",
        r"\downloads",
        r"\pictures",
        r"\videos",
        r"\music",
        r"\onedrive",
        r"\appdata",
        r"\appdata\local",
        r"\appdata\roaming",
        r"\appdata\locallow",
    ];
    if parts.get(1) == Some(&"users")
        && (parts.len() == 3 || PROTECTED_USER_TAILS.iter().any(|t| norm.ends_with(t)))
    {
        return Some("用户核心目录不支持软件搬家".into());
    }
    if let Ok(exe) = std::env::current_exe() {
        let exe_key = canonical_key(&exe);
        let src_key = canonical_key(p);
        if path_has_component_prefix(&exe_key, &src_key)
            || path_has_component_prefix(&src_key, &exe_key)
        {
            return Some("不能迁移 Cleara 自身所在目录".into());
        }
    }
    None
}

/// 反作弊子目录名检测（防止游戏根目录正常、内部嵌有内核反作弊组件时被错误迁移）
fn anticheat_subdir_reason(dir: &Path) -> Option<&'static str> {
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    const STEMS: &[&str] = &[
        "anticheatexpert",
        "vanguard",
        "easyanticheat",
        "battleye",
        "faceit",
        "gameguard",
        "nprotect",
        "mhyprot",
        "hoyokprotect",
        "neac",
    ];
    if STEMS.iter().any(|s| name.contains(s)) {
        return Some("目录内部包含反作弊保护组件，迁移可能导致游戏无法启动或异常");
    }
    None
}

/// 保守全树检查：发现任何嵌套重解析点、云端占位文件、NTFS 硬链接、反作弊子目录、非法 UTF-16 或不可读项即拒绝迁移
fn inspect_source_tree(src: &Path) -> Result<(u64, u64), String> {
    if has_reparse_ancestor_or_self(src) {
        return Err("目录或其祖先包含符号链接/目录联接，已保守拒绝".into());
    }
    let mut bytes = 0u64;
    let mut files = 0u64;
    let walker = WalkDir::new(src)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter();
    for entry in walker {
        let entry = entry.map_err(|e| format!("目录存在无法读取的子项（可能权限受限），已中止：{e}"))?;
        let ep = entry.path();
        let Some(ep_str) = strict_path_string(ep) else {
            return Err("目录包含非法 UTF-16 文件名，已保守拒绝".into());
        };
        let md = std::fs::symlink_metadata(ep)
            .map_err(|e| format!("无法读取 {} 元数据：{e}", ep.display()))?;
        let attrs = md.file_attributes();
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(format!(
                "目录内包含嵌套符号链接或目录联接（{}），为防破坏内部结构已禁止搬家",
                ep.display()
            ));
        }
        if is_cloud_attr(attrs) {
            return Err(format!(
                "目录内包含云端按需占位文件（{}），为防数据异常已禁止搬家",
                ep.display()
            ));
        }
        if md.file_type().is_dir() && ep != src {
            if let Some(reason) = win::high_risk_move_app_reason(&ep_str)
                .or_else(|| anticheat_subdir_reason(ep))
            {
                return Err(format!(
                    "目录内发现高风险/反作弊组件（{}），已保守禁止搬家：{}",
                    ep.display(),
                    reason
                ));
            }
        } else if md.file_type().is_file() {
            let id = object_identity(ep)
                .ok_or_else(|| format!("无法读取文件唯一索引（{}），已中止", ep.display()))?;
            if id.n_links > 1 {
                return Err(format!(
                    "目录内包含 NTFS 硬链接文件（{}），跨分区复制会拆散链接关系，已保守禁止搬家",
                    ep.display()
                ));
            }
            bytes = bytes.saturating_add(md.len());
            files = files.saturating_add(1);
        } else if !md.file_type().is_dir() {
            return Err(format!("目录包含不支持的特殊文件系统对象：{}", ep.display()));
        }
    }
    Ok((bytes, files))
}

fn sample_lock_paths(dir: &Path) -> Vec<String> {
    let mut priority = Vec::new();
    let mut others = Vec::new();
    let walker = WalkDir::new(dir)
        .max_depth(6)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|e| !is_reparse_point(e.path()));
    for entry in walker.filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() || entry.path_is_symlink() {
            continue;
        }
        let p = entry.path();
        let Some(s) = strict_path_string(p) else {
            continue;
        };
        let ext = p
            .extension()
            .and_then(|x| x.to_str())
            .map(|x| x.to_lowercase())
            .unwrap_or_default();
        if matches!(
            ext.as_str(),
            "exe" | "dll" | "sys" | "node" | "pak" | "db" | "sqlite" | "ldb" | "asar"
        ) {
            if priority.len() < 160 {
                priority.push(s);
            }
        } else if others.len() < 40 {
            others.push(s);
        }
        if priority.len() >= 160 && others.len() >= 40 {
            break;
        }
    }
    priority.extend(others);
    priority.truncate(200);
    priority
}

fn path_needs_admin(p: &str) -> bool {
    exec::needs_admin(p) && !crate::win::is_elevated()
}

fn compute_target_path(source: &Path, target_drive: &str) -> PathBuf {
    let raw_folder = source
        .file_name()
        .map(|s| sanitize_folder_name(&s.to_string_lossy()))
        .unwrap_or_else(|| "MovedApp".into());
    let low = raw_folder.to_lowercase();
    let folder = if matches!(low.as_str(), "application" | "app" | "bin" | "current") {
        if let Some(parent) = source.parent().and_then(|p| p.file_name()) {
            let pf = sanitize_folder_name(&parent.to_string_lossy());
            sanitize_folder_name(&format!("{}-{}", pf, raw_folder))
        } else {
            raw_folder
        }
    } else {
        raw_folder
    };
    PathBuf::from(format!(r"{}\CleanerApps", target_drive)).join(folder)
}

pub fn preflight(
    app_name: &str,
    source_path: &str,
    target_drive: &str,
    whitelist: &[String],
) -> MovePreflight {
    let raw_trim = source_path.trim().trim_matches('"').trim_end_matches('\\');
    let (src_trim, path_err) = match validate_local_abs_path(raw_trim) {
        Ok(c) => (c, None),
        Err(e) => (raw_trim.to_string(), Some(e)),
    };
    let src = Path::new(&src_trim);
    let drive = norm_drive(target_drive);
    let src_drive = src_trim.get(..2).unwrap_or("").to_uppercase();
    let target = if drive.is_empty() {
        PathBuf::new()
    } else {
        compute_target_path(src, &drive)
    };
    let target_str = target.to_string_lossy().to_string();

    let mut blockers = Vec::new();
    let mut warnings = Vec::new();

    if let Some(e) = path_err {
        blockers.push(e);
    } else if let Some(reason) = move_source_forbidden(&src_trim, whitelist) {
        blockers.push(reason);
    }

    let src_md = std::fs::symlink_metadata(src).ok();
    let is_already_junction = src_md
        .as_ref()
        .map(|m| (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
        .unwrap_or(false)
        || junction::exists(src).unwrap_or(false);
    let exists = src_md.as_ref().map(|m| m.file_type().is_dir()).unwrap_or(false);
    if !exists {
        blockers.push("源目录不存在或不是文件夹".into());
    }
    if is_already_junction {
        blockers.push("该目录已经是符号链接 / 目录联接，不能重复搬家".into());
    } else if exists && src.parent().map(has_reparse_ancestor_or_self).unwrap_or(true) {
        blockers.push("源目录的祖先路径包含符号链接 / 目录联接，已保守拒绝".into());
    }

    if drive.is_empty() {
        blockers.push("请选择有效的目标分区（如 D:、E:、F:）".into());
    } else if !is_fixed_drive_letter(drive.chars().next().unwrap_or(' ')) {
        blockers.push(format!("目标分区 {} 不是本地固定磁盘，禁止搬家", drive));
    } else if drive == src_drive {
        blockers.push(format!("目标分区不能与源目录相同（当前都在 {} 盘）", src_drive));
    }

    let (target_fs, free_bytes) = if !drive.is_empty() {
        match win::disk_space_bytes(&drive) {
            Some((fs, _total, free)) => {
                if !fs.eq_ignore_ascii_case("NTFS") {
                    blockers.push(format!("目标分区 {} 文件系统为 {}，仅支持 NTFS", drive, fs));
                }
                (fs, free)
            }
            None => {
                blockers.push(format!("无法读取目标分区 {} 的空间信息", drive));
                (String::new(), 0)
            }
        }
    } else {
        (String::new(), 0)
    };

    if !target_str.is_empty() {
        if target_str.chars().count() > 210 {
            blockers.push("目标路径过长（超过 210 个字符，已预留安全余量）".into());
        }
        if has_reparse_existing_ancestor(&target) {
            blockers.push("目标父路径包含重解析点，已保守拒绝".into());
        }
        if std::fs::symlink_metadata(&target).is_ok() {
            blockers.push(format!("目标目录已存在：{}，请先移走或改名避免覆盖", target_str));
        }
        if is_whitelisted(&target, whitelist) || is_in_sync_root(&target) {
            blockers.push("目标目录位于白名单或云同步目录内，已拒绝".into());
        }
    }

    let (source_bytes, source_files) = if exists && !is_already_junction && blockers.is_empty() {
        match inspect_source_tree(src) {
            Ok((b, f)) => (b, f),
            Err(why) => {
                blockers.push(why);
                (0, 0)
            }
        }
    } else {
        (0, 0)
    };

    if exists && source_files == 0 && blockers.is_empty() {
        blockers.push("源目录为空，无需搬家".into());
    }

    let required_bytes = ((source_bytes as f64) * 1.2).ceil() as u64 + MIN_HEADROOM_BYTES;
    if !drive.is_empty() && blockers.is_empty() && free_bytes < required_bytes {
        blockers.push(format!(
            "目标分区剩余空间不足（需预留 1.2× 安全余量 + 128 MB，约需 {}）",
            crate::util::fmt_size(required_bytes)
        ));
    }

    let locked_by = if exists && blockers.is_empty() {
        let sample = sample_lock_paths(src);
        match locks::processes_using_strict(&sample) {
            Ok(procs) => {
                if !procs.is_empty() {
                    blockers.push(format!("检测到占用进程：{}，请先完全退出该软件", procs.join("、")));
                }
                procs
            }
            Err(e) => {
                blockers.push(format!("无法完成严格占用锁检测（已保守阻止）：{e}"));
                vec![]
            }
        }
    } else {
        vec![]
    };

    let needs_admin = path_needs_admin(&src_trim);
    if needs_admin {
        warnings.push("源目录位于系统受保护路径，执行搬家时会弹出 UAC 管理员授权窗口。".into());
    }
    warnings.push("搬家会先复制到独占暂存目录并做 blake3 完整性校验（≤512 MB 全量校验），保留 .cleaner-old 备份进入观察期。".into());
    warnings.push("若日后一键还原，Cleara 不会删除目标副本，且若观察期内有新写入会自动将最新数据拷回原盘。".into());
    if source_bytes > 10 * 1024 * 1024 * 1024 {
        warnings.push("目录超过 10 GB，跨分区复制可能需要数分钟，请勿中断电源或启动该软件。".into());
    }

    MovePreflight {
        ok: blockers.is_empty(),
        app_name: if app_name.trim().is_empty() {
            src.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "未命名软件".into())
        } else {
            app_name.trim().to_string()
        },
        source_path: src_trim,
        target_path: target_str,
        target_drive: drive,
        target_fs,
        source_bytes,
        source_files,
        required_bytes,
        free_bytes,
        needs_admin,
        is_already_junction,
        locked_by,
        blockers,
        warnings,
    }
}

fn copy_file_exclusive(
    src: &Path,
    dst: &Path,
    buf: &mut [u8],
    on_bytes: &mut dyn FnMut(u64),
) -> Result<u64, String> {
    let mut fin = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(src)
        .map_err(|e| format!("打开源文件 {} 失败：{e}", src.display()))?;
    let md = fin
        .metadata()
        .map_err(|e| format!("读取源文件属性 {} 失败：{e}", src.display()))?;
    let attrs = md.file_attributes();
    if !md.file_type().is_file() || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || is_cloud_attr(attrs) {
        return Err(format!("源文件类型在复制时发生变化或为链接/云占位：{}", src.display()));
    }
    let mut fout = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
        .map_err(|e| format!("独占创建目标文件 {} 失败：{e}", dst.display()))?;
    let mut total = 0u64;
    loop {
        let n = fin.read(buf).map_err(|e| format!("读取 {} 失败：{e}", src.display()))?;
        if n == 0 {
            break;
        }
        fout.write_all(&buf[..n])
            .map_err(|e| format!("写入 {} 失败：{e}", dst.display()))?;
        total += n as u64;
        on_bytes(n as u64);
    }
    if let Ok(mtime) = md.modified() {
        let _ = fout.set_modified(mtime);
    }
    Ok(total)
}

/// 将已预检的源目录复制到调用方已**独占创建**的空 `stage_root`
fn copy_dir_into_exclusive_stage(
    src_root: &Path,
    stage_root: &Path,
    total_bytes: u64,
    total_files: u64,
    step: usize,
    label: &str,
    emit: &(dyn Fn(MoveProgress) + Sync),
) -> Result<Vec<(PathBuf, u64)>, String> {
    let mut copied_files: Vec<(PathBuf, u64)> = Vec::new();
    let mut done_bytes = 0u64;
    let mut done_files = 0u64;
    let mut last_emit = std::time::Instant::now();
    let mut buf = vec![0u8; COPY_BUF_LEN];

    let walker = WalkDir::new(src_root)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter();

    for entry in walker {
        let entry = entry.map_err(|e| format!("遍历源目录失败：{e}"))?;
        let ep = entry.path();
        let rel = ep.strip_prefix(src_root).map_err(|e| e.to_string())?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        if strict_path_string(ep).is_none() {
            return Err("发现非法 UTF-16 文件名，已中止复制".into());
        }
        let md = std::fs::symlink_metadata(ep)
            .map_err(|e| format!("读取 {} 元数据失败：{e}", ep.display()))?;
        let attrs = md.file_attributes();
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || is_cloud_attr(attrs) {
            return Err(format!("复制期间发现重解析点或云端占位文件（{}），已中止", ep.display()));
        }
        let dst = stage_root.join(rel);
        if md.file_type().is_dir() {
            std::fs::create_dir(&dst)
                .map_err(|e| format!("独占创建子目录 {} 失败：{e}", dst.display()))?;
        } else if md.file_type().is_file() {
            let sz = copy_file_exclusive(ep, &dst, &mut buf, &mut |n| {
                done_bytes = done_bytes.saturating_add(n);
                if last_emit.elapsed().as_millis() >= 90 {
                    last_emit = std::time::Instant::now();
                    emit(MoveProgress {
                        step,
                        total_steps: 5,
                        label: label.into(),
                        done_bytes,
                        total_bytes,
                        done_files,
                        total_files,
                    });
                }
            })?;
            done_files += 1;
            copied_files.push((rel.to_path_buf(), sz));
        } else {
            return Err(format!("遇到不支持的特殊文件系统项：{}", ep.display()));
        }
    }

    emit(MoveProgress {
        step,
        total_steps: 5,
        label: label.into(),
        done_bytes,
        total_bytes,
        done_files,
        total_files,
    });
    Ok(copied_files)
}

fn hash_file_blake3(path: &Path, size: u64, full: bool) -> Result<blake3::Hash, String> {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| format!("校验读取 {} 失败：{e}", path.display()))?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&size.to_le_bytes());
    let mut buf = vec![0u8; if full { COPY_BUF_LEN } else { SAMPLE_CHUNK }];
    if full || size <= (SAMPLE_CHUNK as u64) * 3 {
        let mut seen = 0u64;
        loop {
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            seen = seen.saturating_add(n as u64);
        }
        if seen != size {
            return Err(format!("校验期间文件长度发生变化：{}", path.display()));
        }
    } else {
        // 头 + 中 + 尾各 64 KB
        f.read_exact(&mut buf).map_err(|e| e.to_string())?;
        hasher.update(&buf);
        let mid = (size / 2).saturating_sub((SAMPLE_CHUNK / 2) as u64);
        f.seek(SeekFrom::Start(mid)).map_err(|e| e.to_string())?;
        f.read_exact(&mut buf).map_err(|e| e.to_string())?;
        hasher.update(&buf);
        f.seek(SeekFrom::End(-(SAMPLE_CHUNK as i64)))
            .map_err(|e| e.to_string())?;
        f.read_exact(&mut buf).map_err(|e| e.to_string())?;
        hasher.update(&buf);
    }
    Ok(hasher.finalize())
}

fn verify_copy(
    src_root: &Path,
    dst_root: &Path,
    rel_files: &[(PathBuf, u64)],
) -> Result<usize, String> {
    let mut expected_map: HashSet<String> = HashSet::with_capacity(rel_files.len());
    let mut total_src = 0u64;
    let mut total_dst = 0u64;

    for (rel, expected) in rel_files {
        expected_map.insert(rel.to_string_lossy().to_lowercase());
        let dp = dst_root.join(rel);
        let md = std::fs::symlink_metadata(&dp)
            .map_err(|_| format!("校验失败：目标缺少文件 {}", rel.display()))?;
        if !md.file_type().is_file() || (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(format!("校验失败：目标项不是普通文件 {}", rel.display()));
        }
        if md.len() != *expected {
            return Err(format!(
                "校验失败：文件 {} 大小不一致（源 {} / 目标 {}）",
                rel.display(),
                expected,
                md.len()
            ));
        }
        total_src = total_src.saturating_add(*expected);
        total_dst = total_dst.saturating_add(md.len());
    }
    if total_src != total_dst {
        return Err("校验失败：总字节数不一致".into());
    }

    // 反向核对目标暂存目录，确认不存在多余文件或异常重解析点
    let mut dst_count = 0usize;
    for entry in WalkDir::new(dst_root).follow_links(false).follow_root_links(false) {
        let entry = entry.map_err(|e| format!("反向遍历目标目录失败：{e}"))?;
        let rel = entry.path().strip_prefix(dst_root).map_err(|e| e.to_string())?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        let md = std::fs::symlink_metadata(entry.path())
            .map_err(|e| format!("读取目标元数据失败：{e}"))?;
        if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(format!("校验失败：目标目录出现意外重解析点 {}", rel.display()));
        }
        if md.file_type().is_file() {
            let key = rel.to_string_lossy().to_lowercase();
            if !expected_map.contains(&key) {
                return Err(format!("校验失败：目标目录存在多余文件 {}", rel.display()));
            }
            dst_count += 1;
        }
    }
    if dst_count != rel_files.len() {
        return Err(format!(
            "校验失败：文件总数不一致（源 {} / 目标 {}）",
            rel_files.len(),
            dst_count
        ));
    }

    if total_src <= FULL_TREE_HASH_LIMIT {
        for (rel, sz) in rel_files {
            let h1 = hash_file_blake3(&src_root.join(rel), *sz, true)?;
            let h2 = hash_file_blake3(&dst_root.join(rel), *sz, true)?;
            if h1 != h2 {
                return Err(format!("blake3 全量校验不匹配：{}", rel.display()));
            }
        }
        return Ok(rel_files.len());
    }

    // 超大目录（>512 MB）：取最大的前 48 个文件 + 均匀跨步取样至多 128 个文件；单文件 ≤4 MB 仍做全量哈希
    let mut indices: Vec<usize> = (0..rel_files.len()).collect();
    indices.sort_by(|&a, &b| rel_files[b].1.cmp(&rel_files[a].1));
    let mut picked: Vec<usize> = indices.into_iter().take(48).collect();
    let mut picked_set: HashSet<usize> = picked.iter().copied().collect();
    if rel_files.len() > 48 {
        let stride = (rel_files.len() / (MAX_SAMPLE_FILES - 48).max(1)).max(1);
        let mut i = 0;
        while i < rel_files.len() && picked.len() < MAX_SAMPLE_FILES {
            if picked_set.insert(i) {
                picked.push(i);
            }
            i += stride;
        }
    }
    for &idx in &picked {
        let (ref rel, sz) = rel_files[idx];
        let full = sz <= FULL_FILE_HASH_LIMIT;
        let h1 = hash_file_blake3(&src_root.join(rel), sz, full)?;
        let h2 = hash_file_blake3(&dst_root.join(rel), sz, full)?;
        if h1 != h2 {
            return Err(format!("blake3 校验不匹配：{}", rel.display()));
        }
    }
    Ok(picked.len())
}

fn remove_owned_dir(path: &Path, expected_id: FileIdentity) {
    if let Some(cur) = object_identity(path) {
        if cur.volume_serial == expected_id.volume_serial
            && cur.file_index == expected_id.file_index
            && (cur.attributes & FILE_ATTRIBUTE_REPARSE_POINT) == 0
        {
            let _ = safe_remove_dir_no_follow(path);
        }
    }
}

/// 严格比对 `.cleaner-old-*` 备份目录与当前线上目标目录是否完全一致（fail-closed：任一不确定返回 false）
fn backup_matches_live(backup: &Path, dst: &Path) -> bool {
    if has_reparse_ancestor_or_self(backup) || has_reparse_ancestor_or_self(dst) {
        return false;
    }
    let collect = |root: &Path| -> Option<(HashMap<String, (PathBuf, u64, u32, u32)>, u64)> {
        let mut map = HashMap::new();
        let mut total = 0u64;
        for entry in WalkDir::new(root).follow_links(false).follow_root_links(false) {
            let entry = entry.ok()?;
            let rel = entry.path().strip_prefix(root).ok()?;
            if rel.as_os_str().is_empty() {
                continue;
            }
            let md = std::fs::symlink_metadata(entry.path()).ok()?;
            if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                return None;
            }
            if md.file_type().is_file() {
                let id = object_identity(entry.path())?;
                let key = strict_path_string(rel)?.to_lowercase();
                total = total.saturating_add(id.size);
                map.insert(key, (entry.path().to_path_buf(), id.size, id.mtime_low, id.mtime_high));
            }
        }
        Some((map, total))
    };
    let Some((bk_map, bk_total)) = collect(backup) else {
        return false;
    };
    let Some((dst_map, dst_total)) = collect(dst) else {
        return false;
    };
    if bk_map.len() != dst_map.len() || bk_total != dst_total || bk_total > FULL_TREE_HASH_LIMIT {
        // 超过 512 MB 时不做仅凭时间戳的乐观相等假设，直接走保守反向拷回最新线上数据分支
        return false;
    }
    for (k, (bp, bsz, blow, bhigh)) in &bk_map {
        let Some((dp, dsz, dlow, dhigh)) = dst_map.get(k) else {
            return false;
        };
        if bsz != dsz || blow != dlow || bhigh != dhigh {
            return false;
        }
        let Ok(h1) = hash_file_blake3(bp, *bsz, true) else {
            return false;
        };
        let Ok(h2) = hash_file_blake3(dp, *dsz, true) else {
            return false;
        };
        if h1 != h2 {
            return false;
        }
    }
    true
}

/// 内部事务执行核心（允许测试在同盘临时目录验证真实 NTFS Junction 与保守回滚）
fn execute_transaction(
    app_name: &str,
    src: &Path,
    dst: &Path,
    elevated: bool,
    save_ledger: bool,
    emit: &(dyn Fn(MoveProgress) + Sync),
) -> Result<MoveRecord, String> {
    let ts = now_secs();
    let (total_bytes, total_files) = inspect_source_tree(src)?;
    if total_files == 0 {
        return Err("源目录为空，无法迁移".into());
    }
    if has_reparse_existing_ancestor(dst) {
        return Err("目标父目录包含重解析点，已中止迁移".into());
    }
    if std::fs::symlink_metadata(dst).is_ok() {
        return Err(format!("目标目录已存在：{}，已拒绝覆盖", dst.display()));
    }
    let target_parent = dst.parent().ok_or_else(|| "目标路径缺少父目录".to_string())?;
    std::fs::create_dir_all(target_parent)
        .map_err(|e| format!("创建目标父目录 {} 失败：{e}", target_parent.display()))?;
    if has_reparse_ancestor_or_self(target_parent) {
        return Err("目标父目录包含重解析点，已中止迁移".into());
    }
    let dst_folder = dst
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "app".into());
    let stage = target_parent.join(format!(".staging-{}-{}", dst_folder, random_token_hex()));
    std::fs::create_dir(&stage).map_err(|e| format!("独占创建暂存目录失败：{e}"))?;
    let stage_id = match object_identity(&stage) {
        Some(id) => id,
        None => {
            let _ = std::fs::remove_dir(&stage);
            return Err("无法读取暂存目录唯一标识，已中止迁移".into());
        }
    };

    // 第 1 步：复制到独占暂存目录
    emit(MoveProgress {
        step: 1,
        total_steps: 5,
        label: "① 正在复制到独占暂存目录…".into(),
        done_bytes: 0,
        total_bytes,
        done_files: 0,
        total_files,
    });
    let rel_files = match copy_dir_into_exclusive_stage(
        src,
        &stage,
        total_bytes,
        total_files,
        1,
        "① 正在复制到独占暂存目录…",
        emit,
    ) {
        Ok(list) => list,
        Err(e) => {
            remove_owned_dir(&stage, stage_id);
            return Err(format!("复制阶段失败（已自动清理本次暂存目录）：{e}"));
        }
    };

    // 第 2 步：双向计数 + 大小 + blake3 校验
    emit(MoveProgress {
        step: 2,
        total_steps: 5,
        label: if total_bytes <= FULL_TREE_HASH_LIMIT {
            "② 正在核对文件数与 blake3 全量哈希…".into()
        } else {
            "② 正在核对文件数与 blake3 抽样哈希…".into()
        },
        done_bytes: total_bytes,
        total_bytes,
        done_files: total_files,
        total_files,
    });
    let sample_hashes = match verify_copy(src, &stage, &rel_files) {
        Ok(n) => n,
        Err(e) => {
            remove_owned_dir(&stage, stage_id);
            return Err(format!("校验阶段失败（已自动清理本次暂存目录）：{e}"));
        }
    };

    // 切流前二次严格占用锁检测（fail-closed）
    let sample = sample_lock_paths(src);
    match locks::processes_using_strict(&sample) {
        Ok(procs) if !procs.is_empty() => {
            remove_owned_dir(&stage, stage_id);
            return Err(format!(
                "切流前检测到占用进程：{}（已清理暂存目录，原目录未改动）",
                procs.join("、")
            ));
        }
        Err(e) => {
            remove_owned_dir(&stage, stage_id);
            return Err(format!("切流前无法确认占用锁状态（已保守中止，原目录未改动）：{e}"));
        }
        Ok(_) => {}
    }

    // 原子发布暂存目录至最终目标路径（拒绝覆盖）
    if let Err(e) = rename_no_replace(&stage, dst) {
        remove_owned_dir(&stage, stage_id);
        return Err(format!("原子发布目标目录失败（已清理暂存目录，原目录未改动）：{e}"));
    }

    // 第 3 步：原目录原子无覆盖改名为 .cleaner-old-<ts>
    let backup_name = format!(
        "{}.cleaner-old-{}",
        src.file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "app".into()),
        ts
    );
    let backup = src.with_file_name(backup_name);
    emit(MoveProgress {
        step: 3,
        total_steps: 5,
        label: "③ 正在将原目录安全备份改名…".into(),
        done_bytes: total_bytes,
        total_bytes,
        done_files: total_files,
        total_files,
    });
    let move_id = format!("mv_{}_{}", ts, &random_token_hex()[..8]);
    let src_orig_id = object_identity(src).ok_or_else(|| "无法读取源目录唯一标识".to_string())?;
    if save_ledger {
        // 预写恢复意图记录，避免改名切流后进程意外终止导致无台账可查
        let intent = MoveRecord {
            id: move_id.clone(),
            app_name: app_name.to_string(),
            source_path: src.to_string_lossy().to_string(),
            target_path: dst.to_string_lossy().to_string(),
            backup_path: backup.to_string_lossy().to_string(),
            bytes: total_bytes,
            files: total_files,
            moved_at: ts,
            status: "observing".into(),
            backup_exists: false,
            junction_valid: false,
            elevated,
            sample_hashes,
            target_volume_serial: stage_id.volume_serial,
            target_file_index: stage_id.file_index,
            backup_volume_serial: src_orig_id.volume_serial,
            backup_file_index: src_orig_id.file_index,
            reverted_backup_path: String::new(),
            revert_note: "迁移事务切流中（预写恢复记录）".into(),
        };
        if let Err(e) = upsert_record(&intent) {
            remove_owned_dir(dst, stage_id);
            return Err(format!("预写搬家恢复台账失败（已清理目标副本，原目录未改动）：{e}"));
        }
    }
    if let Err(e) = rename_no_replace(src, &backup) {
        remove_owned_dir(dst, stage_id);
        if save_ledger {
            remove_record_by_id(&move_id);
        }
        return Err(format!(
            "改名原目录失败（可能有程序刚启动占用或备份名冲突，已清理本次目标副本，原目录未改动）：{e}"
        ));
    }

    // 第 4 步：在原路径建 NTFS 目录联接（Junction）指回 dst
    emit(MoveProgress {
        step: 4,
        total_steps: 5,
        label: "④ 正在创建 NTFS 目录联接（Junction）…".into(),
        done_bytes: total_bytes,
        total_bytes,
        done_files: total_files,
        total_files,
    });
    if let Err(e) = junction::create(dst, src) {
        let _ = remove_reparse_dir_only(src);
        let rollback_ok = rename_no_replace(&backup, src).is_ok();
        if rollback_ok {
            remove_owned_dir(dst, stage_id);
            if save_ledger {
                remove_record_by_id(&move_id);
            }
            return Err(format!("创建目录联接失败（已完整恢复原目录并清理本次目标副本）：{e}"));
        }
        return Err(format!(
            "创建目录联接失败且恢复原名受阻，已保留目标副本 {} 与原备份 {}，请手动将备份改回 {}：{e}",
            dst.display(),
            backup.display(),
            src.display()
        ));
    }

    let final_dst_id = object_identity(dst).unwrap_or(stage_id);
    let final_bk_id = object_identity(&backup).unwrap_or(src_orig_id);
    // 第 5 步：写入观察期台账
    let rec = MoveRecord {
        id: move_id,
        app_name: app_name.to_string(),
        source_path: src.to_string_lossy().to_string(),
        target_path: dst.to_string_lossy().to_string(),
        backup_path: backup.to_string_lossy().to_string(),
        bytes: total_bytes,
        files: total_files,
        moved_at: ts,
        status: "observing".into(),
        backup_exists: true,
        junction_valid: true,
        elevated,
        sample_hashes,
        target_volume_serial: final_dst_id.volume_serial,
        target_file_index: final_dst_id.file_index,
        backup_volume_serial: final_bk_id.volume_serial,
        backup_file_index: final_bk_id.file_index,
        reverted_backup_path: String::new(),
        revert_note: String::new(),
    };
    emit(MoveProgress {
        step: 5,
        total_steps: 5,
        label: "⑤ 迁移完成，已进入观察期".into(),
        done_bytes: total_bytes,
        total_bytes,
        done_files: total_files,
        total_files,
    });
    if save_ledger {
        upsert_record(&rec)?;
    }
    Ok(rec)
}

fn call_elevated_ops(req: &MoveWorkerRequest) -> Result<MoveWorkerResponse, String> {
    let payload = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    let raw = job::invoke_elevated_worker("--ops-worker", &payload)?;
    let resp: MoveWorkerResponse =
        serde_json::from_slice(&raw).map_err(|e| format!("解析提权操作结果失败：{e}"))?;
    if !resp.ok {
        return Err(if resp.error.is_empty() {
            "提权操作失败".into()
        } else {
            resp.error
        });
    }
    Ok(resp)
}

fn execute_local(
    app_name: &str,
    source_path: &str,
    target_drive: &str,
    whitelist: &[String],
    elevated: bool,
    save_ledger: bool,
    emit: &(dyn Fn(MoveProgress) + Sync),
) -> Result<MoveRecord, String> {
    let pf = preflight(app_name, source_path, target_drive, whitelist);
    if !pf.ok {
        return Err(pf.blockers.join("；"));
    }
    execute_transaction(
        &pf.app_name,
        Path::new(&pf.source_path),
        Path::new(&pf.target_path),
        elevated,
        save_ledger,
        emit,
    )
}

pub fn execute(
    app_name: &str,
    source_path: &str,
    target_drive: &str,
    whitelist: &[String],
    emit: &(dyn Fn(MoveProgress) + Sync),
) -> Result<MoveRecord, String> {
    let pf = preflight(app_name, source_path, target_drive, whitelist);
    if !pf.ok {
        return Err(pf.blockers.join("；"));
    }
    if pf.needs_admin {
        emit(MoveProgress {
            step: 1,
            total_steps: 5,
            label: "正在等待 UAC 管理员授权并执行搬家…".into(),
            done_bytes: 0,
            total_bytes: pf.source_bytes,
            done_files: 0,
            total_files: pf.source_files,
        });
        let resp = call_elevated_ops(&MoveWorkerRequest {
            action: "execute".into(),
            app_name: pf.app_name,
            source_path: pf.source_path,
            target_drive: pf.target_drive,
            record: None,
            whitelist: whitelist.to_vec(),
            startup_id: String::new(),
            enabled: false,
        })?;
        let rec = resp.record.ok_or_else(|| "提权进程未返回迁移记录".to_string())?;
        upsert_record(&rec)?;
        return Ok(refresh_record(rec));
    }
    execute_transaction(
        &pf.app_name,
        Path::new(&pf.source_path),
        Path::new(&pf.target_path),
        crate::win::is_elevated(),
        true,
        emit,
    )
}

/// 清理观察期旧备份：5 重实时校验，绝不信任台账缓存的 junction_valid 标志
fn purge_backup_verified(rec: &MoveRecord, whitelist: &[String]) -> Result<u64, String> {
    let src_clean = validate_local_abs_path(&rec.source_path)?;
    let dst_clean = validate_local_abs_path(&rec.target_path)?;
    let bk_clean = validate_local_abs_path(&rec.backup_path)?;
    let src = Path::new(&src_clean);
    let dst = Path::new(&dst_clean);
    let bp = Path::new(&bk_clean);

    // 1. 备份目录名与同父目录强校验
    validate_backup_dir_for_record(src, bp)?;
    // 2. 禁止区与白名单校验
    if let Some(reason) = exec::forbidden_reason(&bk_clean) {
        return Err(reason.into());
    }
    if is_whitelisted(bp, whitelist) {
        return Err("安全拦截：备份目录命中用户白名单".into());
    }
    // 3. 备份路径存在性、非重解析点与物理索引校验（拒绝缺少物理索引的历史记录）
    if rec.backup_volume_serial == 0 && rec.backup_file_index == 0 {
        return Err("该历史记录缺少旧备份目录物理索引，已保守阻止自动删除，请在资源管理器中人工核对后移除".into());
    }
    match std::fs::symlink_metadata(bp) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(format!("无法访问备份目录：{e}")),
        Ok(md) => {
            if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
                || has_reparse_ancestor_or_self(bp)
            {
                return Err("安全拦截：备份目录或其祖先为重解析点，已拒绝删除".into());
            }
            if !md.file_type().is_dir() {
                return Err("安全拦截：备份路径不是目录".into());
            }
        }
    }
    let bk_id = object_identity(bp).ok_or_else(|| "无法读取旧备份目录物理索引，已拒绝删除".to_string())?;
    if bk_id.volume_serial != rec.backup_volume_serial || bk_id.file_index != rec.backup_file_index {
        return Err("安全拦截：旧备份目录物理索引与搬家时记录不一致（可能已被替换），已拒绝删除".into());
    }
    // 复核备份子树内无嵌套重解析点、禁止区路径或用户白名单后代
    for entry in WalkDir::new(bp).follow_links(false).follow_root_links(false) {
        let entry = entry.map_err(|e| format!("遍历备份目录安全校验失败（已中止删除）：{e}"))?;
        let ep = entry.path();
        let emd = std::fs::symlink_metadata(ep)
            .map_err(|e| format!("读取备份子项属性失败（已中止删除）：{e}"))?;
        if (emd.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(format!("安全拦截：备份目录内出现重解析点（{}），已中止自动删除", ep.display()));
        }
        if let Some(es) = strict_path_string(ep) {
            if exec::forbidden_reason(&es).is_some() || is_whitelisted(ep, whitelist) {
                return Err(format!("安全拦截：备份目录内包含受保护或白名单项（{}），已中止自动删除", ep.display()));
            }
        }
    }
    // 4. 实时校验原路径 junction 仍指向台账中冻结物理索引的目标目录
    verify_junction_points_to(src, dst, Some(rec), true)?;
    // 5. 逐相对路径核验目标目录完整性（防目标丢失某关键文件但因新文件补齐总数/体积而误删最后备份）
    for entry in WalkDir::new(bp).follow_links(false).follow_root_links(false) {
        let entry = entry.map_err(|e| format!("核验备份相对路径失败（已中止删除）：{e}"))?;
        let ep = entry.path();
        if ep == bp {
            continue;
        }
        let Ok(rel) = ep.strip_prefix(bp) else {
            continue;
        };
        let bk_md = std::fs::symlink_metadata(ep)
            .map_err(|e| format!("读取备份项属性失败（已中止删除）：{e}"))?;
        let target_item = dst.join(rel);
        let dst_md = match std::fs::symlink_metadata(&target_item) {
            Ok(m) => m,
            Err(_) => {
                return Err(format!(
                    "安全拦截：目标目录缺少相对路径「{}」，为防误删最后一份完整副本已中止自动清理；如系软件正常升级删除了旧文件，请在资源管理器中人工确认后手动移除旧备份",
                    rel.display()
                ));
            }
        };
        if (dst_md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(format!(
                "安全拦截：目标目录对应项「{}」已变为重解析点，已中止自动清理旧备份",
                rel.display()
            ));
        }
        if bk_md.file_type().is_file() && !dst_md.file_type().is_file() {
            return Err(format!(
                "安全拦截：目标目录对应文件「{}」类型已变化，已中止自动清理旧备份",
                rel.display()
            ));
        }
        if bk_md.file_type().is_dir() && !dst_md.file_type().is_dir() {
            return Err(format!(
                "安全拦截：目标目录对应文件夹「{}」类型已变化，已中止自动清理旧备份",
                rel.display()
            ));
        }
        if bk_md.file_type().is_file() && bk_md.len() > 0 && dst_md.len() == 0 {
            return Err(format!(
                "安全拦截：目标文件「{}」已被截断为空文件，已中止自动清理旧备份",
                rel.display()
            ));
        }
    }
    let (dst_bytes, dst_files) = crate::util::exact_dir_size(dst);
    if dst_files == 0 || dst_files < rec.files || dst_bytes < rec.bytes {
        return Err(
            "安全拦截：目标目录文件数或体积低于搬家时记录，为防误删最后一份完整副本已中止自动清理；如系软件升级正常缩容，请在资源管理器中人工确认后手动移除旧备份".into()
        );
    }

    let (reclaimed, _) = crate::util::exact_dir_size(bp);
    safe_remove_dir_no_follow(bp)?;
    Ok(reclaimed)
}

pub fn purge_backup(id: &str, whitelist: &[String]) -> Result<u64, String> {
    let mut list = load_raw_records_strict()?;
    let rec = list
        .iter()
        .find(|x| x.id == id)
        .cloned()
        .ok_or_else(|| "找不到该搬家记录".to_string())?;
    let reclaimed = if path_needs_admin(&rec.backup_path) || path_needs_admin(&rec.source_path) {
        let resp = call_elevated_ops(&MoveWorkerRequest {
            action: "purge".into(),
            app_name: String::new(),
            source_path: String::new(),
            target_drive: String::new(),
            record: Some(rec),
            whitelist: whitelist.to_vec(),
            startup_id: String::new(),
            enabled: false,
        })?;
        resp.reclaimed_bytes
    } else {
        purge_backup_verified(&rec, whitelist)?
    };
    if let Some(slot) = list.iter_mut().find(|x| x.id == id) {
        slot.backup_exists = false;
        slot.status = "completed".into();
        save_raw_records(&list)?;
    }
    Ok(reclaimed)
}

/// 零破坏性还原事务：绝不删除目标副本，且若观察期内目标有任何变动（或旧备份缺失）则反向完整拷回最新数据
fn revert_transaction(
    mut rec: MoveRecord,
    whitelist: &[String],
    save_ledger: bool,
) -> Result<MoveRecord, String> {
    let src_clean = validate_local_abs_path(&rec.source_path)?;
    let dst_clean = validate_local_abs_path(&rec.target_path)?;
    let src = Path::new(&src_clean);
    let dst = Path::new(&dst_clean);

    if is_whitelisted(src, whitelist) || is_whitelisted(dst, whitelist) {
        return Err("源路径或目标路径命中用户白名单，已保守阻止还原".into());
    }
    let src_parent = src.parent().ok_or_else(|| "原路径缺少父目录".to_string())?;
    if has_reparse_ancestor_or_self(src_parent) {
        return Err("原路径父目录包含重解析点，已中止还原".into());
    }
    let src_md = std::fs::symlink_metadata(src).map_err(|_| "原路径不存在，无法自动还原".to_string())?;
    if (src_md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
        return Err("原路径已不是 NTFS 目录联接，为避免覆盖数据已中止自动还原".into());
    }
    let resolved = junction::get_target(src)
        .map_err(|e| format!("无法读取目录联接目标，已中止还原：{e}"))?;
    if norm_clean_lower(&resolved) != norm_clean_lower(dst) {
        return Err(format!(
            "目录联接当前指向「{}」，与记录目标「{}」不一致，已中止还原",
            resolved.display(),
            dst.display()
        ));
    }

    let dst_valid = match std::fs::symlink_metadata(dst) {
        Ok(m) => {
            if !m.file_type().is_dir()
                || (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
                || has_reparse_ancestor_or_self(dst)
            {
                return Err("安全拦截：目标目录结构异常（非真实目录或包含重解析点），已中止自动还原以防覆盖数据".into());
            }
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => {
            return Err(format!(
                "目标目录当前无法访问（可能是移动硬盘脱机或权限受限），已中止还原以防误判目标丢失：{e}"
            ));
        }
    };

    if dst_valid {
        verify_junction_points_to(src, dst, Some(&rec), true)?;
        let sample = sample_lock_paths(dst);
        match locks::processes_using_strict(&sample) {
            Ok(procs) if !procs.is_empty() => {
                return Err(format!(
                    "检测到占用进程：{}，请先完全退出软件后再还原",
                    procs.join("、")
                ));
            }
            Err(e) => {
                return Err(format!("无法完成严格占用锁检测（已保守阻止还原）：{e}"));
            }
            Ok(_) => {}
        }
    }

    let backup_opt: Option<PathBuf> = if !rec.backup_path.is_empty() {
        let bk_clean = validate_local_abs_path(&rec.backup_path).ok();
        bk_clean.and_then(|s| {
            let bp = PathBuf::from(s);
            if validate_backup_dir_for_record(src, &bp).is_ok()
                && !has_reparse_ancestor_or_self(&bp)
                && std::fs::symlink_metadata(&bp)
                    .map(|m| m.file_type().is_dir() && (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0)
                    .unwrap_or(false)
            {
                if rec.backup_volume_serial != 0 || rec.backup_file_index != 0 {
                    let id = object_identity(&bp)?;
                    if id.volume_serial != rec.backup_volume_serial
                        || id.file_index != rec.backup_file_index
                    {
                        return None;
                    }
                }
                Some(bp)
            } else {
                None
            }
        })
    } else {
        None
    };

    let dst_name = dst
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "app".into());
    let dst_archive = dst.with_file_name(format!(
        "{}.cleaner-reverted-{}-{}",
        dst_name,
        now_secs(),
        &random_token_hex()[..6]
    ));

    if let Some(ref backup) = backup_opt {
        if dst_valid && backup_matches_live(backup, dst) {
            // 目标与搬家快照完全一致：直接无损切回 .cleaner-old，且改名保留目标副本（不删除）
            remove_reparse_dir_only(src)?;
            if let Err(e) = rename_no_replace(backup, src) {
                return match junction::create(dst, src) {
                    Ok(()) => Err(format!("恢复原备份目录失败（已重新挂回目录联接）：{e}")),
                    Err(je) => Err(format!(
                        "恢复原备份目录失败（{e}），且重新挂回目录联接也失败（{je}）；您的完整数据仍安全保存在 {} 与 {}，请手动改回原目录名",
                        backup.display(),
                        dst.display()
                    )),
                };
            }
            match rename_no_replace(dst, &dst_archive) {
                Ok(()) => {
                    rec.reverted_backup_path = dst_archive.to_string_lossy().to_string();
                    rec.revert_note = format!(
                        "目标内容与搬家前一致，已秒级切回原目录；原目标副本已安全改名保留至 {}（未自动删除）。",
                        dst_archive.display()
                    );
                }
                Err(e) => {
                    rec.reverted_backup_path = dst_clean;
                    rec.revert_note = format!(
                        "已切回原目录，但目标副本改名失败（{e}），已原样保留未删除。"
                    );
                }
            }
            rec.backup_exists = false;
            rec.status = "reverted".into();
            rec.junction_valid = false;
            if save_ledger {
                upsert_record(&rec)?;
            }
            return Ok(rec);
        }
    }

    if dst_valid {
        // 目标在观察期发生过变更，或 .cleaner-old 已清理：反向完整拷回最新线上数据，双份副本均改名/原样保留
        let (total_bytes, total_files) = inspect_source_tree(dst)?;
        let src_drive = src_clean.get(..2).unwrap_or("C:");
        let (_, _, free) = win::disk_space_bytes(src_drive)
            .ok_or_else(|| format!("无法读取 {} 盘剩余空间，已保守中止反向还原", src_drive))?;
        let need = total_bytes.saturating_add(MIN_HEADROOM_BYTES);
        if free < need {
            return Err(format!(
                "{} 盘剩余空间不足（至少需 {}），无法把最新数据安全迁回",
                src_drive,
                crate::util::fmt_size(need)
            ));
        }
        let src_name = src
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "app".into());
        let stage = src.with_file_name(format!(
            ".cleaner-restore-{}-{}",
            src_name,
            random_token_hex()
        ));
        std::fs::create_dir(&stage).map_err(|e| format!("独占创建还原暂存目录失败：{e}"))?;
        let stage_id = match object_identity(&stage) {
            Some(id) => id,
            None => {
                let _ = std::fs::remove_dir(&stage);
                return Err("无法读取还原暂存目录标识".into());
            }
        };
        let rels = match copy_dir_into_exclusive_stage(
            dst,
            &stage,
            total_bytes,
            total_files,
            1,
            "正在反向复制最新数据回原盘…",
            &|_| {},
        ) {
            Ok(r) => r,
            Err(e) => {
                remove_owned_dir(&stage, stage_id);
                return Err(format!("反向复制失败（原联接与目标数据未受影响）：{e}"));
            }
        };
        if let Err(e) = verify_copy(dst, &stage, &rels) {
            remove_owned_dir(&stage, stage_id);
            return Err(format!("反向校验失败（原联接与目标数据未受影响）：{e}"));
        }
        if let Err(e) = remove_reparse_dir_only(src) {
            remove_owned_dir(&stage, stage_id);
            return Err(format!("解除原目录联接失败：{e}"));
        }
        if let Err(e) = rename_no_replace(&stage, src) {
            let j_res = junction::create(dst, src);
            remove_owned_dir(&stage, stage_id);
            return match j_res {
                Ok(()) => Err(format!("替换原路径失败（已恢复联接且目标数据完好）：{e}")),
                Err(je) => Err(format!(
                    "替换原路径失败（{e}），且重新挂回联接失败（{je}）；您的最新数据仍完整保存在 {}，请手动检查原路径",
                    dst.display()
                )),
            };
        }
        match rename_no_replace(dst, &dst_archive) {
            Ok(()) => {
                rec.reverted_backup_path = dst_archive.to_string_lossy().to_string();
                rec.revert_note = if backup_opt.is_some() {
                    format!(
                        "检测到观察期内存在新增或修改内容，已将最新数据完整拷回原路径；原目标已保留至 {}，原 .cleaner-old 备份亦完整保留（均未自动删除）。",
                        dst_archive.display()
                    )
                } else {
                    format!(
                        "已将最新数据完整拷回原路径；原目标副本已安全改名保留至 {}（未自动删除）。",
                        dst_archive.display()
                    )
                };
            }
            Err(e) => {
                rec.reverted_backup_path = dst_clean;
                rec.revert_note = format!(
                    "已将最新数据完整拷回原路径，但原目标改名失败（{e}），已原样保留未删除。"
                );
            }
        }
        rec.backup_exists = backup_opt.is_some();
    } else if let Some(backup) = backup_opt {
        // 悬空联接但搬家前备份仍在
        remove_reparse_dir_only(src)?;
        if let Err(e) = rename_no_replace(&backup, src) {
            return match junction::create(dst, src) {
                Ok(()) => Err(format!("恢复搬家前备份失败（已重新挂回原联接）：{e}")),
                Err(je) => Err(format!(
                    "恢复搬家前备份失败（{e}），且重挂原联接亦失败（{je}）；原备份仍完整保存在 {}，请手动改回原目录名",
                    backup.display()
                )),
            };
        }
        rec.backup_exists = false;
        rec.revert_note = "目标目录已不存在（悬空联接），已从搬家前 .cleaner-old 备份恢复原目录。".into();
    } else {
        return Err("目标目录和备份目录都不存在，无法自动还原".into());
    }

    rec.status = "reverted".into();
    rec.junction_valid = false;
    if save_ledger {
        upsert_record(&rec)?;
    }
    Ok(rec)
}

pub fn revert(id: &str, whitelist: &[String]) -> Result<MoveRecord, String> {
    let list = load_raw_records_strict()?;
    let rec = list
        .into_iter()
        .find(|x| x.id == id)
        .ok_or_else(|| "找不到该搬家记录".to_string())?;
    if path_needs_admin(&rec.source_path) || path_needs_admin(&rec.target_path) {
        let resp = call_elevated_ops(&MoveWorkerRequest {
            action: "revert".into(),
            app_name: String::new(),
            source_path: String::new(),
            target_drive: String::new(),
            record: Some(rec),
            whitelist: whitelist.to_vec(),
            startup_id: String::new(),
            enabled: false,
        })?;
        let out = resp.record.ok_or_else(|| "提权还原未返回记录".to_string())?;
        upsert_record(&out)?;
        return Ok(out);
    }
    revert_transaction(rec, whitelist, true)
}

pub fn run_elevated_startup(id: &str, enabled: bool) -> Result<crate::model::StartupItem, String> {
    let resp = call_elevated_ops(&MoveWorkerRequest {
        action: "startup".into(),
        app_name: String::new(),
        source_path: String::new(),
        target_drive: String::new(),
        record: None,
        whitelist: vec![],
        startup_id: id.into(),
        enabled,
    })?;
    resp.startup.ok_or_else(|| "提权修改启动项未返回结果".to_string())
}

/// `--ops-worker <req.json> <res.json> <blake3_sha>` 一次性提权入口（绝不直接读写管理员 %APPDATA% 台账）
pub fn ops_worker_entry(req_path: &str, res_path: &str, expected_sha: &str) {
    let parsed = job::read_verified_worker_request(req_path, expected_sha)
        .and_then(|b| serde_json::from_slice::<MoveWorkerRequest>(&b).map_err(|e| e.to_string()));
    let resp = match parsed {
        Err(e) => MoveWorkerResponse {
            ok: false,
            error: e,
            ..Default::default()
        },
        Ok(r) => match r.action.as_str() {
            "execute" => match execute_local(
                &r.app_name,
                &r.source_path,
                &r.target_drive,
                &r.whitelist,
                true,
                false,
                &|_| {},
            ) {
                Ok(rec) => MoveWorkerResponse {
                    ok: true,
                    record: Some(rec),
                    ..Default::default()
                },
                Err(e) => MoveWorkerResponse {
                    ok: false,
                    error: e,
                    ..Default::default()
                },
            },
            "purge" => match r.record {
                Some(rec) => match purge_backup_verified(&rec, &r.whitelist) {
                    Ok(bytes) => MoveWorkerResponse {
                        ok: true,
                        reclaimed_bytes: bytes,
                        ..Default::default()
                    },
                    Err(e) => MoveWorkerResponse {
                        ok: false,
                        error: e,
                        ..Default::default()
                    },
                },
                None => MoveWorkerResponse {
                    ok: false,
                    error: "提权请求缺少搬家记录".into(),
                    ..Default::default()
                },
            },
            "revert" => match r.record {
                Some(rec) => match revert_transaction(rec, &r.whitelist, false) {
                    Ok(done) => MoveWorkerResponse {
                        ok: true,
                        record: Some(done),
                        ..Default::default()
                    },
                    Err(e) => MoveWorkerResponse {
                        ok: false,
                        error: e,
                        ..Default::default()
                    },
                },
                None => MoveWorkerResponse {
                    ok: false,
                    error: "提权请求缺少搬家记录".into(),
                    ..Default::default()
                },
            },
            "startup" => match crate::organize::set_startup_enabled_local(&r.startup_id, r.enabled) {
                Ok(item) => MoveWorkerResponse {
                    ok: true,
                    startup: Some(item),
                    ..Default::default()
                },
                Err(e) => MoveWorkerResponse {
                    ok: false,
                    error: e,
                    ..Default::default()
                },
            },
            other => MoveWorkerResponse {
                ok: false,
                error: format!("未知操作：{}", other),
                ..Default::default()
            },
        },
    };
    let bytes = serde_json::to_vec(&resp).unwrap_or_else(|_| b"{\"ok\":false}".to_vec());
    if job::write_worker_response_exclusive(res_path, &bytes).is_err() {
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn junction_move_and_unchanged_revert_preserves_archive() {
        let base = std::env::temp_dir().join(format!("cleaner-mv-unchanged-{}", random_token_hex()));
        let src = base.join("DemoApp");
        let dst = base.join("TargetDrive").join("DemoApp");
        std::fs::create_dir_all(src.join("data")).unwrap();
        std::fs::write(src.join("app.exe"), vec![0x5Au8; 16 * 1024]).unwrap();
        std::fs::write(src.join("data").join("big.bin"), vec![0xA5u8; 180 * 1024]).unwrap();

        let rec = execute_transaction("DemoApp", &src, &dst, false, false, &|_| {})
            .expect("五步事务迁移应成功");
        assert!(junction::exists(&src).unwrap_or(false), "原路径应成为 NTFS junction");
        assert!(Path::new(&rec.backup_path).is_dir(), "应保留 .cleaner-old 备份目录");
        assert!(rec.target_file_index != 0, "应记录目标目录物理索引");

        let reverted = revert_transaction(rec.clone(), &[], false).expect("还原应成功");
        assert_eq!(reverted.status, "reverted");
        assert!(!is_reparse_point(&src), "还原后不再是 junction");
        assert!(src.join("data").join("big.bin").is_file(), "原文件应完整恢复");
        assert!(!reverted.reverted_backup_path.is_empty(), "应改名保留原目标副本");
        assert!(Path::new(&reverted.reverted_backup_path).is_dir(), "保留副本目录应存在");
        assert!(!dst.exists(), "原目标路径应已改名归档");
        assert!(!Path::new(&rec.backup_path).exists(), "未变更时应已切回原备份");

        let _ = safe_remove_dir_no_follow(&base);
    }

    #[test]
    fn revert_after_modification_preserves_new_data() {
        let base = std::env::temp_dir().join(format!("cleaner-mv-modified-{}", random_token_hex()));
        let src = base.join("SaveApp");
        let dst = base.join("TargetDrive").join("SaveApp");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("save.dat"), b"OLD_SAVE").unwrap();

        let rec = execute_transaction("SaveApp", &src, &dst, false, false, &|_| {})
            .expect("迁移应成功");
        // 通过 junction 在观察期内写入等长新内容（验证即使同长度同秒也不会被旧备份覆盖！）
        std::fs::write(src.join("save.dat"), b"NEW_DATA").unwrap();
        std::fs::write(src.join("extra.log"), b"added").unwrap();

        let reverted = revert_transaction(rec.clone(), &[], false).expect("还原应成功");
        assert_eq!(reverted.status, "reverted");
        assert!(!is_reparse_point(&src));
        assert_eq!(std::fs::read(src.join("save.dat")).unwrap(), b"NEW_DATA");
        assert_eq!(std::fs::read(src.join("extra.log")).unwrap(), b"added");
        assert!(Path::new(&rec.backup_path).is_dir(), "旧备份应保持原样未删除");
        assert!(Path::new(&reverted.reverted_backup_path).is_dir(), "目标副本应改名保留未删除");

        let _ = safe_remove_dir_no_follow(&base);
    }

    #[test]
    fn move_rejects_nested_junction() {
        let base = std::env::temp_dir().join(format!("cleaner-mv-nested-{}", random_token_hex()));
        let src = base.join("AppWithLink");
        let outside = base.join("Outside");
        let dst = base.join("TargetDrive").join("AppWithLink");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), b"keep").unwrap();
        junction::create(&outside, src.join("linked")).unwrap();

        let err = execute_transaction("AppWithLink", &src, &dst, false, false, &|_| {})
            .expect_err("包含嵌套 junction 时必须拒绝搬家");
        assert!(err.contains("重解析点") || err.contains("联接"));
        assert!(outside.join("secret.txt").is_file());

        let _ = safe_remove_dir_no_follow(&base);
    }

    #[test]
    fn move_blocks_system_and_high_risk_paths() {
        assert!(move_source_forbidden(r"C:\Windows\System32", &[]).is_some());
        assert!(move_source_forbidden(r"C:\Program Files", &[]).is_some());
        assert!(move_source_forbidden(r"C:\Users\me\Documents", &[]).is_some());
        assert!(move_source_forbidden(r"C:\Program Files (x86)\Microsoft\Edge", &[]).is_some());
        assert!(move_source_forbidden(r"C:\Users\me\AppData\Local\Microsoft\OneDrive", &[]).is_some());
        assert!(move_source_forbidden(r"C:\Program Files\SomeApp", &[]).is_none());
    }

    #[test]
    fn compute_target_qualifies_generic_leaf() {
        let out = compute_target_path(Path::new(r"C:\Program Files\MyTool\Application"), "D:");
        assert_eq!(out, PathBuf::from(r"D:\CleanerApps\MyTool-Application"));
    }

    #[test]
    fn purge_blocks_shrunk_target_and_legacy_zero_ids() {
        let base = std::env::temp_dir().join(format!("cleaner-mv-purge-{}", random_token_hex()));
        let src = base.join("GameApp");
        let dst = base.join("TargetDrive").join("GameApp");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("game.exe"), vec![1u8; 4096]).unwrap();
        std::fs::write(src.join("save.bin"), vec![2u8; 4096]).unwrap();

        let rec = execute_transaction("GameApp", &src, &dst, false, false, &|_| {}).unwrap();
        assert!(rec.backup_file_index != 0);

        // 缺少物理索引的历史记录必须拦截
        let mut legacy = rec.clone();
        legacy.backup_volume_serial = 0;
        legacy.backup_file_index = 0;
        assert!(purge_backup_verified(&legacy, &[]).is_err());

        // 删除目标中一个文件模拟不完整副本，purge 必须拦截以保留最后完整备份
        std::fs::remove_file(dst.join("save.bin")).unwrap();
        assert!(purge_backup_verified(&rec, &[]).is_err());
        assert!(Path::new(&rec.backup_path).join("save.bin").is_file());

        // 即使补上一个更大体积的同名无关文件使总数与总字节达标，因缺少相对路径 save.bin 仍必须拦截！
        std::fs::write(dst.join("other.bin"), vec![9u8; 8192]).unwrap();
        let err = purge_backup_verified(&rec, &[]).expect_err("等体积替换缺失文件时必须拦截删备份");
        assert!(err.contains("save.bin"));
        assert!(Path::new(&rec.backup_path).join("save.bin").is_file());

        let _ = safe_remove_dir_no_follow(&base);
    }

    #[test]
    fn move_rejects_embedded_anticheat_subdirectory() {
        let base = std::env::temp_dir().join(format!("cleaner-mv-ac-{}", random_token_hex()));
        let src = base.join("NormalGameTitle");
        let ac = src.join("EasyAntiCheat");
        let dst = base.join("TargetDrive").join("NormalGameTitle");
        std::fs::create_dir_all(&ac).unwrap();
        std::fs::write(ac.join("eac.sys"), b"ac").unwrap();

        let err = execute_transaction("NormalGameTitle", &src, &dst, false, false, &|_| {})
            .expect_err("内含反作弊子目录时必须保守拒绝搬家");
        assert!(err.contains("反作弊") || err.contains("高风险"));

        let _ = safe_remove_dir_no_follow(&base);
    }
}
