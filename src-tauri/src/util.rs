use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
const FILE_ATTRIBUTE_UNPINNED: u32 = 0x0010_0000;
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
const DRIVE_FIXED: u32 = 3;

static NONCE_SEQ: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
#[derive(Default)]
struct FileTime {
    low: u32,
    high: u32,
}

#[repr(C)]
#[derive(Default)]
struct ByHandleFileInformation {
    file_attributes: u32,
    creation_time: FileTime,
    last_access_time: FileTime,
    last_write_time: FileTime,
    volume_serial_number: u32,
    file_size_high: u32,
    file_size_low: u32,
    number_of_links: u32,
    file_index_high: u32,
    file_index_low: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetFileInformationByHandle(
        handle: *mut std::ffi::c_void,
        info: *mut ByHandleFileInformation,
    ) -> i32;
    fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetFullPathNameW(
        filename: *const u16,
        buffer_len: u32,
        buffer: *mut u16,
        file_part: *mut *mut u16,
    ) -> u32;
}

#[link(name = "bcrypt")]
extern "system" {
    fn BCryptGenRandom(
        alg: *mut std::ffi::c_void,
        buf: *mut u8,
        len: u32,
        flags: u32,
    ) -> i32;
}

const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileIdentity {
    pub volume_serial: u32,
    pub file_index: u64,
    pub n_links: u32,
    pub size: u64,
    pub mtime_low: u32,
    pub mtime_high: u32,
    pub attributes: u32,
}

pub fn wide_z(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn wide_path_z(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// 生成 128-bit 高熵十六进制令牌（使用 Windows BCryptGenRandom）
pub fn random_token_hex() -> String {
    let mut bytes = [0u8; 16];
    let rc = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if rc != 0 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = NONCE_SEQ.fetch_add(1, Ordering::Relaxed) as u128;
        let pid = std::process::id() as u128;
        bytes = (nanos ^ (seq << 64) ^ (pid << 32)).to_le_bytes();
    }
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{:02x}", b);
    }
    out
}

pub fn fmt_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KB * KB * KB {
        format!("{:.2} GB", b / (KB * KB * KB))
    } else if b >= KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn to_mb(bytes: u64) -> f64 {
    bytes as f64 / 1024.0 / 1024.0
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 严格校验 Windows 本地盘符绝对路径（拒绝 \\?\、\\.\、UNC、..、.、控制字符、尾随空格/点、替换字符）
pub fn validate_local_abs_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("路径为空".into());
    }
    if raw.contains('\0') || raw.contains('\u{FFFD}') || raw.chars().any(|c| c.is_control()) {
        return Err("路径包含非法或损毁字符".into());
    }
    if raw != raw.trim() {
        return Err("路径首尾包含空白字符".into());
    }
    if raw.starts_with(r"\\") || raw.starts_with("//") {
        return Err("不支持 UNC 或设备命名空间路径（\\\\?\\ / \\\\.\\）".into());
    }
    let s = raw.replace('/', "\\");
    let b = s.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return Err("仅支持带盘符的完整本地绝对路径（如 C:\\...）".into());
    }
    let drive = (b[0] as char).to_ascii_uppercase();
    let rest = &s[3..];
    if rest.contains(':') {
        return Err("路径包含非法冒号或备用数据流语法".into());
    }
    let mut clean_parts: Vec<&str> = Vec::new();
    for part in rest.split('\\') {
        if part.is_empty() {
            continue;
        }
        if part == "." || part == ".." {
            return Err("路径不允许包含 . 或 .. 跳转段".into());
        }
        if part.ends_with(' ') || part.ends_with('.') {
            return Err(format!("路径段「{}」含尾随空格或点，已保守拒绝", part));
        }
        clean_parts.push(part);
    }
    if clean_parts.is_empty() {
        Ok(format!("{}:\\", drive))
    } else {
        Ok(format!("{}:\\{}", drive, clean_parts.join("\\")))
    }
}

/// 确保路径能无损转成 Rust UTF-8（拒绝含孤立代理对的文件名）
pub fn strict_path_string(p: &Path) -> Option<String> {
    let s = p.to_str()?;
    if s.contains('\u{FFFD}') {
        None
    } else {
        Some(s.to_string())
    }
}

