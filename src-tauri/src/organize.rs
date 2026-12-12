//! 智能整理四大模块（保守加固版）：
//! 1. 重复文件检测（实体对象去重 + 跳过 NTFS 硬链接与云端占位 + blake3 读取循环内超时检查，只报告不自动删）
//! 2. 开机启动项管理（严格 MATCH 已枚举条目 + 保留 StartupApproved 二进制尾字节 + 核覆盖 StartupFolder + 内核无覆盖改名）
//! 3. 桌面 / 下载智能归档（后端冻结 planId + FileIdentity 校验 + 部分移动必落盘 + 仅删本次新建空目录 + 保留未恢复项）
//! 4. 磁盘占用可视化树（固定 8 线程工作池，拒绝/跳过重解析点防重复计数）

use crate::exec;
use crate::model::{
    DiskNode, DiskTreeResult, DupFile, DupGroup, DupScanResult, OrganizeBatch,
    OrganizeGroupSummary, OrganizeMove, OrganizePlan, OrganizeProgress, StartupItem, UndoResult,
};
use crate::mover;
use crate::util::{
    atomic_write_bytes, expand_env, fmt_size, has_reparse_ancestor_or_self, is_cloud_attr,
    is_cloud_placeholder, is_in_sync_root, is_reparse_point, is_whitelisted, now_secs,
    object_identity, random_token_hex, rel_time, rename_no_replace, strict_path_string,
    validate_local_abs_path, FileIdentity,
};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};
use walkdir::WalkDir;
use winreg::enums::*;
use winreg::{RegKey, RegValue};

const FILE_ATTR_HIDDEN: u32 = 0x2;
const FILE_ATTR_SYSTEM: u32 = 0x4;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

// ======================= 1. 重复文件检测 =======================

enum FullHashOutcome {
    Hash(String),
    TimedOut,
    Failed,
}

fn hash_head_4k(path: &Path) -> Option<[u8; 32]> {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let mut buf = [0u8; 4096];
    let n = f.read(&mut buf).ok()?;
    Some(*blake3::hash(&buf[..n]).as_bytes())
}

fn hash_full_blake3(path: &Path, deadline: Instant) -> FullHashOutcome {
    let Ok(mut f) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    else {
        return FullHashOutcome::Failed;
    };
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut chunks = 0usize;
    loop {
        if (chunks & 15) == 0 && Instant::now() > deadline {
            return FullHashOutcome::TimedOut;
        }
        chunks += 1;
        let Ok(n) = f.read(&mut buf) else {
            return FullHashOutcome::Failed;
        };
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    FullHashOutcome::Hash(hasher.finalize().to_hex().to_string())
}

pub fn default_dup_roots() -> Vec<String> {
    let mut roots = Vec::new();
    if let Ok(home) = std::env::var("USERPROFILE") {
        let h = PathBuf::from(home);
        for sub in ["Downloads", "Desktop", "Documents", "Pictures", "Videos"] {
            let p = h.join(sub);
            if p.is_dir() && !has_reparse_ancestor_or_self(&p) && !is_in_sync_root(&p) {
                if let Some(s) = strict_path_string(&p) {
                    roots.push(s);
                }
            }
        }
    }
    roots
}

pub fn scan_duplicates(
    roots: Vec<String>,
    min_mb: u64,
    whitelist: &[String],
    emit: &(dyn Fn(OrganizeProgress) + Sync),
) -> DupScanResult {
    let t0 = Instant::now();
    let deadline = t0 + Duration::from_secs(30);
    let actual_roots = if roots.is_empty() {
        default_dup_roots()
    } else {
        roots
    };
    let min_bytes = min_mb.max(1) * 1024 * 1024;
    let mut truncated = false;
    let mut scanned_files = 0u64;
    let mut skipped_hardlinks = 0u64;
    let mut seen_objs: HashSet<(u32, u64)> = HashSet::new();
    let mut by_size: HashMap<u64, Vec<(PathBuf, FileIdentity)>> = HashMap::new();
    let mut last_emit = Instant::now();

    for r in &actual_roots {
        let Ok(clean_r) = validate_local_abs_path(r.trim()) else {
            continue;
        };
        let rp = Path::new(&clean_r);
        if !rp.is_dir() || has_reparse_ancestor_or_self(rp) || is_in_sync_root(rp) {
            continue;
        }
        let walker = WalkDir::new(rp)
            .max_depth(10)
            .follow_links(false)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| !is_reparse_point(e.path()));
        for entry in walker.filter_map(|e| e.ok()) {
            if Instant::now() > deadline {
                truncated = true;
                break;
            }
            if !entry.file_type().is_file() || entry.path_is_symlink() {
                continue;
            }
            let p = entry.path();
            let Some(ps) = strict_path_string(p) else {
                continue;
            };
            if exec::forbidden_reason(&ps).is_some()
                || is_whitelisted(p, whitelist)
                || is_in_sync_root(p)
                || is_cloud_placeholder(p)
            {
                continue;
            }
            let Ok(md) = std::fs::symlink_metadata(p) else {
                continue;
            };
            if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
                || is_cloud_attr(md.file_attributes())
            {
                continue;
            }
            scanned_files += 1;
            if md.len() >= min_bytes {
                let Some(id) = object_identity(p) else {
                    continue;
                };
                if !seen_objs.insert((id.volume_serial, id.file_index)) {
                    // 重叠目录或不同别名指向同一物理文件，绝不当作重复副本
                    continue;
                }
                if id.n_links > 1 {
                    skipped_hardlinks += 1;
                    continue;
                }
                by_size.entry(id.size).or_default().push((p.to_path_buf(), id));
            }
            if last_emit.elapsed().as_millis() >= 120 {
                last_emit = Instant::now();
                emit(OrganizeProgress {
                    kind: "dup".into(),
                    phase: "正在按大小分组…".into(),
                    done: scanned_files,
                    total: 0,
                    detail: ps.chars().take(64).collect(),
                });
            }
        }
        if truncated {
            break;
        }
    }

    let size_candidates: Vec<(u64, Vec<(PathBuf, FileIdentity)>)> =
        by_size.into_iter().filter(|(_, v)| v.len() >= 2).collect();
    let total_cand: u64 = size_candidates.iter().map(|(_, v)| v.len() as u64).sum();
    let mut checked_head = 0u64;
    let mut by_head: HashMap<(u64, [u8; 32]), Vec<(PathBuf, FileIdentity)>> = HashMap::new();

    for (sz, files) in size_candidates {
        if Instant::now() > deadline {
            truncated = true;
            break;
        }
        for (p, id) in files {
            if Instant::now() > deadline {
                truncated = true;
                break;
            }
            checked_head += 1;
            if let Some(h) = hash_head_4k(&p) {
                if object_identity(&p) == Some(id) {
                    by_head.entry((sz, h)).or_default().push((p, id));
                }
            }
            if last_emit.elapsed().as_millis() >= 120 {
                last_emit = Instant::now();
                emit(OrganizeProgress {
                    kind: "dup".into(),
                    phase: "正在比对文件头 4KB 指纹…".into(),
                    done: checked_head,
                    total: total_cand,
                    detail: String::new(),
                });
            }
        }
    }

    let head_candidates: Vec<(u64, Vec<(PathBuf, FileIdentity)>)> = by_head
        .into_iter()
        .filter(|(_, v)| v.len() >= 2)
        .map(|((sz, _), v)| (sz, v))
        .collect();
    let total_full: u64 = head_candidates.iter().map(|(_, v)| v.len() as u64).sum();
    let mut checked_full = 0u64;
    let mut by_full: HashMap<(u64, String), Vec<(PathBuf, FileIdentity)>> = HashMap::new();

    for (sz, files) in head_candidates {
        if Instant::now() > deadline {
            truncated = true;
            break;
        }
        for (p, id) in files {
            if Instant::now() > deadline {
                truncated = true;
                break;
            }
            checked_full += 1;
            let fname_detail = p
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            match hash_full_blake3(&p, deadline) {
                FullHashOutcome::Hash(h) => {
                    // 哈希完成后复核文件身份，排除读取中途被修改的文件
                    if object_identity(&p) == Some(id) {
                        by_full.entry((sz, h)).or_default().push((p, id));
                    }
                }
                FullHashOutcome::TimedOut => {
                    truncated = true;
                    break;
                }
                FullHashOutcome::Failed => {}
            }
            if last_emit.elapsed().as_millis() >= 120 {
                last_emit = Instant::now();
                emit(OrganizeProgress {
                    kind: "dup".into(),
                    phase: "正在计算完整 blake3 哈希…".into(),
                    done: checked_full,
                    total: total_full,
                    detail: fname_detail,
                });
            }
        }
    }

    let mut groups: Vec<DupGroup> = Vec::new();
    for ((sz, hash), entries) in by_full {
        if entries.len() < 2 {
            continue;
        }
        let mut files: Vec<DupFile> = entries
            .into_iter()
            .filter_map(|(p, id)| {
                let ps = strict_path_string(&p)?;
                let mtime = std::fs::symlink_metadata(&p).and_then(|m| m.modified()).ok();
                let ts = mtime
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(u64::MAX);
                Some(DupFile {
                    name: p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                    dir: p.parent().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                    path: ps,
                    modified: rel_time(mtime),
                    modified_ts: ts,
                    keep_suggested: false,
                    identity: Some(id),
                })
            })
            .collect();
        if files.len() < 2 {
            continue;
        }
        files.sort_by(|a, b| {
            a.modified_ts
                .cmp(&b.modified_ts)
                .then_with(|| a.path.len().cmp(&b.path.len()))
        });
        if let Some(first) = files.first_mut() {
            first.keep_suggested = true;
        }
        let wasted = sz.saturating_mul((files.len() - 1) as u64);
        groups.push(DupGroup {
            hash: hash.chars().take(16).collect(),
            size_bytes: sz,
            size_text: fmt_size(sz),
            wasted_bytes: wasted,
            files,
        });
    }

    groups.sort_by(|a, b| b.wasted_bytes.cmp(&a.wasted_bytes));
    let total_groups = groups.len();
    let duplicate_files: usize = groups.iter().map(|g| g.files.len().saturating_sub(1)).sum();
    let wasted_bytes: u64 = groups.iter().map(|g| g.wasted_bytes).sum();
    groups.truncate(120);

    DupScanResult {
        roots: actual_roots,
        min_mb: min_mb.max(1),
        groups,
        total_groups,
        duplicate_files,
        wasted_bytes,
        scanned_files,
        skipped_hardlinks,
        elapsed_ms: t0.elapsed().as_millis(),
        truncated,
    }
}

