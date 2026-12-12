use crate::model::{
    DiagnoseAction, DiagnoseEntry, DiagnoseGroup, DiskDiagnoseResult, DiskInfo, ScanProgress,
    SnapshotDiffSummary,
};
use crate::util::{
    atomic_write_bytes, fmt_size, has_reparse_ancestor_or_self, is_reparse_point, now_secs,
    path_has_component_prefix,
};
use crate::win;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};
use walkdir::WalkDir;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
const FILE_ATTRIBUTE_UNPINNED: u32 = 0x0010_0000;
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
const CLOUD_PLACEHOLDER_MASK: u32 = FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_UNPINNED
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SECS_7D: u64 = 7 * 86_400;
const SECS_30D: u64 = 30 * 86_400;
const MIN_ENTRY_BYTES: u64 = 25 * 1024 * 1024; // 25 MB 以上展示在明细列表中
const MIN_RECENT_GROWER_BYTES: u64 = 80 * 1024 * 1024; // 近 30 天新增 ≥ 80 MB 进入增长榜
const MIN_DELTA_GROWER_BYTES: i64 = 20 * 1024 * 1024; // 快照净增 ≥ 20 MB 进入对比增长榜
const MAX_SNAPSHOTS: usize = 30;
const DEDUP_WINDOW_SECS: u64 = 600;
const DEDUP_DELTA_BYTES: u64 = 10 * 1024 * 1024;
const WORKER_THREADS: usize = 8;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct SnapshotDirRecord {
    path: String,
    name: String,
    group_id: String,
    bytes: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct DiskSnapshot {
    scanned_at: u64,
    used_bytes: u64,
    free_bytes: u64,
    groups: HashMap<String, u64>,
    dirs: Vec<SnapshotDirRecord>,
}

#[derive(Clone, Debug, Default)]
struct DirStats {
    bytes: u64,
    recent_7d: u64,
    recent_30d: u64,
    truncated: bool,
}

#[derive(Clone)]
struct ScanTask {
    group_id: &'static str,
    name: String,
    path: PathBuf,
    tag: String,
    note: String,
    excluded: Vec<String>,
    per_task_budget_ms: u64,
    hardlink_note: bool,
    detail_children: Vec<(&'static str, &'static str)>,
    exclude_from_recent: bool,
}

struct TaskOutcome {
    entry: DiagnoseEntry,
    exclude_from_recent: bool,
    counts_toward_bar: bool,
    truncated: bool,
}

fn norm_key(p: &Path) -> String {
    p.to_string_lossy()
        .trim()
        .trim_end_matches('\\')
        .replace('/', "\\")
        .to_ascii_lowercase()
}

fn snapshots_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("cleaner")
        .join("disk_snapshots.json")
}

fn load_snapshots(path: &Path) -> Vec<DiskSnapshot> {
    if std::fs::symlink_metadata(path)
        .map(|m| (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
        .unwrap_or(false)
    {
        return Vec::new();
    }
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<DiskSnapshot>>(&s).ok())
        .unwrap_or_default()
}

fn save_snapshots(path: &Path, list: &[DiskSnapshot]) {
    if let Ok(txt) = serde_json::to_string(list) {
        let _ = atomic_write_bytes(path, txt.as_bytes());
    }
}

fn record_snapshot(path: &Path, snap: DiskSnapshot) -> (Vec<DiskSnapshot>, usize) {
    let mut history = load_snapshots(path);
    let prior = history.clone();
    if let Some(last) = history.last_mut() {
        let dt = snap.scanned_at.saturating_sub(last.scanned_at);
        let diff = snap.used_bytes.abs_diff(last.used_bytes);
        if dt < DEDUP_WINDOW_SECS && diff < DEDUP_DELTA_BYTES {
            *last = snap;
        } else {
            history.push(snap);
        }
    } else {
        history.push(snap);
    }
    if history.len() > MAX_SNAPSHOTS {
        let drop_n = history.len() - MAX_SNAPSHOTS;
        history.drain(..drop_n);
    }
    let count = history.len();
    save_snapshots(path, &history);
    (prior, count)
}

fn fmt_elapsed_label(now: u64, then: u64) -> String {
    let dt = now.saturating_sub(then);
    if dt < 120 {
        "刚刚".into()
    } else if dt < 3600 {
        format!("{} 分钟前", dt / 60)
    } else if dt < 86_400 {
        format!("{} 小时前", dt / 3600)
    } else {
        format!("{} 天前", dt / 86_400)
    }
}

fn build_diff_summary(
    baseline: &DiskSnapshot,
    now: u64,
    cur_used: u64,
    cur_entries: &[DiagnoseEntry],
) -> SnapshotDiffSummary {
    let base_map: HashMap<String, u64> = baseline
        .dirs
        .iter()
        .map(|d| (d.path.to_ascii_lowercase(), d.bytes))
        .collect();
    // 若基线快照当年受条数上限截断，仅对比基线中已记录的路径，或明显高于基线末尾体积的新大目录，防未入榜目录误报暴涨
    let base_min_tracked = baseline
        .dirs
        .iter()
        .map(|d| d.bytes)
        .min()
        .unwrap_or(0);
    let base_possibly_capped = baseline.dirs.len() >= 80;
    let mut growers = Vec::new();
    for e in cur_entries {
        if e.hardlink_note || e.locked || e.path.is_empty() {
            continue;
        }
        let key = e.path.to_ascii_lowercase();
        let prev_b = match base_map.get(&key) {
            Some(&b) => b,
            None => {
                if base_possibly_capped
                    && e.bytes <= base_min_tracked.saturating_add(MIN_DELTA_GROWER_BYTES as u64)
                {
                    continue;
                }
                0
            }
        };
        let delta = e.bytes as i128 - prev_b as i128;
        if delta >= MIN_DELTA_GROWER_BYTES as i128 {
            let mut item = e.clone();
            item.delta_bytes = Some(delta.clamp(i64::MIN as i128, i64::MAX as i128) as i64);
            growers.push(item);
        }
    }
    growers.sort_by(|a, b| b.delta_bytes.unwrap_or(0).cmp(&a.delta_bytes.unwrap_or(0)));
    growers.truncate(12);
    let used_delta = (cur_used as i128 - baseline.used_bytes as i128)
        .clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    SnapshotDiffSummary {
        baseline_time: baseline.scanned_at,
        baseline_label: fmt_elapsed_label(now, baseline.scanned_at),
        baseline_used_bytes: baseline.used_bytes,
        used_delta_bytes: used_delta,
        growers,
    }
}

fn is_excluded(p: &Path, excluded: &[String]) -> bool {
    if excluded.is_empty() {
        return false;
    }
    let key = norm_key(p);
    excluded.iter().any(|ex| path_has_component_prefix(&key, ex))
}

fn walk_dir_stats(
    root: &Path,
    excluded: &[String],
    now: u64,
    global_start: Instant,
    global_budget: Duration,
    task_budget: Duration,
) -> DirStats {
    if has_reparse_ancestor_or_self(root) {
        return DirStats::default();
    }
    let task_start = Instant::now();
    let mut out = DirStats::default();
    let mut seen: u64 = 0;

    let walker = WalkDir::new(root)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            if e.path_is_symlink() {
                return false;
            }
            if let Ok(md) = e.metadata() {
                if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                    return false;
                }
            } else if is_reparse_point(e.path()) {
                return false;
            }
            !is_excluded(e.path(), excluded)
        });

    for entry in walker.filter_map(|e| e.ok()) {
        seen += 1;
        if (seen & 511) == 0 && (task_start.elapsed() > task_budget || global_start.elapsed() > global_budget) {
            out.truncated = true;
            break;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        // Windows 上 WalkDir::DirEntry::metadata() 直接读取 FindNextFile 缓存，免二次开句柄
        let Ok(md) = entry.metadata().or_else(|_| std::fs::symlink_metadata(entry.path())) else {
            continue;
        };
        let attrs = md.file_attributes();
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || (attrs & CLOUD_PLACEHOLDER_MASK) != 0 {
            continue;
        }
        let len = md.len();
        out.bytes = out.bytes.saturating_add(len);
        if let Ok(mtime) = md.modified() {
            if let Ok(d) = mtime.duration_since(UNIX_EPOCH) {
                let age = now.saturating_sub(d.as_secs());
                if age <= SECS_30D {
                    out.recent_30d = out.recent_30d.saturating_add(len);
                    if age <= SECS_7D {
                        out.recent_7d = out.recent_7d.saturating_add(len);
                    }
                }
            }
        }
    }
    out
}

/// 使用目录枚举缓存读取 C:\ 根目录被内核独占的系统文件（pagefile.sys / hiberfil.sys / swapfile.sys）
fn read_root_special_files(root: &Path) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    let Ok(rd) = std::fs::read_dir(root) else {
        return map;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if !matches!(name.as_str(), "pagefile.sys" | "hiberfil.sys" | "swapfile.sys") {
            continue;
        }
        let md = std::fs::symlink_metadata(e.path()).or_else(|_| e.metadata());
        if let Ok(m) = md {
            if (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0 && m.file_type().is_file() {
                map.insert(name, m.len());
            }
        }
    }
    map
}