pub fn is_fixed_drive_letter(drive: char) -> bool {
    let root = wide_z(&format!("{}:\\", drive.to_ascii_uppercase()));
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

pub fn full_path_norm(p: &Path) -> Option<String> {
    let w = wide_path_z(p);
    let needed = unsafe { GetFullPathNameW(w.as_ptr(), 0, std::ptr::null_mut(), std::ptr::null_mut()) };
    if needed == 0 || needed > 32768 {
        return None;
    }
    let mut buf = vec![0u16; needed as usize + 1];
    let len = unsafe { GetFullPathNameW(w.as_ptr(), buf.len() as u32, buf.as_mut_ptr(), std::ptr::null_mut()) };
    if len == 0 {
        return None;
    }
    let s = String::from_utf16(&buf[..len as usize]).ok()?;
    let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
    Some(stripped.trim_end_matches('\\').to_lowercase())
}

/// 统一生成用于路径去重的规范键
pub fn canonical_key(p: &Path) -> String {
    let raw = std::fs::canonicalize(p)
        .unwrap_or_else(|_| p.to_path_buf())
        .to_string_lossy()
        .to_string();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped.trim_end_matches('\\').to_lowercase()
}

pub fn is_cloud_attr(attrs: u32) -> bool {
    (attrs
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_UNPINNED
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
        != 0
}

pub fn is_reparse_point(p: &Path) -> bool {
    std::fs::symlink_metadata(p)
        .map(|md| (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
        .unwrap_or(true) // fail-closed：元数据不可读视为不可信
}

pub fn is_cloud_placeholder(p: &Path) -> bool {
    std::fs::symlink_metadata(p)
        .map(|md| is_cloud_attr(md.file_attributes()))
        .unwrap_or(true)
}

/// 判断路径自身或其任意已存在祖先目录是否为重解析点（fail-closed）
pub fn has_reparse_ancestor_or_self(path: &Path) -> bool {
    let Some(s) = strict_path_string(path) else {
        return true;
    };
    let Ok(clean) = validate_local_abs_path(&s) else {
        return true;
    };
    let mut cur = PathBuf::from(&clean[..3]);
    let rest = &clean[3..];
    if rest.is_empty() {
        return false;
    }
    for part in rest.split('\\').filter(|x| !x.is_empty()) {
        cur.push(part);
        match std::fs::symlink_metadata(&cur) {
            Ok(md) => {
                if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                    return true;
                }
            }
            Err(_) => return true,
        }
    }
    false
}

/// 对尚未创建终点的路径，检查其所有已存在祖先是否包含重解析点（fail-closed）
pub fn has_reparse_existing_ancestor(path: &Path) -> bool {
    let Some(s) = strict_path_string(path) else {
        return true;
    };
    let Ok(clean) = validate_local_abs_path(&s) else {
        return true;
    };
    let mut cur = PathBuf::from(&clean[..3]);
    for part in clean[3..].split('\\').filter(|x| !x.is_empty()) {
        cur.push(part);
        match std::fs::symlink_metadata(&cur) {
            Ok(md) => {
                if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                    return true;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => return true,
        }
    }
    false
}

/// 直接从已打开的 Windows 文件/目录句柄读取唯一卷序列号与文件索引（零 TOCTOU 重开）
pub fn object_identity_from_handle(handle: *mut std::ffi::c_void) -> Option<FileIdentity> {
    let mut info = ByHandleFileInformation::default();
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    if ok == 0 {
        return None;
    }
    Some(FileIdentity {
        volume_serial: info.volume_serial_number,
        file_index: ((info.file_index_high as u64) << 32) | (info.file_index_low as u64),
        n_links: info.number_of_links,
        size: ((info.file_size_high as u64) << 32) | (info.file_size_low as u64),
        mtime_low: info.last_write_time.low,
        mtime_high: info.last_write_time.high,
        attributes: info.file_attributes,
    })
}

/// 打开对象自身（不跟随重解析点）并读取 Windows 唯一卷序列号与文件索引
pub fn object_identity(path: &Path) -> Option<FileIdentity> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .access_mode(0) // 仅查询属性/身份，不抢占读写共享
        .share_mode(0x1 | 0x2 | 0x4)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    object_identity_from_handle(file.as_raw_handle())
}

/// 判断是否位于 OneDrive / 常见云同步根目录下
pub fn is_in_sync_root(path: &Path) -> bool {
    let Some(p) = full_path_norm(path) else {
        return true;
    };
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Ok(v) = std::env::var(var) {
            let low = v.trim().trim_end_matches('\\').replace('/', "\\").to_lowercase();
            if !low.is_empty() && path_has_component_prefix(&p, &low) {
                return true;
            }
        }
    }
    false
}

/// 按路径组件边界判断 `path` 是否等于或位于 `prefix` 之下（双方须为已小写反斜杠无尾斜杠路径）
pub fn path_has_component_prefix(path: &str, prefix: &str) -> bool {
    if prefix.is_empty() {
        return false;
    }
    if path == prefix {
        return true;
    }
    path.starts_with(prefix) && path.as_bytes().get(prefix.len()) == Some(&b'\\')
}

/// 同卷原子无覆盖改名（不传 MOVEFILE_REPLACE_EXISTING，目标已存在时由内核拒绝）
pub fn rename_no_replace(from: &Path, to: &Path) -> Result<(), String> {
    let wf = wide_path_z(from);
    let wt = wide_path_z(to);
    let ok = unsafe { MoveFileExW(wf.as_ptr(), wt.as_ptr(), 0) };
    if ok == 0 {
        Err(format!("原子改名失败：{}", std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

/// 原子持久化写入配置文件/台账（独占临时文件 + flush/sync + write-through 替换，防止截断丢失白名单）
pub fn atomic_write_bytes(path: &Path, data: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or_else(|| "目标缺少父目录".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    if has_reparse_ancestor_or_self(parent) {
        return Err("配置父目录包含重解析点，拒绝写入".into());
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("data"),
        random_token_hex()
    );
    let tmp = parent.join(tmp_name);
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("创建临时文件失败：{e}"))?;
        if let Err(e) = f.write_all(data).and_then(|_| f.sync_all()) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("写入临时文件失败：{e}"));
        }
    }
    let wf = wide_path_z(&tmp);
    let wt = wide_path_z(path);
    let ok = unsafe {
        MoveFileExW(
            wf.as_ptr(),
            wt.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        let err = std::io::Error::last_os_error();
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("原子替换文件失败：{err}"));
    }
    Ok(())
}

/// 获取私有进程交互目录 `%LOCALAPPDATA%\cleaner\run`（比公共 `%TEMP%` 隔离度更高）
pub fn private_run_dir() -> Result<PathBuf, String> {
    let base = dirs::data_local_dir().ok_or_else(|| "无法定位 LOCALAPPDATA 目录".to_string())?;
    let dir = base.join("cleaner").join("run");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建私有运行目录失败：{e}"))?;
    if has_reparse_ancestor_or_self(&dir) {
        return Err("私有运行目录包含重解析点，已中止提权".into());
    }
    Ok(dir)
}

/// 安全的非跟随递归删除目录：
/// 先核验根节点非重解析点（若为联接仅移除联接壳本身），再委托 Rust 1.77+ Windows 标准库
/// `std::fs::remove_dir_all`（内部基于句柄相对打开 + FILE_OPEN_REPARSE_POINT，不按字符串路径重开子目录，防重解析点替换竞态）
pub fn safe_remove_dir_no_follow(dir: &Path) -> Result<(), String> {
    let md = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("读取目录元数据失败：{e}")),
    };
    if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return remove_reparse_dir_only(dir);
    }
    if !md.file_type().is_dir() {
        return Err("目标不是目录".into());
    }
    std::fs::remove_dir_all(dir).map_err(|e| format!("安全移除目录失败（如含只读或受占文件请在资源管理器中手动核对移除）：{e}"))
}