// ======================= 2. 启动项管理 =======================

const STARTUP_APPROVED_RUN: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const STARTUP_APPROVED_RUN32: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32";
const STARTUP_APPROVED_FOLDER: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";

fn is_approved_enabled(root: &RegKey, approved_sub: &str, name: &str) -> bool {
    let Ok(k) = root.open_subkey(approved_sub) else {
        return true;
    };
    let Ok(val) = k.get_raw_value(name) else {
        return true;
    };
    if val.vtype != REG_BINARY || val.bytes.len() < 12 {
        return true;
    }
    match val.bytes[0] {
        0x02 | 0x06 => true,
        0x03 | 0x07 => false,
        other => other % 2 == 0,
    }
}

fn write_approved_flag(root: &RegKey, approved_sub: &str, name: &str, enabled: bool) -> Result<(), String> {
    let (key, _) = root
        .create_subkey_with_flags(approved_sub, KEY_SET_VALUE | KEY_QUERY_VALUE)
        .map_err(|e| format!("打开 StartupApproved 失败：{e}"))?;
    let mut bytes: Vec<u8> = match key.get_raw_value(name) {
        Ok(existing) if existing.vtype == REG_BINARY && existing.bytes.len() >= 12 => {
            existing.bytes.into_owned()
        }
        _ => vec![0u8; 12],
    };
    bytes[0] = if enabled { 0x02 } else { 0x03 };
    let val = RegValue {
        bytes: bytes.into(),
        vtype: REG_BINARY,
    };
    key.set_raw_value(name, &val)
        .map_err(|e| format!("写入启动项状态失败：{e}"))
}

fn command_target_exists(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return false;
    }
    let exe = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        trimmed.split_whitespace().next().unwrap_or("")
    };
    let exp = expand_env(exe);
    if exp.contains('\\') || exp.contains(':') {
        Path::new(&exp).exists()
    } else {
        true
    }
}