#[link(name = "kernel32")]
extern "system" {
    fn MultiByteToWideChar(
        code_page: u32,
        flags: u32,
        multi_byte: *const u8,
        cb_multi_byte: i32,
        wide_char: *mut u16,
        cch_wide_char: i32,
    ) -> i32;
}

/// 优先按 UTF-8 解码子进程输出，失败时回退 Windows OEM 代码页（兼容简体中文 CP936）
fn decode_console_bytes(raw: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    if raw.is_empty() || raw.len() > i32::MAX as usize {
        return String::from_utf8_lossy(raw).into_owned();
    }
    const CP_OEMCP: u32 = 1;
    let needed = unsafe {
        MultiByteToWideChar(
            CP_OEMCP,
            0,
            raw.as_ptr(),
            raw.len() as i32,
            std::ptr::null_mut(),
            0,
        )
    };
    if needed <= 0 {
        return String::from_utf8_lossy(raw).into_owned();
    }
    let mut wide = vec![0u16; needed as usize];
    let written = unsafe {
        MultiByteToWideChar(
            CP_OEMCP,
            0,
            raw.as_ptr(),
            raw.len() as i32,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return String::from_utf8_lossy(raw).into_owned();
    }
    String::from_utf16_lossy(&wide[..written as usize])
}

fn parse_size_token(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.' || bytes[i] == b',') {
                i += 1;
            }
            let raw_num = &text[start..i];
            let num_str = if raw_num.contains(',') && !raw_num.contains('.') {
                let last_comma = raw_num.rfind(',').unwrap_or(0);
                let after = &raw_num[last_comma + 1..];
                if after.len() == 3 && raw_num.len() > 4 {
                    raw_num.replace(',', "")
                } else {
                    raw_num.replace(',', ".")
                }
            } else {
                raw_num.replace(',', "")
            };
            let rest = text[i..].trim_start();
            let mult: f64 = if rest.starts_with("字节") {
                1.0
            } else {
                let unit: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .collect::<String>()
                    .to_ascii_uppercase();
                match unit.as_str() {
                    "B" | "BYTES" => 1.0,
                    "KB" | "K" => 1024.0,
                    "MB" | "M" => 1024.0 * 1024.0,
                    "GB" | "G" => 1024.0 * 1024.0 * 1024.0,
                    "TB" | "T" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
                    _ => continue,
                }
            };
            if let Ok(val) = num_str.parse::<f64>() {
                if val.is_finite() && val >= 0.0 {
                    return Some((val * mult).round() as u64);
                }
            }
        } else {
            i += 1;
        }
    }
    None
}

/// 解析 `vssadmin list shadowstorage /for=C:` 输出（兼容中英文 Windows 区域设置）
fn parse_vss_used_bytes(output: &str) -> Option<u64> {
    let low = output.to_ascii_lowercase();
    if low.contains("no items found") || output.contains("找不到符合查询的项目") {
        return Some(0);
    }
    let mut total: u64 = 0;
    let mut matched = false;
    for line in output.lines() {
        let trimmed = line.trim();
        let l = trimmed.to_ascii_lowercase();
        let is_used_line = l.starts_with("used shadow copy storage space")
            || trimmed.starts_with("已用卷影复制存储空间");
        if is_used_line {
            let rhs = trimmed
                .split_once(':')
                .or_else(|| trimmed.split_once('：'))
                .map(|(_, r)| r)
                .unwrap_or(trimmed);
            if let Some(b) = parse_size_token(rhs) {
                total = total.saturating_add(b);
                matched = true;
            }
        }
    }
    if matched { Some(total) } else { None }
}