/// 仅解除 NTFS 目录联接并移除其空目录壳（绝不触碰目标目录内容）
pub fn remove_reparse_dir_only(link: &Path) -> Result<(), String> {
    let _ = junction::delete(link);
    match std::fs::symlink_metadata(link) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => std::fs::remove_dir(link).map_err(|e| format!("移除目录联接空壳失败：{e}")),
        Err(e) => Err(format!("校验目录联接移除失败：{e}")),
    }
}

pub fn rel_time(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return "—".into() };
    let Ok(d) = SystemTime::now().duration_since(t) else {
        return "—".into();
    };
    let days = d.as_secs() / 86400;
    if days == 0 {
        "今天".into()
    } else if days < 30 {
        format!("{} 天前", days)
    } else if days < 365 {
        format!("{} 个月前", days / 30)
    } else {
        format!("{} 年前", days / 365)
    }
}

/// 展开 %VAR% 环境变量，若存在未展开环境变量则返回 None
pub fn expand_env_strict(s: &str) -> Option<String> {
    let out = expand_env(s);
    if out.contains('%') {
        None
    } else {
        Some(out)
    }
}

/// 展开 %VAR% 环境变量，并支持路径段里的 `*` 通配（只匹配非重解析目录，且拒绝 `..` 与未展开变量）
pub fn expand(pattern: &str) -> Vec<PathBuf> {
    let Some(raw) = expand_env_strict(pattern) else {
        return vec![];
    };
    if raw.starts_with(r"\\") || raw.starts_with("//") || raw.contains('\0') {
        return vec![];
    }
    let s = raw.replace('/', "\\");
    let parts: Vec<&str> = s.split('\\').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() || !parts[0].ends_with(':') || parts[0].len() != 2 {
        return vec![];
    }
    if parts.iter().any(|&p| p == "." || p == ".." || p.ends_with(' ') || p.ends_with('.')) {
        return vec![];
    }
    let mut cur: Vec<PathBuf> = vec![PathBuf::from(format!("{}\\", parts[0].to_uppercase()))];
    for part in &parts[1..] {
        let mut next = Vec::new();
        for base in &cur {
            if *part == "*" {
                if next.len() >= 128 {
                    break;
                }
                if let Ok(rd) = std::fs::read_dir(base) {
                    for e in rd.flatten() {
                        let ep = e.path();
                        if !is_reparse_point(&ep) && ep.is_dir() {
                            next.push(ep);
                            if next.len() >= 128 {
                                break;
                            }
                        }
                    }
                }
            } else {
                let p = base.join(part);
                if p.exists() && !is_reparse_point(&p) {
                    next.push(p);
                }
            }
        }
        cur = next;
        if cur.is_empty() {
            break;
        }
    }
    cur.into_iter()
        .filter(|p| !has_reparse_ancestor_or_self(p))
        .collect()
}