pub fn list_startup_items() -> Vec<StartupItem> {
    let mut out = Vec::new();
    let reg_specs = [
        ("hkcu", HKEY_CURRENT_USER, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run", STARTUP_APPROVED_RUN, "HKCU\\...\\Run", "user", false),
        ("hklm", HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run", STARTUP_APPROVED_RUN, "HKLM\\...\\Run", "machine", true),
        ("hklm32", HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run", STARTUP_APPROVED_RUN32, "HKLM\\WOW6432\\Run", "machine", true),
    ];

    for (tag, hive, run_sub, app_sub, loc, scope, needs_admin) in reg_specs {
        let root = RegKey::predef(hive);
        let Ok(key) = root.open_subkey(run_sub) else {
            continue;
        };
        for (name, val) in key.enum_values().flatten() {
            let cmd = match val.vtype {
                REG_SZ | REG_EXPAND_SZ => key.get_value::<String, _>(&name).unwrap_or_default(),
                _ => continue,
            };
            let enabled = is_approved_enabled(&root, app_sub, &name);
            out.push(StartupItem {
                id: format!("reg:{}:{}", tag, name),
                name,
                target_exists: command_target_exists(&cmd),
                command: cmd,
                location: loc.into(),
                scope: scope.into(),
                kind: "registry".into(),
                enabled,
                needs_admin: needs_admin && !crate::win::is_elevated(),
            });
        }
    }

    let mut folder_specs: Vec<(&str, winreg::HKEY, PathBuf, &str, &str, bool)> = Vec::new();
    if let Ok(ad) = std::env::var("APPDATA") {
        folder_specs.push((
            "user",
            HKEY_CURRENT_USER,
            PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs\Startup"),
            "当前用户启动文件夹",
            "user",
            false,
        ));
    }
    folder_specs.push((
        "common",
        HKEY_LOCAL_MACHINE,
        PathBuf::from(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Startup"),
        "所有用户启动文件夹",
        "machine",
        true,
    ));

    for (tag, hive, dir, loc, scope, needs_admin) in folder_specs {
        if has_reparse_ancestor_or_self(&dir) {
            continue;
        }
        let root = RegKey::predef(hive);
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if is_reparse_point(&p) {
                continue;
            }
            let Ok(md) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if !md.file_type().is_file() {
                continue;
            }
            let Some(fname) = entry.file_name().to_str().map(|s| s.to_string()) else {
                continue;
            };
            if fname.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let (display, ext_enabled) = if let Some(base) = fname.strip_suffix(".disabled") {
                (base.to_string(), false)
            } else {
                (fname.clone(), true)
            };
            let approved_on = is_approved_enabled(&root, STARTUP_APPROVED_FOLDER, &display);
            out.push(StartupItem {
                // 使用包含 .disabled 后缀的真实文件名作 ID，避免同名启用/禁用文件冲突
                id: format!("dir:{}:{}", tag, fname),
                name: display.trim_end_matches(".lnk").to_string(),
                command: p.to_string_lossy().to_string(),
                location: loc.into(),
                scope: scope.into(),
                kind: "folder".into(),
                enabled: ext_enabled && approved_on,
                needs_admin: needs_admin && !crate::win::is_elevated(),
                target_exists: true,
            });
        }
    }

    out.sort_by(|a, b| {
        b.enabled
            .cmp(&a.enabled)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

fn is_safe_single_filename(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('\\')
        && !name.contains('/')
        && !name.contains(':')
        && !name.contains('\0')
        && !name.chars().any(|c| c.is_control())
        && !name.ends_with(' ')
        && !name.ends_with('.')
}

/// 系统默认安全/音频/输入法/触控板关键启动项（禁止通过启动项管理误关）
fn protected_startup_reason(name: &str, command: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    let c = command.replace('/', "\\").to_ascii_lowercase();
    const HINTS: &[(&str, &str)] = &[
        ("securityhealth", "Windows 安全中心托盘组件，禁止关闭"),
        ("windows defender", "Windows 安全防护组件，禁止关闭"),
        ("rtkauduservice", "Realtek 声卡音频核心服务，关闭会导致音频异常"),
        ("ravcpl", "Realtek 音频控制组件，关闭可能导致声卡异常"),
        ("realtek", "Realtek 声卡/驱动组件，保守禁止关闭"),
        ("intelaudioservice", "Intel 智音音频服务，关闭会导致无声"),
        ("dtsapo", "DTS 音频驱动组件，保守禁止关闭"),
        ("dolbydax", "Dolby 音频驱动组件，保守禁止关闭"),
        ("wavessvc", "Waves 音频驱动组件，保守禁止关闭"),
        ("nahimic", "Nahimic 音频驱动组件，保守禁止关闭"),
        ("syntpenh", "Synaptics 触控板核心驱动，关闭会导致触控板失效"),
        ("etdctrl", "ELAN 触控板核心驱动，关闭会导致触控板失效"),
        ("ctfmon", "Windows 输入法与文本服务，关闭会导致无法切换输入法"),
        ("hpsystemeventutility", "系统硬件热键与基础事件服务，保守禁止关闭"),
    ];
    for (needle, reason) in HINTS {
        if n.contains(needle) || c.contains(needle) {
            return Some(reason);
        }
    }
    None
}

pub fn set_startup_enabled_local(id: &str, enabled: bool) -> Result<StartupItem, String> {
    // 严格只允许操作当前真实枚举到的启动项，绝不直接拼接用户传入文本到路径
    let matched = list_startup_items()
        .into_iter()
        .find(|x| x.id == id)
        .ok_or_else(|| "找不到对应的开机启动项（可能已被移除）".to_string())?;

    if !enabled {
        if let Some(reason) = protected_startup_reason(&matched.name, &matched.command) {
            return Err(format!("安全保护：{}", reason));
        }
    }

    let parts: Vec<&str> = matched.id.splitn(3, ':').collect();
    if parts.len() != 3 {
        return Err("无效的启动项 ID".into());
    }
    let mut target_id = matched.id.clone();
    match parts[0] {
        "reg" => {
            let (hive, app_sub) = match parts[1] {
                "hkcu" => (HKEY_CURRENT_USER, STARTUP_APPROVED_RUN),
                "hklm" => (HKEY_LOCAL_MACHINE, STARTUP_APPROVED_RUN),
                "hklm32" => (HKEY_LOCAL_MACHINE, STARTUP_APPROVED_RUN32),
                _ => return Err("未知注册表作用域".into()),
            };
            let root = RegKey::predef(hive);
            write_approved_flag(&root, app_sub, &matched.name, enabled)?;
        }
        "dir" => {
            let (hive, dir) = match parts[1] {
                "user" => {
                    let ad = std::env::var("APPDATA").map_err(|_| "无法定位 APPDATA".to_string())?;
                    (
                        HKEY_CURRENT_USER,
                        PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs\Startup"),
                    )
                }
                "common" => (
                    HKEY_LOCAL_MACHINE,
                    PathBuf::from(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Startup"),
                ),
                _ => return Err("未知启动文件夹".into()),
            };
            if has_reparse_ancestor_or_self(&dir) {
                return Err("启动文件夹包含重解析点，已拒绝修改".into());
            }
            let current_path = Path::new(&matched.command);
            let Some(cur_fname) = current_path.file_name().and_then(|s| s.to_str()) else {
                return Err("无法解析启动项文件名".into());
            };
            let base_name = cur_fname.strip_suffix(".disabled").unwrap_or(cur_fname);
            if !is_safe_single_filename(cur_fname) || !is_safe_single_filename(base_name) {
                return Err("启动项文件名不安全，已拒绝".into());
            }
            let active = dir.join(base_name);
            let disabled = dir.join(format!("{}.disabled", base_name));
            if enabled {
                if cur_fname.ends_with(".disabled") {
                    if is_reparse_point(&disabled) {
                        return Err("目标启动项是重解析点，已拒绝".into());
                    }
                    if std::fs::symlink_metadata(&active).is_ok() {
                        return Err(format!("启用失败：同名文件 {} 已存在", base_name));
                    }
                }
                let root = RegKey::predef(hive);
                let flipped_approved = !is_approved_enabled(&root, STARTUP_APPROVED_FOLDER, base_name);
                if flipped_approved {
                    write_approved_flag(&root, STARTUP_APPROVED_FOLDER, base_name, true)?;
                }
                if cur_fname.ends_with(".disabled") {
                    if let Err(e) = rename_no_replace(&disabled, &active) {
                        if flipped_approved {
                            let _ = write_approved_flag(&root, STARTUP_APPROVED_FOLDER, base_name, false);
                        }
                        return Err(e);
                    }
                    target_id = format!("dir:{}:{}", parts[1], base_name);
                }
            } else if !cur_fname.ends_with(".disabled") {
                if is_reparse_point(&active) {
                    return Err("目标启动项是重解析点，已拒绝".into());
                }
                if std::fs::symlink_metadata(&disabled).is_ok() {
                    return Err(format!("禁用失败：备份文件 {}.disabled 已存在", base_name));
                }
                rename_no_replace(&active, &disabled)?;
                target_id = format!("dir:{}:{}.disabled", parts[1], base_name);
            }
        }
        _ => return Err("未知启动项类型".into()),
    }

    list_startup_items()
        .into_iter()
        .find(|x| x.id == target_id)
        .ok_or_else(|| "已更新但未重新读取到该启动项".into())
}

pub fn set_startup_enabled(id: &str, enabled: bool) -> Result<StartupItem, String> {
    let needs_admin =
        (id.starts_with("reg:hklm") || id.starts_with("dir:common:")) && !crate::win::is_elevated();
    if needs_admin {
        match set_startup_enabled_local(id, enabled) {
            Ok(it) => Ok(it),
            Err(_) => mover::run_elevated_startup(id, enabled),
        }
    } else {
        set_startup_enabled_local(id, enabled)
    }
}

// ======================= 3. 桌面 / 下载智能归档 =======================

fn undo_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("cleaner")
        .join("organize_undo.json")
}

fn load_batches_at(path: &Path) -> Result<Vec<OrganizeBatch>, String> {
    if !path.exists() {
        return Ok(vec![]);
    }
    if has_reparse_ancestor_or_self(path) {
        return Err("归档撤销记录路径包含重解析点，已拒绝读写".into());
    }
    let txt = std::fs::read_to_string(path).map_err(|e| format!("读取归档记录失败：{e}"))?;
    if txt.trim().is_empty() {
        return Ok(vec![]);
    }
    serde_json::from_str(&txt).map_err(|e| format!("归档撤销记录 JSON 损坏，已中止避免覆盖：{e}"))
}

fn save_batches_at(path: &Path, list: &[OrganizeBatch]) -> Result<(), String> {
    let txt = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    atomic_write_bytes(path, txt.as_bytes())
}

fn resolve_organize_target(target: &str) -> Result<PathBuf, String> {
    let home = std::env::var("USERPROFILE").map_err(|_| "无法读取 USERPROFILE".to_string())?;
    let raw = match target {
        "desktop" => dirs::desktop_dir()
            .unwrap_or_else(|| PathBuf::from(&home).join("Desktop"))
            .to_string_lossy()
            .to_string(),
        "downloads" => dirs::download_dir()
            .unwrap_or_else(|| PathBuf::from(&home).join("Downloads"))
            .to_string_lossy()
            .to_string(),
        other => other.trim().to_string(),
    };
    let clean = validate_local_abs_path(&raw)?;
    if let Some(reason) = exec::forbidden_reason(&clean) {
        return Err(reason.into());
    }
    let p = PathBuf::from(&clean);
    if has_reparse_ancestor_or_self(&p) || is_reparse_point(&p) {
        return Err("目标目录或其祖先为重解析点，已保守拒绝归档".into());
    }
    let md = std::fs::symlink_metadata(&p).map_err(|_| format!("目标目录不可用：{}", clean))?;
    if !md.file_type().is_dir() {
        return Err(format!("目标路径不是目录：{}", clean));
    }
    Ok(p)
}

fn classify_by_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "heic" | "psd" | "tif" | "tiff" => "图片",
        "mp4" | "mkv" | "mov" | "avi" | "wmv" | "flv" | "webm" | "m4v" => "视频",
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "wma" => "音频",
        "pdf" | "doc" | "docx" | "txt" | "md" | "rtf" | "epub" | "wps" => "文档",
        "xls" | "xlsx" | "csv" | "ppt" | "pptx" | "key" | "numbers" => "表格与演示",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "iso" => "压缩包与镜像",
        "exe" | "msi" | "msix" | "appx" | "bat" | "cmd" | "dmg" | "apk" => "安装包",
        "json" | "yaml" | "yml" | "toml" | "xml" | "sql" | "db" | "sqlite" | "py" | "js" | "ts" | "tsx" | "rs" | "lua" | "html" | "css" | "log" => "代码与数据",
        _ => "其他文件",
    }
}

fn classify_by_month(md: &std::fs::Metadata) -> String {
    let secs = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = ((secs + 8 * 3600) / 86400) as i64 + 719468;
    let era = if days >= 0 { days } else { days - 146096 } / 146097;
    let doe = (days - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}", year, m)
}

fn unique_dest(dir: &Path, file_name: &str, reserved: &mut HashSet<String>) -> PathBuf {
    let base = Path::new(file_name);
    let stem = base
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| file_name.into());
    let ext = base
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let mut cand = dir.join(file_name);
    let mut n = 1usize;
    while std::fs::symlink_metadata(&cand).is_ok()
        || reserved.contains(&cand.to_string_lossy().to_lowercase())
    {
        cand = dir.join(format!("{} ({}){}", stem, n, ext));
        n += 1;
    }
    reserved.insert(cand.to_string_lossy().to_lowercase());
    cand
}

pub fn preview_organize(target: &str, strategy: &str, whitelist: &[String]) -> Result<OrganizePlan, String> {
    let dir = resolve_organize_target(target)?;
    if is_whitelisted(&dir, whitelist) {
        return Err("目标目录命中用户白名单，已拒绝归档".into());
    }
    let dir_str = strict_path_string(&dir).ok_or_else(|| "目标目录包含非法字符".to_string())?;
    let strat = if strategy == "month" { "month" } else { "type" };
    let mut entries = Vec::new();
    let mut skipped_count = 0usize;
    let mut reserved = HashSet::new();
    let mut group_map: HashMap<String, (usize, u64)> = HashMap::new();

    let rd = std::fs::read_dir(&dir).map_err(|e| format!("读取目录失败：{e}"))?;
    for item in rd.flatten() {
        let p = item.path();
        if is_reparse_point(&p) || is_whitelisted(&p, whitelist) {
            continue;
        }
        let Ok(md) = std::fs::symlink_metadata(&p) else {
            skipped_count += 1;
            continue;
        };
        if !md.file_type().is_file() {
            continue;
        }
        let attrs = md.file_attributes();
        if (attrs & (FILE_ATTR_HIDDEN | FILE_ATTR_SYSTEM | FILE_ATTRIBUTE_REPARSE_POINT)) != 0
            || is_cloud_attr(attrs)
        {
            skipped_count += 1;
            continue;
        }
        let Some(fname) = item.file_name().to_str().map(|s| s.to_string()) else {
            skipped_count += 1;
            continue;
        };
        let Some(from_str) = strict_path_string(&p) else {
            skipped_count += 1;
            continue;
        };
        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();
        if matches!(
            ext.as_str(),
            "lnk" | "url" | "ini" | "crdownload" | "part" | "tmp"
        ) {
            skipped_count += 1;
            continue;
        }
        let Some(id) = object_identity(&p) else {
            skipped_count += 1;
            continue;
        };
        let group = if strat == "month" {
            classify_by_month(&md)
        } else {
            classify_by_type(&p).to_string()
        };
        let dest = unique_dest(&dir.join(&group), &fname, &mut reserved);
        let sz = md.len();
        let e = group_map.entry(group.clone()).or_insert((0, 0));
        e.0 += 1;
        e.1 = e.1.saturating_add(sz);
        entries.push(OrganizeMove {
            name: fname,
            from: from_str,
            to: dest.to_string_lossy().to_string(),
            group,
            bytes: sz,
            size_text: fmt_size(sz),
            identity: Some(id),
        });
    }

    entries.sort_by(|a, b| {
        a.group
            .cmp(&b.group)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let mut groups: Vec<OrganizeGroupSummary> = group_map
        .into_iter()
        .map(|(name, (count, bytes))| OrganizeGroupSummary {
            name,
            count,
            bytes,
            size_text: fmt_size(bytes),
        })
        .collect();
    groups.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| b.bytes.cmp(&a.bytes)));
    let total_bytes: u64 = entries.iter().map(|e| e.bytes).sum();

    Ok(OrganizePlan {
        plan_id: format!("op_{}", random_token_hex()),
        target: target.to_string(),
        target_path: dir_str,
        strategy: strat.to_string(),
        total_files: entries.len(),
        total_bytes,
        skipped_count,
        groups,
        entries,
    })
}

fn persist_batch_at(
    store_path: &Path,
    target_path: String,
    strategy: String,
    created_dirs: Vec<String>,
    moved: Vec<OrganizeMove>,
    total_bytes: u64,
) -> Result<OrganizeBatch, String> {
    let batch = OrganizeBatch {
        batch_id: format!("org_{}_{}", now_secs(), &random_token_hex()[..8]),
        time: now_secs(),
        target_path,
        strategy,
        moved_count: moved.len(),
        total_bytes,
        undone: false,
        created_dirs,
        entries: moved,
    };
    let mut list = load_batches_at(store_path)?;
    list.push(batch.clone());
    if list.len() > 20 {
        let drain = list.len() - 20;
        list.drain(..drain);
    }
    save_batches_at(store_path, &list)?;
    Ok(batch)
}

fn apply_frozen_organize_at(
    plan: &OrganizePlan,
    selected_groups: &[String],
    whitelist: &[String],
    store_path: &Path,
) -> Result<OrganizeBatch, String> {
    let selected: HashSet<&str> = selected_groups.iter().map(|s| s.as_str()).collect();
    if selected.is_empty() {
        return Err("请至少选择一个待归档分组".into());
    }
    let root_clean = validate_local_abs_path(&plan.target_path)?;
    if let Some(reason) = exec::forbidden_reason(&root_clean) {
        return Err(reason.into());
    }
    let root = Path::new(&root_clean);
    if is_whitelisted(root, whitelist) {
        return Err("归档根目录命中用户白名单，已中止".into());
    }
    if has_reparse_ancestor_or_self(root) || is_reparse_point(root) {
        return Err("归档根目录包含重解析点，已中止".into());
    }
    let root_id = object_identity(root).ok_or_else(|| "无法读取归档根目录标识".to_string())?;
    // 移动任何文件前先严格校验撤销台账可读且非重解析点，防止文件移完却无法写入撤销记录
    let _ = load_batches_at(store_path)?;

    let mut moved: Vec<OrganizeMove> = Vec::new();
    let mut created_dirs: Vec<String> = Vec::new();
    let mut created_set: HashSet<String> = HashSet::new();
    let mut reserved: HashSet<String> = HashSet::new();
    let mut total_bytes = 0u64;

    for orig in &plan.entries {
        if !selected.contains(orig.group.as_str()) {
            continue;
        }
        if !is_safe_single_filename(&orig.group) || !is_safe_single_filename(&orig.name) {
            continue;
        }
        let Ok(from_clean) = validate_local_abs_path(&orig.from) else {
            continue;
        };
        if exec::forbidden_reason(&from_clean).is_some() {
            continue;
        }
        let from = Path::new(&from_clean);
        if is_whitelisted(from, whitelist) {
            continue;
        }
        let Some(parent_id) = from.parent().and_then(object_identity) else {
            continue;
        };
        if parent_id.volume_serial != root_id.volume_serial
            || parent_id.file_index != root_id.file_index
        {
            continue;
        }
        let Ok(md) = std::fs::symlink_metadata(from) else {
            continue;
        };
        if !md.file_type().is_file()
            || (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
            || is_cloud_attr(md.file_attributes())
        {
            continue;
        }
        if let Some(expected_id) = orig.identity {
            if object_identity(from) != Some(expected_id) {
                // 预览后文件被修改或替换，保守跳过
                continue;
            }
        }

        let group_dir = root.join(&orig.group);
        match std::fs::symlink_metadata(&group_dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Err(ce) = std::fs::create_dir(&group_dir) {
                    if !moved.is_empty() {
                        return match persist_batch_at(
                            store_path,
                            root_clean,
                            plan.strategy.clone(),
                            created_dirs,
                            moved,
                            total_bytes,
                        ) {
                            Ok(_) => Err(format!("创建分类文件夹失败（已移动条目已写入撤销记录）：{ce}")),
                            Err(pe) => Err(format!("创建分类文件夹失败（{ce}），且保存部分撤销记录亦失败（{pe}），请手动检查目标目录")),
                        };
                    }
                    return Err(format!("创建分类文件夹失败：{ce}"));
                }
                let gs = group_dir.to_string_lossy().to_string();
                if created_set.insert(gs.to_lowercase()) {
                    created_dirs.push(gs);
                }
            }
            Ok(gmd) => {
                if !gmd.file_type().is_dir()
                    || (gmd.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
                {
                    continue;
                }
            }
            Err(_) => continue,
        }

        let dest = unique_dest(&group_dir, &orig.name, &mut reserved);
        if rename_no_replace(from, &dest).is_ok() {
            let mut rec_mv = orig.clone();
            rec_mv.from = from_clean;
            rec_mv.to = dest.to_string_lossy().to_string();
            total_bytes = total_bytes.saturating_add(rec_mv.bytes);
            moved.push(rec_mv);
        }
    }

    if moved.is_empty() {
        return Err("没有任何文件移动成功（可能正被占用、已变动或已移动）".into());
    }
    persist_batch_at(
        store_path,
        root_clean,
        plan.strategy.clone(),
        created_dirs,
        moved,
        total_bytes,
    )
}

pub fn apply_frozen_organize(
    plan: &OrganizePlan,
    selected_groups: &[String],
    whitelist: &[String],
) -> Result<OrganizeBatch, String> {
    apply_frozen_organize_at(plan, selected_groups, whitelist, &undo_path())
}

pub fn list_organize_batches() -> Vec<OrganizeBatch> {
    load_batches_at(&undo_path())
        .unwrap_or_default()
        .into_iter()
        .rev()
        .collect()
}

fn undo_organize_at(batch_id: &str, store_path: &Path) -> Result<UndoResult, String> {
    let mut list = load_batches_at(store_path)?;
    let batch = list
        .iter_mut()
        .find(|b| b.batch_id == batch_id)
        .ok_or_else(|| "找不到该归档记录".to_string())?;
    if batch.undone {
        return Err("该批次已经全部撤销过了".into());
    }
    let root_clean = validate_local_abs_path(&batch.target_path)?;
    let root = Path::new(&root_clean);
    if has_reparse_ancestor_or_self(root) {
        return Err("归档根目录包含重解析点，已中止撤销".into());
    }
    let root_id = object_identity(root).ok_or_else(|| "无法读取归档根目录标识".to_string())?;

    let mut restored = 0u64;
    let mut skipped = 0u64;
    let mut remaining_entries: Vec<OrganizeMove> = Vec::new();

    for mv in batch.entries.drain(..) {
        let Ok(from_clean) = validate_local_abs_path(&mv.from) else {
            skipped += 1;
            remaining_entries.push(mv);
            continue;
        };
        let Ok(to_clean) = validate_local_abs_path(&mv.to) else {
            skipped += 1;
            remaining_entries.push(mv);
            continue;
        };
        let from = Path::new(&from_clean);
        let to = Path::new(&to_clean);

        let from_parent_ok = from
            .parent()
            .and_then(object_identity)
            .map(|id| id.volume_serial == root_id.volume_serial && id.file_index == root_id.file_index)
            .unwrap_or(false);
        let to_grandparent_ok = to
            .parent()
            .and_then(|p| p.parent())
            .and_then(object_identity)
            .map(|id| id.volume_serial == root_id.volume_serial && id.file_index == root_id.file_index)
            .unwrap_or(false);
        if !from_parent_ok || !to_grandparent_ok || has_reparse_ancestor_or_self(to) {
            skipped += 1;
            remaining_entries.push(mv);
            continue;
        }
        let to_is_file = std::fs::symlink_metadata(to)
            .map(|m| m.file_type().is_file() && (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0)
            .unwrap_or(false);
        let identity_ok = match (mv.identity, object_identity(to)) {
            (Some(exp), Some(cur)) => {
                cur.volume_serial == exp.volume_serial
                    && cur.file_index == exp.file_index
                    && cur.size == exp.size
                    && cur.mtime_low == exp.mtime_low
                    && cur.mtime_high == exp.mtime_high
            }
            _ => false,
        };
        if !to_is_file || !identity_ok || std::fs::symlink_metadata(from).is_ok() {
            skipped += 1;
            remaining_entries.push(mv);
            continue;
        }
        if rename_no_replace(to, from).is_ok() {
            restored += 1;
        } else {
            skipped += 1;
            remaining_entries.push(mv);
        }
    }

    // 仅尝试移除本次归档新建且已变空的分类目录（非递归 remove_dir）
    let mut still_dirs = Vec::new();
    for d_str in batch.created_dirs.drain(..) {
        if let Ok(clean_d) = validate_local_abs_path(&d_str) {
            let dp = Path::new(&clean_d);
            let parent_ok = dp
                .parent()
                .and_then(object_identity)
                .map(|id| id.volume_serial == root_id.volume_serial && id.file_index == root_id.file_index)
                .unwrap_or(false);
            if parent_ok && !has_reparse_ancestor_or_self(dp) {
                if std::fs::remove_dir(dp).is_ok() {
                    continue;
                }
            }
        }
        still_dirs.push(d_str);
    }
    batch.created_dirs = still_dirs;
    batch.entries = remaining_entries;
    let remaining = batch.entries.len();
    batch.undone = remaining == 0;
    save_batches_at(store_path, &list)?;

    let message = if remaining == 0 {
        format!("已全部撤销并还原 {} 个文件", restored)
    } else if restored == 0 {
        format!("未能还原（{} 个文件正被占用、已移走或原位存在同名冲突），记录已保留", skipped)
    } else {
        format!("已还原 {} 个文件，另有 {} 个因占用或冲突跳过（已保留待重试）", restored, remaining)
    };
    Ok(UndoResult {
        restored,
        skipped,
        remaining,
        message,
    })
}

pub fn undo_organize(batch_id: &str) -> Result<UndoResult, String> {
    undo_organize_at(batch_id, &undo_path())
}

// ======================= 4. 磁盘占用可视化树 =======================

fn fast_dir_total(
    path: &Path,
    start: Instant,
    budget: Duration,
    truncated: &AtomicBool,
    counter: &AtomicU64,
) -> (u64, u64) {
    if is_reparse_point(path) {
        return (0, 0);
    }
    let mut bytes = 0u64;
    let mut files = 0u64;
    let walker = WalkDir::new(path)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|e| !is_reparse_point(e.path()));
    for entry in walker.filter_map(|e| e.ok()) {
        if (files & 511) == 0 && start.elapsed() > budget {
            truncated.store(true, Ordering::Relaxed);
            break;
        }
        if entry.file_type().is_file() && !entry.path_is_symlink() {
            if let Ok(md) = std::fs::symlink_metadata(entry.path()) {
                let attrs = md.file_attributes();
                if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0 && !crate::util::is_cloud_attr(attrs) {
                    bytes = bytes.saturating_add(md.len());
                    files += 1;
                    counter.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
    (bytes, files)
}

pub fn scan_disk_tree(
    root: &str,
    emit: &(dyn Fn(OrganizeProgress) + Sync),
) -> Result<DiskTreeResult, String> {
    let t0 = Instant::now();
    let budget = Duration::from_secs(18);
    let raw_root = {
        let t = root.trim().trim_matches('"');
        if t.len() == 2 && t.as_bytes()[1] == b':' {
            format!("{}\\", t)
        } else {
            t.to_string()
        }
    };
    let clean_root = validate_local_abs_path(&raw_root)?;
    let rp = Path::new(&clean_root);
    if has_reparse_ancestor_or_self(rp) {
        return Err(format!("目录包含重解析点，已跳过：{}", clean_root));
    }
    if !rp.is_dir() {
        return Err(format!("目录不存在：{}", clean_root));
    }

    // 保留 DirEntry.metadata() 回退（Windows 目录枚举缓存 WIN32_FIND_DATAW 无需打开句柄，
    // 能如实读出被内核独占的 pagefile.sys / hiberfil.sys / swapfile.sys 大小，且保留重解析点标志）
    let entries: Vec<(PathBuf, Option<(u64, u32, bool)>)> = std::fs::read_dir(rp)
        .map_err(|e| format!("无法读取目录：{e}"))?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let md = std::fs::symlink_metadata(&p).or_else(|_| e.metadata()).ok()?;
            let attrs = md.file_attributes();
            if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
                || (!md.file_type().is_dir() && crate::util::is_cloud_attr(attrs))
            {
                return None;
            }
            Some((p, Some((md.len(), attrs, md.file_type().is_dir()))))
        })
        .collect();

    let total_top = entries.len() as u64;
    let done_top = AtomicU64::new(0);
    let file_counter = AtomicU64::new(0);
    let truncated = AtomicBool::new(false);
    let nodes: std::sync::Mutex<Vec<DiskNode>> = std::sync::Mutex::new(Vec::new());
    let queue: std::sync::Mutex<Vec<(PathBuf, Option<(u64, u32, bool)>)>> =
        std::sync::Mutex::new(entries);
    let worker_count = (total_top as usize).clamp(1, 8);

    std::thread::scope(|s| {
        for _ in 0..worker_count {
            let (done_top, file_counter, truncated, nodes, queue) =
                (&done_top, &file_counter, &truncated, &nodes, &queue);
            s.spawn(move || loop {
                let item = {
                    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                    q.pop()
                };
                let Some((p, meta_hint)) = item else { break };
                if t0.elapsed() > budget {
                    truncated.store(true, Ordering::Relaxed);
                    continue;
                }
                let name = p
                    .file_name()
                    .map(|x| x.to_string_lossy().to_string())
                    .unwrap_or_else(|| p.to_string_lossy().to_string());
                let Some((file_len, attrs, is_dir)) = meta_hint.or_else(|| {
                    std::fs::symlink_metadata(&p)
                        .ok()
                        .map(|m| (m.len(), m.file_attributes(), m.file_type().is_dir()))
                }) else {
                    continue;
                };
                if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                    continue;
                }
                let mut sub_nodes = Vec::new();
                let (bytes, files) = if !is_dir {
                    file_counter.fetch_add(1, Ordering::Relaxed);
                    (file_len, 1)
                } else {
                    let mut sum_b = 0u64;
                    let mut sum_f = 0u64;
                    if let Ok(rd) = std::fs::read_dir(&p) {
                        for sub in rd.flatten() {
                            if t0.elapsed() > budget {
                                truncated.store(true, Ordering::Relaxed);
                                break;
                            }
                            let sp = sub.path();
                            let Ok(smd) = std::fs::symlink_metadata(&sp) else {
                                continue;
                            };
                            let sattrs = smd.file_attributes();
                            if (sattrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                                continue;
                            }
                            let sname = sub.file_name().to_string_lossy().to_string();
                            let sdir = smd.file_type().is_dir();
                            if !sdir && crate::util::is_cloud_attr(sattrs) {
                                continue;
                            }
                            let (sb, sf) = if sdir {
                                fast_dir_total(&sp, t0, budget, truncated, file_counter)
                            } else {
                                file_counter.fetch_add(1, Ordering::Relaxed);
                                (smd.len(), 1)
                            };
                            sum_b = sum_b.saturating_add(sb);
                            sum_f = sum_f.saturating_add(sf);
                            if sb > 0 {
                                sub_nodes.push(DiskNode {
                                    name: sname,
                                    path: sp.to_string_lossy().to_string(),
                                    bytes: sb,
                                    size_text: fmt_size(sb),
                                    files: sf,
                                    is_dir: sdir,
                                    share: 0.0,
                                    children: vec![],
                                });
                            }
                        }
                    }
                    sub_nodes.sort_by(|a, b| b.bytes.cmp(&a.bytes));
                    sub_nodes.truncate(6);
                    for sn in &mut sub_nodes {
                        sn.share = if sum_b > 0 {
                            sn.bytes as f64 / sum_b as f64
                        } else {
                            0.0
                        };
                    }
                    (sum_b, sum_f)
                };

                if bytes > 0 {
                    nodes.lock().unwrap_or_else(|e| e.into_inner()).push(DiskNode {
                        name: name.clone(),
                        path: p.to_string_lossy().to_string(),
                        bytes,
                        size_text: fmt_size(bytes),
                        files,
                        is_dir,
                        share: 0.0,
                        children: sub_nodes,
                    });
                }
                let d = done_top.fetch_add(1, Ordering::Relaxed) + 1;
                emit(OrganizeProgress {
                    kind: "tree".into(),
                    phase: "正在分析目录占用…".into(),
                    done: d,
                    total: total_top,
                    detail: name,
                });
            });
        }
    });

    let mut children = nodes.into_inner().unwrap_or_else(|e| e.into_inner());
    children.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    let total_bytes: u64 = children.iter().map(|c| c.bytes).sum();
    let total_files: u64 = children.iter().map(|c| c.files).sum();

    if children.len() > 26 {
        let rest = children.split_off(26);
        let rb: u64 = rest.iter().map(|c| c.bytes).sum();
        let rf: u64 = rest.iter().map(|c| c.files).sum();
        if rb > 0 {
            children.push(DiskNode {
                name: format!("其他 {} 项", rest.len()),
                path: clean_root.clone(),
                bytes: rb,
                size_text: fmt_size(rb),
                files: rf,
                is_dir: false,
                share: 0.0,
                children: vec![],
            });
        }
    }
    for c in &mut children {
        c.share = if total_bytes > 0 {
            c.bytes as f64 / total_bytes as f64
        } else {
            0.0
        };
    }

    Ok(DiskTreeResult {
        root: clean_root,
        total_bytes,
        total_text: fmt_size(total_bytes),
        total_files,
        elapsed_ms: t0.elapsed().as_millis(),
        truncated: truncated.load(Ordering::Relaxed),
        children,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_scanner_groups_exact_matches_and_dedups_roots_and_hardlinks() {
        let dir = std::env::temp_dir().join(format!("cleaner-dup-test-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let payload = vec![0x42u8; 1024 * 1024 + 17];
        std::fs::write(dir.join("a.bin"), &payload).unwrap();
        std::fs::write(dir.join("b.bin"), &payload).unwrap();
        let hl_payload = vec![0x77u8; 1024 * 1024 + 31];
        std::fs::write(dir.join("orig_hl.bin"), &hl_payload).unwrap();
        std::fs::hard_link(dir.join("orig_hl.bin"), dir.join("alias_hl.bin")).unwrap();
        let mut diff = payload.clone();
        diff[1024 * 1024] = 0x99;
        std::fs::write(dir.join("c.bin"), &diff).unwrap();

        let ds = dir.to_string_lossy().to_string();
        // 故意重复传入同一根目录，验证按物理 file_index 去重
        let res = scan_duplicates(vec![ds.clone(), ds], 1, &[], &|_| {});
        assert_eq!(res.total_groups, 1);
        assert_eq!(res.groups[0].files.len(), 2);
        assert!(res.groups[0].files.iter().all(|f| f.identity.is_some()));
        assert_eq!(res.skipped_hardlinks, 1, "硬链接对象应跳过且计数");
        assert_eq!(res.groups[0].files.iter().filter(|f| f.keep_suggested).count(), 1);
        let _ = crate::util::safe_remove_dir_no_follow(&dir);
    }

    #[test]
    fn organize_preview_apply_and_partial_undo_isolated() {
        let base = std::env::temp_dir().join(format!("cleaner-org-test-{}", random_token_hex()));
        let dir = base.join("inbox");
        let store = base.join("undo.json");
        std::fs::create_dir_all(&dir).unwrap();
        // 预先存在的「文档」目录，撤销时绝不能误删
        std::fs::create_dir_all(dir.join("文档")).unwrap();
        std::fs::write(dir.join("photo.png"), b"png").unwrap();
        std::fs::write(dir.join("notes.pdf"), b"pdf").unwrap();
        std::fs::write(dir.join("keep.lnk"), b"lnk").unwrap();

        let ds = dir.to_string_lossy().to_string();
        let plan = preview_organize(&ds, "type", &[]).unwrap();
        assert_eq!(plan.total_files, 2);
        assert_eq!(plan.skipped_count, 1);

        let batch = apply_frozen_organize_at(&plan, &["图片".into(), "文档".into()], &[], &store).unwrap();
        assert!(dir.join("图片").join("photo.png").is_file());
        assert!(dir.join("文档").join("notes.pdf").is_file());
        assert!(dir.join("keep.lnk").is_file());

        // 制造原位冲突，验证部分撤销保留未恢复条目且不覆盖新文件
        std::fs::write(dir.join("notes.pdf"), b"new_pdf").unwrap();
        let u1 = undo_organize_at(&batch.batch_id, &store).unwrap();
        assert_eq!(u1.restored, 1);
        assert_eq!(u1.remaining, 1);
        assert!(dir.join("photo.png").is_file());
        assert!(!dir.join("图片").exists(), "新建且变空的分类目录应移除");
        assert_eq!(std::fs::read(dir.join("notes.pdf")).unwrap(), b"new_pdf");
        assert!(dir.join("文档").join("notes.pdf").is_file());

        // 移走冲突后可继续重试撤销剩余 1 项
        std::fs::remove_file(dir.join("notes.pdf")).unwrap();
        let u2 = undo_organize_at(&batch.batch_id, &store).unwrap();
        assert_eq!(u2.restored, 1);
        assert_eq!(u2.remaining, 0);
        assert_eq!(std::fs::read(dir.join("notes.pdf")).unwrap(), b"pdf");
        assert!(dir.join("文档").is_dir(), "归档前已存在的目录应保留");

        let _ = crate::util::safe_remove_dir_no_follow(&base);
    }

    #[test]
    fn undo_skips_file_modified_after_archive() {
        let base = std::env::temp_dir().join(format!("cleaner-org-id-{}", random_token_hex()));
        let dir = base.join("inbox");
        let store = base.join("undo.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("doc.pdf"), b"original").unwrap();

        let plan = preview_organize(&dir.to_string_lossy(), "type", &[]).unwrap();
        let batch = apply_frozen_organize_at(&plan, &["文档".into()], &[], &store).unwrap();
        // 归档后篡改目标文件，撤销时必须保守跳过
        std::fs::write(dir.join("文档").join("doc.pdf"), b"replaced_longer").unwrap();
        let u = undo_organize_at(&batch.batch_id, &store).unwrap();
        assert_eq!(u.restored, 0);
        assert_eq!(u.remaining, 1);
        assert!(!dir.join("doc.pdf").exists());

        let _ = crate::util::safe_remove_dir_no_follow(&base);
    }

    #[test]
    fn organize_fails_before_moving_when_undo_store_corrupt() {
        let base = std::env::temp_dir().join(format!("cleaner-org-corrupt-{}", random_token_hex()));
        let dir = base.join("inbox");
        let store = base.join("undo.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("doc.pdf"), b"original").unwrap();
        std::fs::write(&store, b"{ broken undo json").unwrap();

        let plan = preview_organize(&dir.to_string_lossy(), "type", &[]).unwrap();
        let err = apply_frozen_organize_at(&plan, &["文档".into()], &[], &store)
            .expect_err("损坏的撤销台账必须在移动任何文件前中止");
        assert!(err.contains("损坏"));
        assert!(dir.join("doc.pdf").is_file(), "原文件不应被移动");
        assert!(!dir.join("文档").exists(), "分类目录不应被创建");

        let _ = crate::util::safe_remove_dir_no_follow(&base);
    }

    #[test]
    fn disk_tree_counts_folder() {
        let dir = std::env::temp_dir().join(format!("cleaner-tree-test-{}", random_token_hex()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("x.dat"), vec![7u8; 8192]).unwrap();
        let tree = scan_disk_tree(&dir.to_string_lossy(), &|_| {}).unwrap();
        assert_eq!(tree.total_bytes, 8192);
        assert_eq!(tree.children.len(), 1);
        let _ = crate::util::safe_remove_dir_no_follow(&dir);
    }

    #[test]
    fn startup_guard_protects_audio_security_and_ime() {
        assert!(protected_startup_reason("SecurityHealth", r"%windir%\system32\SecurityHealthSystray.exe").is_some());
        assert!(protected_startup_reason("RtkAudUService", r"C:\Windows\System32\RtkAudUService64.exe").is_some());
        assert!(protected_startup_reason("Touchpad", r"C:\Program Files\Synaptics\SynTPEnh.exe").is_some());
        assert!(protected_startup_reason("Steam", r"D:\Steam\steam.exe -silent").is_none());
    }
}