fn query_shadow_storage_c() -> Option<u64> {
    if !win::is_elevated() {
        return None;
    }
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let exe = format!(r"{}\System32\vssadmin.exe", sys_root);
    let mut child = std::process::Command::new(&exe)
        .args(["list", "shadowstorage", "/for=C:"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    let txt = decode_console_bytes(&out.stdout);
    parse_vss_used_bytes(&txt)
}

fn add_unique_dir(
    tasks: &mut Vec<ScanTask>,
    claimed: &mut HashSet<String>,
    claimed_list: &mut Vec<String>,
    task: ScanTask,
) {
    if !task.path.is_dir() || has_reparse_ancestor_or_self(&task.path) {
        return;
    }
    let key = norm_key(&task.path);
    if !claimed.insert(key.clone()) {
        return;
    }
    claimed_list.push(key);
    tasks.push(task);
}

fn is_on_c(p: &Path) -> bool {
    let s = p.to_string_lossy();
    s.len() >= 2 && s.as_bytes()[0].eq_ignore_ascii_case(&b'C') && s.as_bytes()[1] == b':'
}

fn build_scan_tasks() -> Vec<ScanTask> {
    let mut tasks = Vec::new();
    let mut claimed = HashSet::new();
    let mut claimed_list = Vec::new();

    let sys_root = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()));
    let user_prof = std::env::var("USERPROFILE").ok().map(PathBuf::from);
    let local_app = std::env::var("LOCALAPPDATA").ok().map(PathBuf::from);
    let roaming_app = std::env::var("APPDATA").ok().map(PathBuf::from);
    let prog_data = PathBuf::from(std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into()));

    // 1. 系统更新与驱动备份（sys_grow）
    let sys_specs: Vec<(&str, PathBuf, &str, &str, u64, bool, bool)> = vec![
        (
            "旧版 Windows 备份",
            PathBuf::from(r"C:\Windows.old"),
            "升级残留",
            "系统大版本升级留下的旧系统备份，确认当前系统稳定后可用「Windows 磁盘清理」安全删除",
            2800,
            false,
            false,
        ),
        (
            "Windows 升级临时目录",
            PathBuf::from(r"C:\$Windows.~BT"),
            "升级残留",
            "系统升级下载的临时文件，建议通过「Windows 磁盘清理 → 清理系统文件」移除",
            2200,
            false,
            false,
        ),
        (
            "Windows 安装临时目录",
            PathBuf::from(r"C:\$Windows.~WS"),
            "升级残留",
            "Windows 升级助手缓存目录，升级完成后可用系统磁盘清理释放",
            2200,
            false,
            false,
        ),
        (
            "Windows 更新下载缓存",
            sys_root.join(r"SoftwareDistribution\Download"),
            "更新缓存",
            "已下载的系统更新安装包，可用一键清理或 Windows 磁盘清理安全释放",
            2000,
            false,
            false,
        ),
        (
            "历史硬件驱动包库",
            sys_root.join(r"System32\DriverStore"),
            "系统组件",
            "显卡与主板更新后会保留旧版驱动副本，切勿手动删文件夹，请用系统磁盘清理「设备驱动程序包」清理",
            2600,
            false,
            true,
        ),
        (
            "Windows 更新组件库",
            sys_root.join("WinSxS"),
            "含硬链接共享",
            "系统补丁与组件仓库，内含大量硬链接共享文件（统计值偏高，切勿手动删除，可用官方 DISM 命令瘦身）",
            2400,
            true,
            true,
        ),
        (
            "软件安装补丁库",
            sys_root.join("Installer"),
            "系统受保护",
            "已安装程序修复与卸载必需的补丁包，严禁手动删除目录",
            2000,
            false,
            true,
        ),
        (
            "安装程序本地缓存",
            prog_data.join("Package Cache"),
            "安装依赖",
            "常用软件与运行库保留的卸载/修复缓存，卸载对应软件时会自动减少，勿直接整目录删除",
            2000,
            false,
            true,
        ),
    ];
    for (name, path, tag, note, budget, hardlink, no_recent) in sys_specs {
        if !is_on_c(&path) {
            continue;
        }
        add_unique_dir(
            &mut tasks,
            &mut claimed,
            &mut claimed_list,
            ScanTask {
                group_id: "sys_grow",
                name: name.into(),
                path,
                tag: tag.into(),
                note: note.into(),
                excluded: Vec::new(),
                per_task_budget_ms: budget,
                hardlink_note: hardlink,
                detail_children: Vec::new(),
                exclude_from_recent: no_recent,
            },
        );
    }

    // 2. 社交软件与浏览器离线数据（chat_browser）
    let (wx3_roots, wx4_roots) = win::wechat_roots();
    for r in wx4_roots.into_iter().filter(|p| is_on_c(p)) {
        add_unique_dir(
            &mut tasks,
            &mut claimed,
            &mut claimed_list,
            ScanTask {
                group_id: "chat_browser",
                name: "微信 4.x 聊天与文件".into(),
                path: r,
                tag: "聊天数据".into(),
                note: "聊天记录与收发图片视频，建议在微信「设置 → 账号与存储」将存储位置迁到其他盘".into(),
                excluded: Vec::new(),
                per_task_budget_ms: 2800,
                hardlink_note: false,
                detail_children: Vec::new(),
                exclude_from_recent: false,
            },
        );
    }
    for r in wx3_roots.into_iter().filter(|p| is_on_c(p)) {
        add_unique_dir(
            &mut tasks,
            &mut claimed,
            &mut claimed_list,
            ScanTask {
                group_id: "chat_browser",
                name: "微信聊天与文件".into(),
                path: r,
                tag: "聊天数据".into(),
                note: "聊天记录与收发图片视频，建议在微信「设置 → 文件管理」把目录迁到其他盘".into(),
                excluded: Vec::new(),
                per_task_budget_ms: 2800,
                hardlink_note: false,
                detail_children: Vec::new(),
                exclude_from_recent: false,
            },
        );
    }

    let mut chat_specs: Vec<(&str, PathBuf, &str, &str, Vec<(&'static str, &'static str)>)> = Vec::new();
    if let Some(ref ap) = roaming_app {
        chat_specs.push((
            "微信 4.x 组件与更新数据",
            ap.join(r"Tencent\xwechat"),
            "社交应用",
            "即便聊天记录已在其他盘，微信仍会在此存放运行组件、小程序插件与更新包（更新包可用一键清理清掉）",
            vec![("运行组件", "radium"), ("更新包", "update"), ("插件", "XPlugin")],
        ));
        chat_specs.push((
            "微信旧版组件与插件",
            ap.join(r"Tencent\WeChat"),
            "社交应用",
            "旧版微信插件与配置数据，若已长期改用微信 4.x 可在确认后清理旧插件缓存",
            vec![("插件", "XPlugin")],
        ));
        chat_specs.push((
            "QQ 运行与缓存数据",
            ap.join(r"Tencent\QQ"),
            "社交应用",
            "QQ 组件、表情与临时缓存；聊天记录请在 QQ 设置里调整存储位置",
            vec![],
        ));
        chat_specs.push((
            "QQ NT 应用数据",
            ap.join(r"Tencent\QQNT"),
            "社交应用",
            "新版 QQ 的配置与插件目录；大体积聊天媒体建议在 QQ 内「存储管理」清理",
            vec![],
        ));
        chat_specs.push((
            "企业微信应用数据",
            ap.join(r"Tencent\WXWork"),
            "办公社交",
            "企业微信运行数据与缓存，可在软件内「设置 → 文档/文件管理」迁移存储位置",
            vec![],
        ));
        chat_specs.push((
            "钉钉应用数据",
            ap.join("DingTalk"),
            "办公社交",
            "钉钉离线缓存与收发文件，可在钉钉设置中清理缓存或更改文件保存位置",
            vec![],
        ));
        chat_specs.push((
            "飞书应用数据",
            ap.join("LarkShell"),
            "办公社交",
            "飞书运行组件与本地离线数据，建议在飞书设置中清理缓存",
            vec![],
        ));
        chat_specs.push((
            "Telegram 本地数据",
            ap.join("Telegram Desktop"),
            "社交应用",
            "Telegram 默认长期缓存媒体文件，可在软件「设置 → 高级 → 管理本地存储」设自动清理上限",
            vec![],
        ));
        chat_specs.push((
            "Discord 缓存与数据",
            ap.join("discord"),
            "社交应用",
            "Discord 语音插件与图片视频缓存，临时缓存可由一键清理释放",
            vec![],
        ));
        chat_specs.push((
            "WeGame 平台数据",
            ap.join(r"Tencent\WeGame"),
            "游戏平台",
            "WeGame 客户端缓存、社区资源与更新记录",
            vec![],
        ));
        chat_specs.push((
            "WPS 办公缓存与配置",
            ap.join("kingsoft"),
            "办公软件",
            "含 WPS 插件、模板与自动备份，请勿直接删整个目录（避免丢失未保存文档备份）",
            vec![],
        ));
        chat_specs.push((
            "腾讯会议数据",
            ap.join(r"Tencent\WeMeet"),
            "办公社交",
            "会议插件、虚拟背景与本地缓存",
            vec![],
        ));
        chat_specs.push((
            "百度网盘应用数据",
            ap.join("baidu"),
            "网盘工具",
            "网盘索引、缩略图与运行缓存",
            vec![],
        ));
    }
    if let Some(ref la) = local_app {
        chat_specs.push((
            "Microsoft Edge 浏览器数据",
            la.join(r"Microsoft\Edge\User Data"),
            "浏览器数据",
            "含常规缓存、网页离线存储（WebStorage / IndexedDB）与登录态；常规缓存已进一键清理，网页大站离线数据可在 Edge「设置 → Cookie 和网站权限」按站点清理",
            vec![
                ("网页离线存储", r"Default\WebStorage"),
                ("离线服务缓存", r"Default\Service Worker"),
                ("网页数据库", r"Default\IndexedDB"),
                ("常规缓存", r"Default\Cache"),
            ],
        ));
        chat_specs.push((
            "Google Chrome 浏览器数据",
            la.join(r"Google\Chrome\User Data"),
            "浏览器数据",
            "含常规缓存、扩展与网页离线数据；常规缓存已进一键清理，勿直接删整个目录以免丢书签与密码",
            vec![
                ("网页离线存储", r"Default\WebStorage"),
                ("离线服务缓存", r"Default\Service Worker"),
                ("网页数据库", r"Default\IndexedDB"),
                ("常规缓存", r"Default\Cache"),
            ],
        ));
        chat_specs.push((
            "Brave 浏览器数据",
            la.join(r"BraveSoftware\Brave-Browser\User Data"),
            "浏览器数据",
            "浏览器缓存、扩展与网页离线数据，常规缓存可安全清理",
            vec![],
        ));
        chat_specs.push((
            "Firefox 浏览器缓存",
            la.join(r"Mozilla\Firefox"),
            "浏览器数据",
            "Firefox 网页与脚本缓存目录",
            vec![],
        ));
        chat_specs.push((
            "剪映专业版数据与草稿",
            la.join("JianyingPro"),
            "影音剪辑",
            "含剪辑草稿、素材代理与特效缓存，建议在剪映设置里把「草稿位置」与「缓存位置」改到其他盘",
            vec![("缓存", r"User Data\Cache"), ("草稿", r"User Data\Projects")],
        ));
        chat_specs.push((
            "网易云音乐缓存",
            la.join(r"NetEase\CloudMusic"),
            "影音娱乐",
            "离线听歌缓存日积月累很大，可在软件「设置 → 下载设置」清理并改到其他盘",
            vec![],
        ));
    }
    let doc_dir = dirs::document_dir().or_else(|| user_prof.as_ref().map(|u| u.join("Documents")));
    if let Some(ref dd) = doc_dir {
        if is_on_c(dd) {
            for (name, sub, note) in [
                (
                    "QQ 聊天文件（Tencent Files）",
                    "Tencent Files",
                    "QQ 聊天记录与收发文件，建议在 QQ「设置 → 文件管理」迁到其他盘",
                ),
                (
                    "企业微信文件（WXWork）",
                    "WXWork",
                    "企业微信收发的工作文件与缓存，可在软件设置中迁移到其他盘",
                ),
            ] {
                chat_specs.push((name, dd.join(sub), "聊天数据", note, vec![]));
            }
        }
    }
    for (name, path, tag, note, detail_children) in chat_specs {
        if !is_on_c(&path) {
            continue;
        }
        add_unique_dir(
            &mut tasks,
            &mut claimed,
            &mut claimed_list,
            ScanTask {
                group_id: "chat_browser",
                name: name.into(),
                path,
                tag: tag.into(),
                note: note.into(),
                excluded: Vec::new(),
                per_task_budget_ms: 2600,
                hardlink_note: false,
                detail_children,
                exclude_from_recent: false,
            },
        );
    }

    // 记录已被 chat_browser / sys_grow 认领的前缀，供父级遍历去重
    let pre_claimed = claimed_list.clone();

    // 3. 个人文件库（personal）
    let personal_specs: Vec<(&str, Option<PathBuf>, &str)> = vec![
        ("下载（Downloads）", dirs::download_dir().or_else(|| user_prof.as_ref().map(|u| u.join("Downloads"))), "安装包、压缩包与浏览器下载最容易堆积，定期清理即可腾出大量空间"),
        ("桌面（Desktop）", dirs::desktop_dir().or_else(|| user_prof.as_ref().map(|u| u.join("Desktop"))), "桌面文件实际都保存在 C 盘，大视频与归档文件夹建议移到其他盘"),
        ("文档（Documents）", doc_dir.clone(), "软件配置、游戏存档与办公文档（已自动扣除上方统计的微信/QQ 目录）"),
        ("视频（Videos）", dirs::video_dir().or_else(|| user_prof.as_ref().map(|u| u.join("Videos"))), "录屏与剪辑导出文件体积通常很大，建议转存到其他盘"),
        ("图片（Pictures）", dirs::picture_dir().or_else(|| user_prof.as_ref().map(|u| u.join("Pictures"))), "截图、相册与素材目录"),
        ("音乐（Music）", dirs::audio_dir().or_else(|| user_prof.as_ref().map(|u| u.join("Music"))), "本地音频与无损曲库"),
    ];
    for (name, maybe_p, note) in personal_specs {
        let Some(p) = maybe_p else { continue };
        if !is_on_c(&p) {
            continue;
        }
        let p_key = norm_key(&p);
        let excluded: Vec<String> = pre_claimed
            .iter()
            .filter(|ex| path_has_component_prefix(ex, &p_key) && ex.as_str() != p_key)
            .cloned()
            .collect();
        add_unique_dir(
            &mut tasks,
            &mut claimed,
            &mut claimed_list,
            ScanTask {
                group_id: "personal",
                name: name.into(),
                path: p,
                tag: "个人文件".into(),
                note: note.into(),
                excluded,
                per_task_budget_ms: 2600,
                hardlink_note: false,
                detail_children: Vec::new(),
                exclude_from_recent: false,
            },
        );
    }

    let skip_user_dirs: HashSet<&'static str> = [
        "appdata",
        "desktop",
        "documents",
        "downloads",
        "pictures",
        "videos",
        "music",
        "application data",
        "cookies",
        "local settings",
        "my documents",
        "nethood",
        "printhood",
        "recent",
        "sendto",
        "start menu",
        "templates",
    ]
    .into_iter()
    .collect();

    // 4. 用户目录隐藏文件夹 & AppData / ProgramData 其他大目录（user_app）
    if let Some(ref up) = user_prof {
        if is_on_c(up) {
            if let Ok(rd) = std::fs::read_dir(up) {
                for e in rd.flatten() {
                    let ep = e.path();
                    if !ep.is_dir() || is_reparse_point(&ep) {
                        continue;
                    }
                    let fname = e.file_name().to_string_lossy().to_string();
                    if skip_user_dirs.contains(fname.to_ascii_lowercase().as_str()) {
                        continue;
                    }
                    let is_dot = fname.starts_with('.');
                    let ep_key = norm_key(&ep);
                    let excluded: Vec<String> = claimed_list
                        .iter()
                        .filter(|ex| path_has_component_prefix(ex, &ep_key) && ex.as_str() != ep_key)
                        .cloned()
                        .collect();
                    add_unique_dir(
                        &mut tasks,
                        &mut claimed,
                        &mut claimed_list,
                        ScanTask {
                            group_id: "user_app",
                            name: fname,
                            path: ep,
                            tag: if is_dot { "隐藏工具目录" } else { "用户目录" }.into(),
                            note: if is_dot {
                                "软件或工具在用户根目录沉淀的隐藏缓存、历史记录与本地环境，常见为 C 盘越用越小的来源；可点「问 AI」核对哪些子目录能安全清理"
                            } else {
                                "用户根目录下的独立文件夹，可打开确认是否可迁移到其他盘"
                            }
                            .into(),
                            excluded,
                            per_task_budget_ms: 2200,
                            hardlink_note: false,
                            detail_children: Vec::new(),
                            exclude_from_recent: false,
                        },
                    );
                }
            }
        }
    }

    for (base_opt, scope_tag) in [
        (local_app.as_ref(), "本地应用数据"),
        (roaming_app.as_ref(), "漫游应用数据"),
        (Some(&prog_data), "公共应用数据"),
    ] {
        let Some(base) = base_opt else { continue };
        if !is_on_c(base) || has_reparse_ancestor_or_self(base) {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(base) else { continue };
        for e in rd.flatten() {
            let ep = e.path();
            if !ep.is_dir() || is_reparse_point(&ep) {
                continue;
            }
            let fname = e.file_name().to_string_lossy().to_string();
            let low = fname.to_ascii_lowercase();
            if matches!(low.as_str(), "temp" | "application data" | "desktop" | "documents" | "start menu" | "templates") {
                continue;
            }
            let ep_key = norm_key(&ep);
            if claimed.contains(&ep_key) {
                continue;
            }
            let excluded: Vec<String> = claimed_list
                .iter()
                .filter(|ex| path_has_component_prefix(ex, &ep_key) && ex.as_str() != ep_key)
                .cloned()
                .collect();
            let note = if excluded.is_empty() {
                "软件存放在 C 盘的运行组件、缓存或离线数据，可展开「打开」或让右侧 AI 检查子目录"
            } else {
                "该厂商其余软件的数据占用（已自动扣除上方单独列出的微信 / 浏览器等目录，不重复计算）"
            };
            add_unique_dir(
                &mut tasks,
                &mut claimed,
                &mut claimed_list,
                ScanTask {
                    group_id: "user_app",
                    name: format!("{}（{}）", fname, scope_tag.trim_end_matches("应用数据")),
                    path: ep,
                    tag: scope_tag.into(),
                    note: note.into(),
                    excluded,
                    per_task_budget_ms: 1800,
                    hardlink_note: false,
                    detail_children: Vec::new(),
                    exclude_from_recent: false,
                },
            );
        }
    }

    // 5. 已安装软件目录（apps）
    for (base_str, tag) in [
        (r"C:\Program Files", "64 位软件"),
        (r"C:\Program Files (x86)", "32 位软件"),
        (r"C:\XboxGames", "游戏目录"),
        (r"C:\Games", "游戏目录"),
    ] {
        let base = PathBuf::from(base_str);
        if !base.is_dir() || has_reparse_ancestor_or_self(&base) {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&base) else { continue };
        for e in rd.flatten() {
            let ep = e.path();
            if !ep.is_dir() || is_reparse_point(&ep) {
                continue;
            }
            let fname = e.file_name().to_string_lossy().to_string();
            let ep_key = norm_key(&ep);
            let excluded: Vec<String> = claimed_list
                .iter()
                .filter(|ex| path_has_component_prefix(ex, &ep_key) && ex.as_str() != ep_key)
                .cloned()
                .collect();
            add_unique_dir(
                &mut tasks,
                &mut claimed,
                &mut claimed_list,
                ScanTask {
                    group_id: "apps",
                    name: fname,
                    path: ep,
                    tag: tag.into(),
                    note: "软件安装本体目录，请前往左侧「卸载与搬家」卸载不需要的程序或无损迁到其他盘，勿手动直接删文件夹".into(),
                    excluded,
                    per_task_budget_ms: 1600,
                    hardlink_note: false,
                    detail_children: Vec::new(),
                    exclude_from_recent: true,
                },
            );
        }
    }

    tasks
}