pub fn expand_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(end) = chars[i + 1..].iter().position(|c| *c == '%') {
                let name: String = chars[i + 1..i + 1 + end].iter().collect();
                if !name.is_empty() {
                    if let Ok(v) = std::env::var(&name) {
                        out.push_str(&v);
                        i = i + end + 2;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[derive(Clone, Debug)]
pub enum Filter {
    All,
    OlderThan(u64),
    OlderThanHours(u64),
    NameContains(String),
    OlderAndContains(u64, String),
}

impl Filter {
    fn matches(&self, entry: &walkdir::DirEntry, md: &std::fs::Metadata, now: SystemTime) -> bool {
        let check_age_secs = |min_secs: u64| {
            let Ok(mtime) = md.modified() else {
                return false; // fail-closed：读不到修改时间则不匹配旧文件清理
            };
            let age = now.duration_since(mtime).map(|d| d.as_secs()).unwrap_or(0);
            age >= min_secs
        };
        let check_name = |needle: &str| {
            entry
                .file_name()
                .to_string_lossy()
                .to_lowercase()
                .contains(needle)
        };
        match self {
            Filter::All => true,
            Filter::OlderThan(days) => check_age_secs(days.saturating_mul(86400)),
            Filter::OlderThanHours(hours) => check_age_secs(hours.saturating_mul(3600)),
            Filter::NameContains(s) => check_name(s),
            Filter::OlderAndContains(days, s) => {
                check_age_secs(days.saturating_mul(86400)) && check_name(s)
            }
        }
    }
}

#[derive(Default, Clone, Copy)]
pub struct DirStat {
    pub bytes: u64,
    pub files: u64,
    pub last: Option<SystemTime>,
}

impl DirStat {
    pub fn merge(&mut self, o: DirStat) {
        self.bytes = self.bytes.saturating_add(o.bytes);
        self.files = self.files.saturating_add(o.files);
        self.last = match (self.last, o.last) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, b) => b,
        };
    }
}

/// 白名单：命中则永不扫描或修改（同时核对规范路径与 canonicalize 真实路径，按路径边界匹配）
pub fn is_whitelisted(path: &Path, whitelist: &[String]) -> bool {
    if whitelist.is_empty() {
        return false;
    }
    let p_norm = full_path_norm(path)
        .unwrap_or_else(|| path.to_string_lossy().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string());
    let p_canon = canonical_key(path);
    whitelist.iter().any(|w| {
        let wt = w.trim();
        if wt.is_empty() {
            return false;
        }
        let wp = Path::new(wt);
        let w_norm = full_path_norm(wp)
            .unwrap_or_else(|| wt.to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string());
        let w_canon = canonical_key(wp);
        path_has_component_prefix(&p_norm, &w_norm)
            || path_has_component_prefix(&p_canon, &w_canon)
            || path_has_component_prefix(&p_canon, &w_norm)
    })
}

pub fn dir_stats(
    path: &Path,
    filter: &Filter,
    max_depth: usize,
    whitelist: &[String],
) -> DirStat {
    let mut st = DirStat::default();
    if has_reparse_ancestor_or_self(path) || is_in_sync_root(path) || is_whitelisted(path, whitelist) {
        return st;
    }
    let now = SystemTime::now();
    let walker = WalkDir::new(path)
        .max_depth(max_depth)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|e| !is_reparse_point(e.path()));
    for entry in walker.filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() || entry.path_is_symlink() {
            continue;
        }
        let ep = entry.path();
        if strict_path_string(ep).is_none() || is_whitelisted(ep, whitelist) {
            continue;
        }
        let Ok(md) = std::fs::symlink_metadata(ep) else {
            continue;
        };
        if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || is_cloud_attr(md.file_attributes()) {
            continue;
        }
        if !filter.matches(&entry, &md, now) {
            continue;
        }
        st.bytes = st.bytes.saturating_add(md.len());
        st.files = st.files.saturating_add(1);
        if let Ok(m) = md.modified() {
            st.last = Some(match st.last {
                Some(p) if p > m => p,
                _ => m,
            });
        }
    }
    st
}

/// 精确统计目录总字节数与文件数（拒绝重解析根及子重解析点）
pub fn exact_dir_size(path: &Path) -> (u64, u64) {
    if has_reparse_ancestor_or_self(path) {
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
        if entry.file_type().is_file() && !entry.path_is_symlink() {
            if let Ok(md) = std::fs::symlink_metadata(entry.path()) {
                if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
                    bytes = bytes.saturating_add(md.len());
                    files = files.saturating_add(1);
                }
            }
        }
    }
    (bytes, files)
}

fn replace_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    let low_h = haystack.to_lowercase();
    let low_n = needle.to_lowercase();
    if low_h.len() != haystack.len() || low_n.len() != needle.len() {
        return haystack.replace(needle, replacement);
    }
    let mut out = String::with_capacity(haystack.len());
    let mut start = 0;
    while let Some(pos) = low_h[start..].find(&low_n) {
        out.push_str(&haystack[start..start + pos]);
        out.push_str(replacement);
        start += pos + low_n.len();
    }
    out.push_str(&haystack[start..]);
    out
}

/// 大小写不敏感路径脱敏（替换 USERPROFILE 根目录与用户名）
pub fn redact(s: &str) -> String {
    let mut out = s.to_string();
    if let Ok(up) = std::env::var("USERPROFILE") {
        if up.len() > 3 {
            out = replace_case_insensitive(&out, &up, r"<用户目录>");
        }
    }
    for key in ["USERNAME", "USER"] {
        if let Ok(v) = std::env::var(key) {
            if v.len() > 1 {
                out = replace_case_insensitive(&out, &v, "<用户>");
            }
        }
    }
    out
}

/// 收集符合过滤条件的普通非重解析、非云端占位文件
pub fn walk_files(
    path: &Path,
    filter: &Filter,
    max_depth: usize,
    whitelist: &[String],
    out: &mut Vec<(PathBuf, u64)>,
) {
    if has_reparse_ancestor_or_self(path) || is_in_sync_root(path) || is_whitelisted(path, whitelist) {
        return;
    }
    let now = SystemTime::now();
    let walker = WalkDir::new(path)
        .max_depth(max_depth)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|e| !is_reparse_point(e.path()));
    for entry in walker.filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() || entry.path_is_symlink() {
            continue;
        }
        let ep = entry.path();
        if strict_path_string(ep).is_none() || is_whitelisted(ep, whitelist) {
            continue;
        }
        let Ok(md) = std::fs::symlink_metadata(ep) else {
            continue;
        };
        if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || is_cloud_attr(md.file_attributes()) {
            continue;
        }
        if !filter.matches(&entry, &md, now) {
            continue;
        }
        out.push((ep.to_path_buf(), md.len()));
    }
}