fn summarize_detail_children(
    base: &Path,
    specs: &[(&'static str, &'static str)],
    now: u64,
    global_start: Instant,
    global_budget: Duration,
) -> String {
    if specs.is_empty() || global_start.elapsed() > global_budget {
        return String::new();
    }
    let mut parts = Vec::new();
    for (label, rel) in specs {
        let p = base.join(rel);
        if !p.is_dir() || is_reparse_point(&p) {
            continue;
        }
        let st = walk_dir_stats(
            &p,
            &[],
            now,
            global_start,
            global_budget,
            Duration::from_millis(650),
        );
        if st.bytes >= 100 * 1024 * 1024 {
            parts.push(format!("{} {}", label, fmt_size(st.bytes)));
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("明细：{}。", parts.join(" · "))
    }
}

fn pick_best_alt_drive(disks: &[DiskInfo]) -> (String, f64) {
    disks
        .iter()
        .filter(|d| !d.drive.eq_ignore_ascii_case("C:") && d.fs.eq_ignore_ascii_case("NTFS"))
        .max_by(|a, b| a.free_gb.total_cmp(&b.free_gb))
        .filter(|d| d.free_gb >= 15.0)
        .map(|d| (d.drive.clone(), d.free_gb))
        .unwrap_or_default()
}

struct ActionInputs<'a> {
    pagefile_bytes: u64,
    hiberfil_bytes: u64,
    shadow_bytes: Option<u64>,
    win_old_bytes: u64,
    win_update_dl_bytes: u64,
    winsxs_bytes: u64,
    best_alt_drive: &'a str,
    best_alt_free_gb: f64,
    chat_top: Option<&'a DiagnoseEntry>,
    chat_total: u64,
    user_grow_top: &'a [&'a DiagnoseEntry],
    user_total: u64,
    apps_total: u64,
    downloads_entry: Option<&'a DiagnoseEntry>,
}

fn build_actions(inp: &ActionInputs<'_>) -> Vec<DiagnoseAction> {
    let mut actions = Vec::new();
    const GB: u64 = 1024 * 1024 * 1024;

    if inp.pagefile_bytes >= 4 * GB {
        let est = if !inp.best_alt_drive.is_empty() && inp.best_alt_free_gb >= 25.0 {
            inp.pagefile_bytes.saturating_sub(GB)
        } else {
            inp.pagefile_bytes / 2
        };
        let (title, steps) = if !inp.best_alt_drive.is_empty() && inp.best_alt_free_gb >= 25.0 {
            (
                format!("将虚拟内存迁移到 {} 盘", inp.best_alt_drive),
                vec![
                    "点击下方按钮打开「性能选项」，切到「高级」页并点击虚拟内存「更改」".into(),
                    "取消勾选「自动管理所有驱动器的分页文件大小」；选中 C 盘设为「无分页文件」（或自定义 1024 MB 便于故障记录）并点「设置」".into(),
                    format!(
                        "选中 {} 盘（当前剩余 {:.1} GB），设为「系统管理的大小」并点「设置」→ 确定，重启电脑即生效",
                        inp.best_alt_drive, inp.best_alt_free_gb
                    ),
                ],
            )
        } else {
            (
                "检查虚拟内存分页文件占用".into(),
                vec![
                    "点击下方按钮打开「性能选项 → 高级 → 虚拟内存 → 更改」".into(),
                    "虚拟内存会在物理内存吃紧时自动膨胀；若日后加装更大内存或腾出其他分区，可将其改放到非系统盘".into(),
                ],
            )
        };
        actions.push(DiagnoseAction {
            id: "act_pagefile".into(),
            title,
            priority_label: "最划算".into(),
            priority: "high".into(),
            estimate_text: format!("预计可省约 {}", fmt_size(est)),
            estimate_bytes: est,
            why: format!(
                "当前 C:\\pagefile.sys 单独占用了 {}，当你同时开很多网页、软件或大项目时它会自动涨大。",
                fmt_size(inp.pagefile_bytes)
            ),
            steps,
            action_kind: "virtual_memory".into(),
            action_label: "打开虚拟内存设置".into(),
            action_target: "virtual_memory".into(),
            command: String::new(),
            command_hint: String::new(),
        });
    }

    if inp.hiberfil_bytes >= GB {
        actions.push(DiagnoseAction {
            id: "act_hiberfil".into(),
            title: "如平时不用「休眠」，可关闭休眠文件".into(),
            priority_label: "立省空间".into(),
            priority: if inp.hiberfil_bytes >= 6 * GB { "high" } else { "medium" }.into(),
            estimate_text: format!("可立即释放 {}", fmt_size(inp.hiberfil_bytes)),
            estimate_bytes: inp.hiberfil_bytes,
            why: format!(
                "C:\\hiberfil.sys 占用 {}，仅用于「休眠」和快速启动（不影响普通的「睡眠」待机）。",
                fmt_size(inp.hiberfil_bytes)
            ),
            steps: vec![
                "台式机或习惯直接关机/睡眠的电脑可放心关闭；笔记本经常合盖长时间离电请保留".into(),
                "右键开始菜单打开「终端（管理员）」，粘贴下方命令回车即可生效".into(),
            ],
            action_kind: "none".into(),
            action_label: String::new(),
            action_target: String::new(),
            command: "powercfg /h off".into(),
            command_hint: "如需随时恢复，执行 powercfg /h on 即可".into(),
        });
    }

    let upgrade_bytes = inp.win_old_bytes.saturating_add(inp.win_update_dl_bytes);
    if upgrade_bytes >= 500 * 1024 * 1024 || inp.winsxs_bytes >= 8 * GB {
        let est = if upgrade_bytes >= 500 * 1024 * 1024 {
            upgrade_bytes
        } else {
            2 * GB
        };
        let why = if inp.win_old_bytes >= 500 * 1024 * 1024 {
            format!(
                "检测到旧版 Windows 备份 / 更新缓存共约 {}，确认当前系统正常后可用系统自带工具安全移除。",
                fmt_size(upgrade_bytes)
            )
        } else {
            "Windows 长期累积的系统更新旧副本与历史驱动包不会随普通缓存清理消失，建议定期用官方工具回收。".into()
        };
        actions.push(DiagnoseAction {
            id: "act_win_update".into(),
            title: "用系统自带工具清理旧更新与旧驱动".into(),
            priority_label: if upgrade_bytes >= 3 * GB { "最划算" } else { "推荐" }.into(),
            priority: if upgrade_bytes >= 3 * GB { "high" } else { "medium" }.into(),
            estimate_text: if upgrade_bytes >= 500 * 1024 * 1024 {
                format!("预计可省 {}", fmt_size(upgrade_bytes))
            } else {
                "通常可省 1～5 GB".into()
            },
            estimate_bytes: est,
            why,
            steps: vec![
                "点击下方按钮启动 Windows 磁盘清理，点击弹窗左下角「清理系统文件」".into(),
                "勾选「以前的 Windows 安装」「Windows 更新清理」「设备驱动程序包」后确定".into(),
            ],
            action_kind: "cleanmgr".into(),
            action_label: "打开系统磁盘清理".into(),
            action_target: "cleanmgr".into(),
            command: if inp.winsxs_bytes >= 8 * GB {
                "Dism /Online /Cleanup-Image /StartComponentCleanup".into()
            } else {
                String::new()
            },
            command_hint: if inp.winsxs_bytes >= 8 * GB {
                "进阶可选：在「终端（管理员）」执行该官方命令回收旧补丁副本（约需几分钟）".into()
            } else {
                String::new()
            },
        });
    }

    if let Some(sb) = inp.shadow_bytes {
        if sb >= 4 * GB {
            let est = sb.saturating_sub(2 * GB);
            actions.push(DiagnoseAction {
                id: "act_shadow".into(),
                title: "收紧系统还原点占用上限".into(),
                priority_label: "推荐".into(),
                priority: "medium".into(),
                estimate_text: format!("预计可省约 {}", fmt_size(est)),
                estimate_bytes: est,
                why: format!(
                    "系统还原点与卷影副本已占 {}，每次装驱动或系统更新都会自动追加。",
                    fmt_size(sb)
                ),
                steps: vec![
                    "点击下方按钮打开「系统保护」，选中 C 盘后点击「配置」".into(),
                    "将「最大使用量」调至 2%～3%（约 5～8 GB），或点「删除」清掉较早的历史还原点".into(),
                ],
                action_kind: "system_protection".into(),
                action_label: "打开系统保护设置".into(),
                action_target: "system_protection".into(),
                command: String::new(),
                command_hint: String::new(),
            });
        }
    }

    if let Some(top_chat) = inp.chat_top {
        if inp.chat_total >= 3 * GB {
            let target_hint = if !inp.best_alt_drive.is_empty() {
                format!("改到 {} 盘", inp.best_alt_drive)
            } else {
                "定期清理过期缓存".into()
            };
            actions.push(DiagnoseAction {
                id: "act_chat_browser".into(),
                title: format!("瘦身聊天软件与浏览器离线数据（首推「{}」）", top_chat.name),
                priority_label: "防继续变满".into(),
                priority: "medium".into(),
                estimate_text: format!("该类共占 {}", fmt_size(inp.chat_total)),
                estimate_bytes: inp.chat_total / 3,
                why: format!(
                    "其中「{}」已占 {}。常规清理为了保护你的聊天记录和登录状态，不会贸然删除这些离线文件。",
                    top_chat.name, top_chat.size_text
                ),
                steps: vec![
                    format!("微信 / QQ / 剪映等请在软件自身「设置」中把文件与缓存目录{}", target_hint),
                    "浏览器常规缓存与微信更新包可直接用左侧「一键清理」安全删掉".into(),
                ],
                action_kind: "open_path".into(),
                action_label: "打开最大目录".into(),
                action_target: top_chat.path.clone(),
                command: String::new(),
                command_hint: String::new(),
            });
        }
    }

    if inp.user_total >= 3 * GB && !inp.user_grow_top.is_empty() {
        let names: Vec<String> = inp
            .user_grow_top
            .iter()
            .take(3)
            .map(|e| format!("{}（{}）", e.name, e.size_text))
            .collect();
        let paths: Vec<String> = inp
            .user_grow_top
            .iter()
            .take(4)
            .map(|e| format!("{} [{}]", e.path, e.size_text))
            .collect();
        actions.push(DiagnoseAction {
            id: "act_user_hidden".into(),
            title: "排查持续涨大的应用与隐藏数据目录".into(),
            priority_label: "慢涨元凶".into(),
            priority: "medium".into(),
            estimate_text: format!("该类共占 {}", fmt_size(inp.user_total)),
            estimate_bytes: inp.user_total / 4,
            why: format!(
                "占比靠前：{}。这类目录会随日常使用不断沉淀旧日志、离线缓存和历史版本，是 C 盘越用越小的常见原因。",
                names.join("、")
            ),
            steps: vec![
                "切到「谁在悄悄涨」或「空间去哪了 → 隐藏目录与应用数据」查看具体目录".into(),
                "点下方按钮让右侧只读 AI 逐层查看子目录，再把确认安全的缓存加入左侧「AI 推荐」".into(),
            ],
            action_kind: "ask_ai".into(),
            action_label: "让 AI 深度排查".into(),
            action_target: format!(
                "请帮我逐个检查这几个 C 盘占比较大的应用或隐藏目录里，哪些子目录属于可安全删除的缓存、旧日志或临时版本（绝不要碰个人重要数据），核实后把可删项整理出来：{}",
                paths.join("；")
            ),
            command: String::new(),
            command_hint: String::new(),
        });
    }

    if inp.apps_total >= 8 * GB && !inp.best_alt_drive.is_empty() {
        actions.push(DiagnoseAction {
            id: "act_move_apps".into(),
            title: format!("卸载不用软件或无损搬家到 {} 盘", inp.best_alt_drive),
            priority_label: "按需".into(),
            priority: "low".into(),
            estimate_text: format!("软件目录共 {}", fmt_size(inp.apps_total)),
            estimate_bytes: inp.apps_total / 5,
            why: "大型软件与游戏留在 C 盘会长期挤压剩余空间；支持无损搬家的程序迁走后桌面快捷方式仍照常使用。".into(),
            steps: vec![
                "前往左侧「卸载与搬家」，直接卸载不再使用的软件".into(),
                format!("把体积较大的独立软件或游戏一键搬到 {} 盘", inp.best_alt_drive),
            ],
            action_kind: "nav".into(),
            action_label: "去卸载与搬家".into(),
            action_target: "move".into(),
            command: String::new(),
            command_hint: String::new(),
        });
    }

    if let Some(dl) = inp.downloads_entry {
        if dl.bytes >= 1500 * 1024 * 1024 {
            actions.push(DiagnoseAction {
                id: "act_downloads".into(),
                title: "清理「下载」目录里堆积的大文件".into(),
                priority_label: "按需".into(),
                priority: "low".into(),
                estimate_text: format!("当前占 {}", dl.size_text),
                estimate_bytes: dl.bytes / 2,
                why: "装完软件留下的安装包、压缩包与视频常年躺在下载文件夹，通常可以直接删掉或归档到其他盘。".into(),
                steps: vec![
                    "打开「下载」文件夹按大小排序，删掉已用完的安装包与重复压缩包".into(),
                ],
                action_kind: "open_path".into(),
                action_label: "打开下载文件夹".into(),
                action_target: dl.path.clone(),
                command: String::new(),
                command_hint: String::new(),
            });
        }
    }

    // 兜底：始终附带一条「开启一键清理 / 存储感知」预防建议
    actions.push(DiagnoseAction {
        id: "act_quick_clean".into(),
        title: "先跑一次「一键清理」并按需开启存储感知".into(),
        priority_label: "日常维护".into(),
        priority: "low".into(),
        estimate_text: "清临时缓存".into(),
        estimate_bytes: 0,
        why: "常规临时文件、浏览器缓存、微信更新包和显卡着色器缓存都可以放心一键清除，保持每周清一次能明显减缓 C 盘变满。".into(),
        steps: vec![
            "点击「去一键清理」执行常规扫描与安全清理".into(),
        ],
        action_kind: "nav".into(),
        action_label: "去一键清理".into(),
        action_target: "sys".into(),
        command: String::new(),
        command_hint: String::new(),
    });

    actions
}