/// 仅允许本地回环地址使用明文 HTTP；远程端点强制 HTTPS（严格解析 authority，拒绝 userinfo `@` 伪装）
pub fn validate_endpoint_url(url: &str) -> Result<(), String> {
    let raw = url.trim();
    if raw.is_empty()
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        || raw.contains('?')
        || raw.contains('#')
    {
        return Err("端点地址为空、包含非法字符，或带有不允许的查询/锚点参数".into());
    }
    let lower = raw.to_ascii_lowercase();
    let (is_http, rest) = if let Some(r) = lower.strip_prefix("https://") {
        (false, r)
    } else if let Some(r) = lower.strip_prefix("http://") {
        (true, r)
    } else {
        return Err("端点地址必须以 https:// 或本机 http:// 开头".into());
    };
    let authority_end = rest.find(&['/', '?', '#'][..]).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return Err("安全限制：端点地址缺少主机名或包含不允许的凭据/转义字符".into());
    }
    let host = if let Some(after_lb) = authority.strip_prefix('[') {
        let Some(rb) = after_lb.find(']') else {
            return Err("IPv6 端点主机格式不合法".into());
        };
        let port_part = &after_lb[rb + 1..];
        if !port_part.is_empty() {
            let Some(p) = port_part.strip_prefix(':') else {
                return Err("IPv6 端点端口格式不合法".into());
            };
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err("端点端口不合法".into());
            }
        }
        format!("[{}]", &after_lb[..rb])
    } else if let Some((h, p)) = authority.split_once(':') {
        if h.is_empty() || p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return Err("端点主机或端口格式不合法".into());
        }
        h.to_string()
    } else {
        authority.to_string()
    };
    if !is_http {
        return Ok(());
    }
    if matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]") {
        return Ok(());
    }
    Err("安全限制：非本机地址必须使用 https:// 加密连接，避免凭据与路径摘要明文传输".into())
}

/// 校验路径是否在受保护的个人库或系统根目录下（exact_or_under=true 时拒绝整个子树）
pub fn is_protected_root_or_library(raw_clean: &str, deny_descendants_of_user_libs: bool) -> bool {
    let p = raw_clean.trim_end_matches('\\').to_lowercase();
    let parts: Vec<&str> = p.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() < 4 {
        return true;
    }
    const DENY_EXACT: &[&str] = &[
        "\\desktop",
        "\\documents",
        "\\downloads",
        "\\pictures",
        "\\videos",
        "\\music",
        "\\onedrive",
        "\\appdata",
        "\\appdata\\local",
        "\\appdata\\roaming",
        "\\appdata\\locallow",
        "\\program files",
        "\\program files (x86)",
        "\\programdata",
        "\\windows",
        "\\users",
        "\\contacts",
        "\\favorites",
        "\\saved games",
    ];
    if DENY_EXACT.iter().any(|t| p.ends_with(t)) {
        return true;
    }
    if deny_descendants_of_user_libs {
        let user_base = std::env::var("USERPROFILE")
            .unwrap_or_else(|_| r"C:\Users".into())
            .trim_end_matches('\\')
            .to_lowercase();
        if path_has_component_prefix(&p, &user_base) {
            const PERSONAL_SUBS: &[&str] = &[
                "desktop",
                "documents",
                "downloads",
                "pictures",
                "videos",
                "music",
                "onedrive",
                ".ssh",
                ".gnupg",
                ".aws",
            ];
            for sub in PERSONAL_SUBS {
                let full = format!("{}\\{}", user_base, sub);
                if path_has_component_prefix(&p, &full) {
                    return true;
                }
            }
        }
        // 也按通用 \users\<name>\<lib> 拦截
        if parts.len() >= 4 && parts[1] == "users" {
            if matches!(
                parts[3],
                "desktop" | "documents" | "downloads" | "pictures" | "videos" | "music" | "onedrive" | ".ssh" | ".gnupg"
            ) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_url_rejects_userinfo_and_non_loopback_http() {
        assert!(validate_endpoint_url("http://127.0.0.1:8080/v1").is_ok());
        assert!(validate_endpoint_url("http://localhost:11434/v1").is_ok());
        assert!(validate_endpoint_url("http://[::1]:8080/v1").is_ok());
        assert!(validate_endpoint_url("https://api.openai.com/v1").is_ok());
        assert!(validate_endpoint_url("http://localhost@evil.com/v1").is_err());
        assert!(validate_endpoint_url("http://127.0.0.1:8080@evil.com/v1").is_err());
        assert!(validate_endpoint_url("http://localhost.evil.com/v1").is_err());
        assert!(validate_endpoint_url("http://192.168.1.2/v1").is_err());
        assert!(validate_endpoint_url("https://user:pass@api.example.com/v1").is_err());
        assert!(validate_endpoint_url("https://api.example.com/v1?foo=bar").is_err());
        assert!(validate_endpoint_url("https://api.example.com/v1#frag").is_err());
    }
}