pub fn run_c_diagnose(emit: &(dyn Fn(ScanProgress) + Sync)) -> Result<DiskDiagnoseResult, String> {
    let t0 = Instant::now();
    let now = now_secs();
    let elevated = win::is_elevated();
    let (_, total_bytes, free_bytes) =
        win::disk_space_bytes("C").ok_or_else(|| "无法读取 C 盘容量信息".to_string())?;
    let used_bytes = total_bytes.saturating_sub(free_bytes);
    let disks = win::disks();
    let (best_alt_drive, best_alt_free_gb) = pick_best_alt_drive(&disks);

    emit(ScanProgress {
        done: 0,
        total: 100,
        name: "正在读取系统保留文件与目录列表…".into(),
    });

    let root_special = read_root_special_files(Path::new(r"C:\"));
    let pagefile_bytes = root_special.get("pagefile.sys").copied().unwrap_or(0);
    let hiberfil_bytes = root_special.get("hiberfil.sys").copied().unwrap_or(0);
    let swapfile_bytes = root_special.get("swapfile.sys").copied().unwrap_or(0);

    let shadow_bytes = query_shadow_storage_c();
    let shadow_readable = shadow_bytes.is_some();

    let tasks = build_scan_tasks();
    let total_tasks = tasks.len().max(1);
    let cursor = AtomicUsize::new(0);
    let finished = AtomicUsize::new(0);
    let any_truncated = AtomicBool::new(false);
    let outcomes: Mutex<Vec<TaskOutcome>> = Mutex::new(Vec::with_capacity(tasks.len()));
    let global_budget = Duration::from_secs(14);

    let workers = WORKER_THREADS.min(total_tasks);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let idx = cursor.fetch_add(1, Ordering::Relaxed);
                if idx >= tasks.len() {
                    break;
                }
                let task = &tasks[idx];
                let st = walk_dir_stats(
                    &task.path,
                    &task.excluded,
                    now,
                    t0,
                    global_budget,
                    Duration::from_millis(task.per_task_budget_ms),
                );
                if st.truncated {
                    any_truncated.store(true, Ordering::Relaxed);
                }
                let extra = if st.bytes >= 300 * 1024 * 1024 && !task.detail_children.is_empty() {
                    summarize_detail_children(&task.path, &task.detail_children, now, t0, global_budget)
                } else {
                    String::new()
                };
                let note = if extra.is_empty() {
                    task.note.clone()
                } else {
                    format!("{}{}", extra, task.note)
                };
                if st.bytes > 0 {
                    outcomes.lock().unwrap_or_else(|e| e.into_inner()).push(TaskOutcome {
                        entry: DiagnoseEntry {
                            name: task.name.clone(),
                            path: task.path.to_string_lossy().to_string(),
                            bytes: st.bytes,
                            size_text: fmt_size(st.bytes),
                            recent_7d_bytes: st.recent_7d,
                            recent_30d_bytes: st.recent_30d,
                            delta_bytes: None,
                            tag: task.tag.clone(),
                            note,
                            can_open: true,
                            locked: false,
                            hardlink_note: task.hardlink_note,
                            group_id: task.group_id.into(),
                        },
                        exclude_from_recent: task.exclude_from_recent,
                        counts_toward_bar: !task.hardlink_note,
                        truncated: st.truncated,
                    });
                }
                let done_n = finished.fetch_add(1, Ordering::Relaxed) + 1;
                if done_n == tasks.len() || done_n % 4 == 0 {
                    emit(ScanProgress {
                        done: done_n,
                        total: total_tasks,
                        name: task.name.clone(),
                    });
                }
            });
        }
    });

    let mut all_outcomes = outcomes.into_inner().unwrap_or_else(|e| e.into_inner());

    // 追加虚拟内存 / 休眠文件（根目录被内核占用，由枚举缓存精确读出）
    for (fname, label, bytes, note) in [
        (
            "pagefile.sys",
            "虚拟内存文件（pagefile.sys）",
            pagefile_bytes,
            "物理内存不足时 Windows 会把暂存数据写入这里，随负载自动膨胀，重启或迁移到其他盘后即可回收",
        ),
        (
            "hiberfil.sys",
            "休眠与快速启动文件（hiberfil.sys）",
            hiberfil_bytes,
            "用于保存内存快照以支持「休眠」与快速启动；平时不用休眠时可通过官方 powercfg 命令关闭",
        ),
        (
            "swapfile.sys",
            "现代应用交换文件（swapfile.sys）",
            swapfile_bytes,
            "系统管理的小体积内存交换文件，通常只有几百 MB，随虚拟内存设置调整",
        ),
    ] {
        if bytes > 0 {
            all_outcomes.push(TaskOutcome {
                entry: DiagnoseEntry {
                    name: label.into(),
                    path: format!(r"C:\{}", fname),
                    bytes,
                    size_text: fmt_size(bytes),
                    recent_7d_bytes: 0,
                    recent_30d_bytes: 0,
                    delta_bytes: None,
                    tag: "动态伸缩".into(),
                    note: note.into(),
                    can_open: false,
                    locked: true,
                    hardlink_note: false,
                    group_id: "mem".into(),
                },
                exclude_from_recent: true,
                counts_toward_bar: true,
                truncated: false,
            });
        }
    }

    // 追加系统还原点 / 卷影副本
    if let Some(sb) = shadow_bytes {
        if sb > 0 {
            all_outcomes.push(TaskOutcome {
                entry: DiagnoseEntry {
                    name: "系统还原点与卷影副本".into(),
                    path: r"C:\System Volume Information".into(),
                    bytes: sb,
                    size_text: fmt_size(sb),
                    recent_7d_bytes: 0,
                    recent_30d_bytes: 0,
                    delta_bytes: None,
                    tag: "系统保护".into(),
                    note: "装驱动或系统更新前自动创建的还原快照，请在 Windows「系统保护」里调整上限或清理".into(),
                    can_open: false,
                    locked: true,
                    hardlink_note: false,
                    group_id: "sys_grow".into(),
                },
                exclude_from_recent: true,
                counts_toward_bar: true,
                truncated: false,
            });
        }
    } else {
        all_outcomes.push(TaskOutcome {
            entry: DiagnoseEntry {
                name: "系统还原点与卷影副本".into(),
                path: r"C:\System Volume Information".into(),
                bytes: 0,
                size_text: "需管理员查看".into(),
                recent_7d_bytes: 0,
                recent_30d_bytes: 0,
                delta_bytes: None,
                tag: "受权限保护".into(),
                note: if elevated {
                    "当前未能读取该卷的卷影存储统计，你仍可点击「系统保护」设置查看还原点占用"
                } else {
                    "以管理员身份运行 Cleaner 后可自动读取还原点真实占用"
                }
                .into(),
                can_open: false,
                locked: true,
                hardlink_note: false,
                group_id: "sys_grow".into(),
            },
            exclude_from_recent: true,
            counts_toward_bar: false,
            truncated: false,
        });
    }

    let group_defs: &[(&str, &str, &str)] = &[
        ("mem", "虚拟内存与休眠", "系统按内存需求动态预留的大文件，迁移或关闭休眠通常立省最多空间"),
        ("chat_browser", "社交软件与浏览器", "微信、QQ、剪映及浏览器的离线缓存与媒体文件，默认不随垃圾清理误删"),
        ("user_app", "隐藏目录与应用数据", "用户根目录隐藏文件夹与各类软件沉淀的缓存、历史记录，最容易越用越大"),
        ("sys_grow", "系统更新、驱动与还原点", "Windows 历史更新、驱动备份与系统保护快照，请通过系统自带工具安全瘦身"),
        ("apps", "已安装软件目录", "Program Files 等目录中的软件本体，建议前往「卸载与搬家」统一处理"),
        ("personal", "个人文件库", "下载、桌面、文档、视频与图片（已剔除上方单独列出的聊天目录）"),
    ];

    let mut group_totals: HashMap<String, u64> = HashMap::new();
    let mut group_recent_30d: HashMap<String, u64> = HashMap::new();
    let mut group_items: HashMap<String, Vec<DiagnoseEntry>> = HashMap::new();
    let mut all_entries_for_snap: Vec<DiagnoseEntry> = Vec::new();
    let mut recent_growers: Vec<DiagnoseEntry> = Vec::new();

    let mut win_old_bytes = 0u64;
    let mut win_update_dl_bytes = 0u64;
    let mut winsxs_bytes = 0u64;
    let mut downloads_entry: Option<DiagnoseEntry> = None;

    for o in all_outcomes {
        let low_p = o.entry.path.to_ascii_lowercase();
        if low_p == r"c:\windows.old" || low_p == r"c:\$windows.~bt" || low_p == r"c:\$windows.~ws" {
            win_old_bytes = win_old_bytes.saturating_add(o.entry.bytes);
        } else if low_p.ends_with(r"\softwaredistribution\download") {
            win_update_dl_bytes = win_update_dl_bytes.saturating_add(o.entry.bytes);
        } else if low_p.ends_with(r"\windows\winsxs") {
            winsxs_bytes = o.entry.bytes;
        }
        if o.entry.name.starts_with("下载（") {
            downloads_entry = Some(o.entry.clone());
        }

        if o.counts_toward_bar {
            *group_totals.entry(o.entry.group_id.clone()).or_insert(0) += o.entry.bytes;
        }
        if !o.exclude_from_recent {
            *group_recent_30d.entry(o.entry.group_id.clone()).or_insert(0) += o.entry.recent_30d_bytes;
            if o.entry.recent_30d_bytes >= MIN_RECENT_GROWER_BYTES {
                recent_growers.push(o.entry.clone());
            }
        }
        if !o.truncated && !o.entry.hardlink_note && !o.entry.locked && o.entry.bytes >= MIN_ENTRY_BYTES {
            all_entries_for_snap.push(o.entry.clone());
        }
        if o.entry.bytes >= MIN_ENTRY_BYTES || o.entry.locked {
            group_items.entry(o.entry.group_id.clone()).or_default().push(o.entry);
        }
        if o.truncated {
            any_truncated.store(true, Ordering::Relaxed);
        }
    }

    // 写入并读取历史轻量快照，计算与上次 / 最早的真实净变化
    all_entries_for_snap.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    let snap_dirs: Vec<SnapshotDirRecord> = all_entries_for_snap
        .iter()
        .take(400)
        .map(|e| SnapshotDirRecord {
            path: e.path.clone(),
            name: e.name.clone(),
            group_id: e.group_id.clone(),
            bytes: e.bytes,
        })
        .collect();
    let cur_snap = DiskSnapshot {
        scanned_at: now,
        used_bytes,
        free_bytes,
        groups: group_totals.clone(),
        dirs: snap_dirs,
    };
    let (prior_snaps, snapshot_count) = record_snapshot(&snapshots_path(), cur_snap);

    let prev_snap = prior_snaps
        .iter()
        .rev()
        .find(|s| {
            now.saturating_sub(s.scanned_at) >= DEDUP_WINDOW_SECS
                || used_bytes.abs_diff(s.used_bytes) >= DEDUP_DELTA_BYTES
        })
        .or_else(|| prior_snaps.last());
    let first_snap = prior_snaps.first().filter(|f| {
        prev_snap
            .map(|p| p.scanned_at != f.scanned_at)
            .unwrap_or(false)
    });

    let vs_prev = prev_snap.map(|b| build_diff_summary(b, now, used_bytes, &all_entries_for_snap));
    let vs_first = first_snap.map(|b| build_diff_summary(b, now, used_bytes, &all_entries_for_snap));
    let prev_dir_map: HashMap<String, u64> = prev_snap
        .map(|s| {
            s.dirs
                .iter()
                .map(|d| (d.path.to_ascii_lowercase(), d.bytes))
                .collect()
        })
        .unwrap_or_default();

    let mut groups: Vec<DiagnoseGroup> = Vec::new();
    let mut accounted_bytes = 0u64;
    for (id, name, summary) in group_defs {
        let bytes = group_totals.get(*id).copied().unwrap_or(0);
        let mut items = group_items.remove(*id).unwrap_or_default();
        if prev_snap.is_some() {
            for it in &mut items {
                if !it.hardlink_note && !it.locked {
                    if let Some(&old_b) = prev_dir_map.get(&it.path.to_ascii_lowercase()) {
                        let d = it.bytes as i128 - old_b as i128;
                        if d.abs() >= 10 * 1024 * 1024 {
                            it.delta_bytes = Some(d.clamp(i64::MIN as i128, i64::MAX as i128) as i64);
                        }
                    }
                }
            }
        }
        items.sort_by(|a, b| b.bytes.cmp(&a.bytes));
        items.truncate(18);
        if bytes == 0 && items.is_empty() {
            continue;
        }
        accounted_bytes = accounted_bytes.saturating_add(bytes);
        let g_delta = prev_snap.and_then(|ps| {
            let old_b = ps.groups.get(*id).copied()?;
            let d = bytes as i128 - old_b as i128;
            if d.abs() >= 10 * 1024 * 1024 {
                Some(d.clamp(i64::MIN as i128, i64::MAX as i128) as i64)
            } else {
                None
            }
        });
        groups.push(DiagnoseGroup {
            id: (*id).into(),
            name: (*name).into(),
            summary: (*summary).into(),
            bytes,
            size_text: fmt_size(bytes),
            share: if total_bytes > 0 {
                bytes as f64 / total_bytes as f64
            } else {
                0.0
            },
            recent_30d_bytes: group_recent_30d.get(*id).copied().unwrap_or(0),
            delta_bytes: g_delta,
            items,
        });
    }
    groups.sort_by(|a, b| b.bytes.cmp(&a.bytes));

    recent_growers.sort_by(|a, b| b.recent_30d_bytes.cmp(&a.recent_30d_bytes));
    recent_growers.truncate(12);

    let other_bytes = used_bytes.saturating_sub(accounted_bytes);
    let truncated = any_truncated.load(Ordering::Relaxed);

    let mut caveats = Vec::new();
    if winsxs_bytes > 0 {
        caveats.push(format!(
            "Windows 组件库（WinSxS，表观约 {}）含大量系统硬链接共享文件，为避免重复夸大，未直接叠加进顶部占比条。",
            fmt_size(winsxs_bytes)
        ));
    }
    if !shadow_readable {
        caveats.push(
            if elevated {
                "未能读取卷影存储数据，系统还原点占用已归入「其他系统文件」。"
            } else {
                "当前为普通权限，系统还原点等受保护目录未计入明细，已包含在「其他系统文件」中。"
            }
            .into(),
        );
    }
    if truncated {
        caveats.push("为保证扫描迅速，极少数文件数特别庞大的目录已快速抽样截止；其余部分已归入「其他系统文件」。".into());
    }
    caveats.push("OneDrive 等仅在云端的占位文件与已无损搬家的目录已自动排除，不虚增 C 盘占用。".into());

    let chat_group = groups.iter().find(|g| g.id == "chat_browser");
    let user_group = groups.iter().find(|g| g.id == "user_app");
    let apps_group = groups.iter().find(|g| g.id == "apps");
    let user_grow_top: Vec<&DiagnoseEntry> = user_group
        .map(|g| g.items.iter().take(4).collect())
        .unwrap_or_default();

    let actions = build_actions(&ActionInputs {
        pagefile_bytes,
        hiberfil_bytes,
        shadow_bytes,
        win_old_bytes,
        win_update_dl_bytes,
        winsxs_bytes,
        best_alt_drive: &best_alt_drive,
        best_alt_free_gb,
        chat_top: chat_group.and_then(|g| g.items.first()),
        chat_total: chat_group.map(|g| g.bytes).unwrap_or(0),
        user_grow_top: &user_grow_top,
        user_total: user_group.map(|g| g.bytes).unwrap_or(0),
        apps_total: apps_group.map(|g| g.bytes).unwrap_or(0),
        downloads_entry: downloads_entry.as_ref(),
    });

    Ok(DiskDiagnoseResult {
        drive: "C:".into(),
        scanned_at: now,
        elapsed_ms: t0.elapsed().as_millis(),
        elevated,
        truncated,
        total_bytes,
        used_bytes,
        free_bytes,
        accounted_bytes,
        other_bytes,
        pagefile_bytes,
        hiberfil_bytes,
        best_alt_drive,
        best_alt_free_gb,
        snapshot_count,
        shadow_readable,
        caveats,
        groups,
        recent_growers,
        vs_prev,
        vs_first,
        actions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vssadmin_parser_reads_english_and_chinese_units() {
        let en = "\
Shadow Copy Storage association
   For volume: (C:)\\\\?\\Volume{abc}\\
   Used Shadow Copy Storage space: 4.50 GB (1%)
   Allocated Shadow Copy Storage space: 5.00 GB (2%)
";
        assert_eq!(parse_vss_used_bytes(en), Some(4_831_838_208));

        let zh = "\
卷影复制存储关联
   对于卷: (C:)\\\\?\\Volume{abc}\\
   已用卷影复制存储空间: 512 MB (0%)
";
        assert_eq!(parse_vss_used_bytes(zh), Some(512 * 1024 * 1024));
        assert_eq!(parse_vss_used_bytes("找不到符合查询的项目。"), Some(0));
    }

    #[test]
    fn excluded_prefix_prevents_double_counting() {
        let base = std::env::temp_dir().join(format!("cleaner_diag_test_{}", crate::util::random_token_hex()));
        let kept = base.join("kept");
        let skip = base.join("skip_child");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::create_dir_all(&skip).unwrap();
        std::fs::write(kept.join("a.bin"), vec![1u8; 4096]).unwrap();
        std::fs::write(skip.join("b.bin"), vec![2u8; 8192]).unwrap();

        let excluded = vec![norm_key(&skip)];
        let st = walk_dir_stats(
            &base,
            &excluded,
            now_secs(),
            Instant::now(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        );
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(st.bytes, 4096);
        assert_eq!(st.recent_7d, 4096);
    }

    #[test]
    fn snapshot_diff_merges_recent_duplicate_and_computes_deltas() {
        let base = std::env::temp_dir().join(format!("cleaner_snap_test_{}", crate::util::random_token_hex()));
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("snaps.json");
        let gb = 1024 * 1024 * 1024u64;

        let s1 = DiskSnapshot {
            scanned_at: 1_000,
            used_bytes: 150 * gb,
            free_bytes: 100 * gb,
            groups: HashMap::from([("user_app".into(), 10 * gb)]),
            dirs: vec![SnapshotDirRecord {
                path: r"C:\Users\Demo\.cache".into(),
                name: ".cache".into(),
                group_id: "user_app".into(),
                bytes: 2 * gb,
            }],
        };
        let (prior1, cnt1) = record_snapshot(&file, s1.clone());
        assert!(prior1.is_empty());
        assert_eq!(cnt1, 1);

        // 2 分钟后几乎无变化 → 原位合并，不膨胀历史条数
        let mut s2 = s1.clone();
        s2.scanned_at = 1_120;
        let (_, cnt2) = record_snapshot(&file, s2);
        assert_eq!(cnt2, 1);

        // 2 小时后涨了 3 GB → 追加新快照并算出目录净增
        let cur_entries = vec![DiagnoseEntry {
            name: ".cache".into(),
            path: r"C:\Users\Demo\.cache".into(),
            bytes: 5 * gb,
            size_text: "5.00 GB".into(),
            recent_7d_bytes: 3 * gb,
            recent_30d_bytes: 3 * gb,
            delta_bytes: None,
            tag: "隐藏工具目录".into(),
            note: String::new(),
            can_open: true,
            locked: false,
            hardlink_note: false,
            group_id: "user_app".into(),
        }];
        let s3 = DiskSnapshot {
            scanned_at: 8_200,
            used_bytes: 153 * gb,
            free_bytes: 97 * gb,
            groups: HashMap::from([("user_app".into(), 13 * gb)]),
            dirs: vec![SnapshotDirRecord {
                path: r"C:\Users\Demo\.cache".into(),
                name: ".cache".into(),
                group_id: "user_app".into(),
                bytes: 5 * gb,
            }],
        };
        let (prior3, cnt3) = record_snapshot(&file, s3);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(cnt3, 2);
        let diff = build_diff_summary(prior3.last().unwrap(), 8_200, 153 * gb, &cur_entries);
        assert_eq!(diff.used_delta_bytes, (3 * gb) as i64);
        assert_eq!(diff.growers.len(), 1);
        assert_eq!(diff.growers[0].delta_bytes, Some((3 * gb) as i64));
    }

    #[test]
    fn recommendations_prioritize_large_pagefile_with_alt_drive() {
        let gb = 1024 * 1024 * 1024u64;
        let acts = build_actions(&ActionInputs {
            pagefile_bytes: 24 * gb,
            hiberfil_bytes: 8 * gb,
            shadow_bytes: Some(6 * gb),
            win_old_bytes: 0,
            win_update_dl_bytes: 0,
            winsxs_bytes: 10 * gb,
            best_alt_drive: "F:",
            best_alt_free_gb: 110.0,
            chat_top: None,
            chat_total: 0,
            user_grow_top: &[],
            user_total: 0,
            apps_total: 20 * gb,
            downloads_entry: None,
        });
        assert_eq!(acts[0].id, "act_pagefile");
        assert!(acts[0].title.contains("F:"));
        assert!(acts.iter().any(|a| a.id == "act_hiberfil" && a.command == "powercfg /h off"));
        assert!(acts.iter().any(|a| a.id == "act_shadow"));
        assert!(acts.iter().any(|a| a.id == "act_win_update"));
    }

    #[test]
    fn comma_decimal_size_token_and_capped_baseline_diff_behave_safely() {
        let b = parse_size_token("4,50 GB").unwrap();
        assert_eq!(b, (4.5 * 1024.0 * 1024.0 * 1024.0) as u64);

        // 构造满 80 条上限的历史快照，第 81 条未变动的 100 MB 目录绝不应被误报暴涨
        let mb = 1024 * 1024u64;
        let base_dirs: Vec<SnapshotDirRecord> = (0..80)
            .map(|i| SnapshotDirRecord {
                path: format!(r"C:\AppData\Dir{}", i),
                name: format!("Dir{}", i),
                group_id: "user_app".into(),
                bytes: (200 + i) * mb,
            })
            .collect();
        let baseline = DiskSnapshot {
            scanned_at: 100,
            used_bytes: 100 * 1024 * mb,
            free_bytes: 100 * 1024 * mb,
            groups: HashMap::new(),
            dirs: base_dirs,
        };
        let cur = vec![DiagnoseEntry {
            name: "Unchanged81".into(),
            path: r"C:\AppData\Dir81".into(),
            bytes: 100 * mb,
            size_text: "100 MB".into(),
            recent_7d_bytes: 0,
            recent_30d_bytes: 0,
            delta_bytes: None,
            tag: String::new(),
            note: String::new(),
            can_open: true,
            locked: false,
            hardlink_note: false,
            group_id: "user_app".into(),
        }];
        let diff = build_diff_summary(&baseline, 5000, 100 * 1024 * mb, &cur);
        assert!(diff.growers.is_empty());
    }
}
