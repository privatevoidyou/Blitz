//! 内存加速、后台进程与存活端口管理：
//! - 覆盖三类真实占用：前台与托盘应用、所有非系统后台进程分组、全部本机 TCP 监听端口与本地服务
//! - 原生读取 Windows PE FileDescription 与 .exe 真实图标（内存缓存）
//! - 严格保护 PID ≤ 4、自身及 WebView2 子进程、Windows 系统目录、关键进程、其他会话与用户白名单
//! - 终止任何进程/子进程/端口前严格校验创建时间（created_100ns），防 PID 复用误杀
//! - 带可见窗口程序先发 WM_CLOSE 并等待最多 5 秒，出现保存提示则完整保留整组程序

use crate::model::{
    BoostReport, BoosterConfig, BoosterGroup, BoosterSnapshot, ListeningPort, MemStatus,
};
use crate::util::{atomic_write_bytes, fmt_size};
use crate::win;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, LUID, RECT, WPARAM};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, IsProcessCritical, OpenProcess,
    OpenProcessToken, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SystemParametersInfoW, GWL_EXSTYLE,
    GW_OWNER, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WM_CLOSE, WS_EX_TOOLWINDOW,
};

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const GRACEFUL_WAIT: Duration = Duration::from_secs(5);
const GRACEFUL_POLL: Duration = Duration::from_millis(120);
const MAX_CACHE_ENTRIES: usize = 300;

/// 始终受保护的系统 / 安全 / 音频 / 驱动 / 输入法 / 桌面壳核心进程名（小写，不含 .exe）
const PROTECTED_STEMS: &[&str] = &[
    // Windows 内核与会话基础
    "system",
    "idle",
    "registry",
    "memory compression",
    "secure system",
    "csrss",
    "wininit",
    "winlogon",
    "services",
    "lsass",
    "lsaiso",
    "smss",
    "svchost",
    "dwm",
    "explorer",
    "fontdrvhost",
    "sihost",
    "conhost",
    "dllhost",
    "runtimebroker",
    "taskhostw",
    "startmenuexperiencehost",
    "shellexperiencehost",
    "searchhost",
    "searchapp",
    "searchindexer",
    "logonui",
    "userinit",
    "spoolsv",
    "wmiprvse",
    "wudfhost",
    "wudfcompanionhost",
    "lockapp",
    "applicationframehost",
    "systemsettingsbroker",
    "smartscreen",
    "dashost",
    "sppsvc",
    "winstore.app",
    "widgets",
    "widgetservice",
    "phoneexperiencehost",
    "crossdeviceservice",
    "useroobebroker",
    "backgroundtaskhost",
    "shellhost",
    "chxsmartscreen",
    "werfault",
    "werfaultsecure",
    "taskmgr",
    "regedit",
    "mmc",
    "msiexec",
    "tiworker",
    "trustedinstaller",
    "snippingtool",
    "screensketch",
    "pickerhost",
    "credentialuibroker",
    "consent",
    "wlanext",
    "gamebar",
    "gamebarftserver",
    // 系统安全防护与常见安全软件
    "msmpeng",
    "nissrv",
    "securityhealthservice",
    "securityhealthsystray",
    "mpdefendercoreservice",
    "sysdiag",
    "usysdiag",
    "hipsdaemon",
    "hipstray",
    "wsctrl",
    "hrfw",
    "avp",
    "ekrn",
    "egui",
    "bdagent",
    "zhudongfangyu",
    "360tray",
    "360sd",
    // 音频 / 声卡 / 蓝牙音频 / DSP 驱动服务与托盘助手（绝不可杀或降级）
    "audiodg",
    "rtkauduservice64",
    "rtkauduservice",
    "ravcpl64",
    "ravbg64",
    "rtkngui64",
    "realtekaudio",
    "intelaudioservice",
    "dtsapo4service",
    "dtsaudio",
    "dolbydax2trayicon",
    "dolbydax3trayicon",
    "dolbyaccess",
    "dax3api",
    "nahimicsvc32",
    "nahimicsvc64",
    "nahimic3",
    "wavessvc64",
    "wavesmaxxaudio",
    "maxxaudio",
    "fmapp",
    "hpaudioanalytics",
    "hpaudioswitch",
    "bthudtask",
    "bttray",
    "btstackserver",
    // 显卡 / 触控板 / 硬件热键驱动组件
    "nvcontainer",
    "nvdisplay.container",
    "igcctray",
    "igcc",
    "igfxem",
    "igfxhk",
    "igfxtray",
    "radeonsoftware",
    "amdrsserv",
    "cncmd",
    "syntpenh",
    "syntphelper",
    "etdctrl",
    "etdservice",
    "hidmonitor",
    "hpsystemeventutility",
    "hpsystemeventutilityhost",
    "hpcommrecovery",
    "fnhotkeyutility",
    // 系统与常用输入法（误杀会导致全系统无法打字）
    "ctfmon",
    "chsime",
    "textinputhost",
    "inputapp",
    "tabtip",
    "sogoucloud",
    "sgtool",
    "sgsmartassistant",
    "weaselserver",
    // 自身
    "cleaner",
    "cleara",
];

/// 受保护的输入法 / 音频 / 硬件驱动进程名前缀（小写，不含 .exe）
const PROTECTED_STEM_PREFIXES: &[&str] = &[
    "msime",
    "sogouime",
    "baiduime",
    "qqpy",
    "wetype",
    "wechataime",
    "iflyime",
    "rtkaudu",
    "dtsapo",
    "dolbydax",
    "nahimic",
    "wavessvc",
];

/// 受保护的 Windows 内置能力与硬件驱动安装路径片段（小写，反斜杠归一化）
const PROTECTED_PATH_HINTS: &[&str] = &[
    r"\program files\windowsapps\microsoft.",
    r"\program files\windowsapps\realtek",
    r"\program files\windowsapps\dolby",
    r"\program files\windowsapps\dts",
    r"\program files\windowsapps\waves",
    r"\program files\windowsapps\nahimic",
    r"\program files\windowsapps\appup.intel",
    r"\program files\windowsapps\nvidiacorp",
    r"\program files\windowsapps\advancedmicrodevices",
    r"\program files\windowsapps\synaptics",
    r"\program files\windowsapps\elan",
    r"\program files\windowsapps\ad2f1837.hpsystemeventutility",
    r"\program files\windowsapps\ad2f1837.hpaudiocontrol",
    r"\program files\realtek\",
    r"\program files (x86)\realtek\",
    r"\program files\intel\",
    r"\program files\nvidia corporation\",
    r"\program files\amd\",
    r"\program files\synaptics\",
    r"\program files\elantech\",
    r"\program files\dolby\",
    r"\program files\dts\",
    r"\program files\waves\",
    r"\program files\nahimic\",
];

/// 常见音视频播放与录屏程序名（整理后台内存时免打扰，防止播放卡顿或断音；用户仍可在应用列表主动勾选关闭）
const MEDIA_TRIM_EXEMPT_STEMS: &[&str] = &[
    "kugou",
    "cloudmusic",
    "qqmusic",
    "spotify",
    "kwmusic",
    "foobar2000",
    "potplayermini64",
    "potplayermini",
    "vlc",
    "mpv",
    "aimp",
    "musicbee",
    "applemusic",
    "itunes",
    "obs64",
    "obs32",
];

#[link(name = "kernel32")]
extern "system" {
    fn ProcessIdToSessionId(dw_process_id: u32, p_session_id: *mut u32) -> i32;
}

#[link(name = "ntdll")]
extern "system" {
    fn NtSetSystemInformation(class: i32, info: *const c_void, length: u32) -> i32;
}

#[link(name = "iphlpapi")]
extern "system" {
    fn GetExtendedTcpTable(
        p_tcp_table: *mut c_void,
        pdw_size: *mut u32,
        b_order: i32,
        ul_af: u32,
        table_class: u32,
        reserved: u32,
    ) -> u32;
}

#[link(name = "version")]
extern "system" {
    fn GetFileVersionInfoSizeW(lptstr_filename: *const u16, lpdw_handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(
        lptstr_filename: *const u16,
        dw_handle: u32,
        dw_len: u32,
        lp_data: *mut c_void,
    ) -> i32;
    fn VerQueryValueW(
        p_block: *const c_void,
        lp_sub_block: *const u16,
        lplp_buffer: *mut *const c_void,
        pu_len: *mut u32,
    ) -> i32;
}

#[repr(C)]
struct ShFileInfoW {
    h_icon: *mut c_void,
    i_icon: i32,
    dw_attributes: u32,
    sz_display_name: [u16; 260],
    sz_type_name: [u16; 80],
}

#[repr(C)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    bmi_header: BitmapInfoHeader,
    bmi_colors: [u32; 1],
}

#[link(name = "shell32")]
extern "system" {
    fn SHGetFileInfoW(
        psz_path: *const u16,
        dw_file_attributes: u32,
        psfi: *mut ShFileInfoW,
        cb_file_info: u32,
        u_flags: u32,
    ) -> usize;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WinPoint {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MonitorInfo {
    cb_size: u32,
    rc_monitor: RECT,
    rc_work: RECT,
    dw_flags: u32,
}

#[link(name = "user32")]
extern "system" {
    fn DrawIconEx(
        hdc: *mut c_void,
        x_left: i32,
        y_top: i32,
        h_icon: *mut c_void,
        cx_width: i32,
        cy_width: i32,
        istep_if_ani_cur: u32,
        hbr_flicker_free_draw: *mut c_void,
        di_flags: u32,
    ) -> i32;
    fn DestroyIcon(h_icon: *mut c_void) -> i32;
    fn MonitorFromPoint(pt: WinPoint, dw_flags: u32) -> *mut c_void;
    fn GetMonitorInfoW(h_monitor: *mut c_void, lpmi: *mut MonitorInfo) -> i32;
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmGetWindowAttribute(
        hwnd: *mut c_void,
        dw_attribute: u32,
        pv_attribute: *mut c_void,
        cb_attribute: u32,
    ) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn DeleteDC(hdc: *mut c_void) -> i32;
    fn CreateDIBSection(
        hdc: *mut c_void,
        pbmi: *const BitmapInfo,
        usage: u32,
        ppv_bits: *mut *mut c_void,
        h_section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, h: *mut c_void) -> *mut c_void;
    fn DeleteObject(ho: *mut c_void) -> i32;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MibTcpRowOwnerPid {
    dw_state: u32,
    dw_local_addr: u32,
    dw_local_port: u32,
    dw_remote_addr: u32,
    dw_remote_port: u32,
    dw_owning_pid: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MibTcp6RowOwnerPid {
    uc_local_addr: [u8; 16],
    dw_local_scope_id: u32,
    dw_local_port: u32,
    uc_remote_addr: [u8; 16],
    dw_remote_scope_id: u32,
    dw_remote_port: u32,
    dw_state: u32,
    dw_owning_pid: u32,
}

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[derive(Clone, Debug)]
struct ProcInfo {
    pid: u32,
    ppid: u32,
    exe_name: String,
    path: Option<String>,
    session: Option<u32>,
    created_100ns: Option<u64>,
    private_bytes: u64,
    working_set: u64,
    critical: bool,
}

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn exe_stem(name: &str) -> String {
    let low = name.trim().to_ascii_lowercase();
    low.strip_suffix(".exe").unwrap_or(&low).to_string()
}

fn short_app_label(exe_name: &str) -> String {
    let s = exe_stem(exe_name);
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
        None => exe_name.to_string(),
    }
}

fn filetime_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

// ======================= 缓存：PE 文件描述与原生 .exe 图标 =======================

fn desc_cache() -> &'static Mutex<HashMap<String, Option<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn icon_cache() -> &'static Mutex<HashMap<String, String>> {
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn query_ver_string(data: &[u8], sub: &str) -> Option<String> {
    let sub_w = wide_z(sub);
    let mut ptr: *const c_void = std::ptr::null();
    let mut len: u32 = 0;
    let ok = unsafe { VerQueryValueW(data.as_ptr() as *const c_void, sub_w.as_ptr(), &mut ptr, &mut len) };
    if ok == 0 || ptr.is_null() || len <= 1 {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr as *const u16, len as usize) };
    let nul = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    let text = String::from_utf16_lossy(&slice[..nul]).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn read_pe_display_name(path: &str) -> Option<String> {
    let w = wide_z(path);
    let mut handle = 0u32;
    let sz = unsafe { GetFileVersionInfoSizeW(w.as_ptr(), &mut handle) };
    if sz == 0 || sz > 2 * 1024 * 1024 {
        return None;
    }
    let mut data = vec![0u8; sz as usize];
    if unsafe { GetFileVersionInfoW(w.as_ptr(), handle, sz, data.as_mut_ptr() as *mut c_void) } == 0 {
        return None;
    }
    let mut langs: Vec<(u16, u16)> = Vec::new();
    let trans_w = wide_z(r"\VarFileInfo\Translation");
    let mut t_ptr: *const c_void = std::ptr::null();
    let mut t_len: u32 = 0;
    if unsafe { VerQueryValueW(data.as_ptr() as *const c_void, trans_w.as_ptr(), &mut t_ptr, &mut t_len) } != 0
        && !t_ptr.is_null()
        && t_len >= 4
    {
        let words = unsafe { std::slice::from_raw_parts(t_ptr as *const u16, (t_len / 2) as usize) };
        for pair in words.chunks_exact(2).take(4) {
            langs.push((pair[0], pair[1]));
        }
    }
    langs.push((0x0804, 0x04B0));
    langs.push((0x0409, 0x04B0));

    for (lang, cp) in langs {
        for field in ["FileDescription", "ProductName"] {
            let q = format!(r"\StringFileInfo\{:04x}{:04x}\{}", lang, cp, field);
            if let Some(val) = query_ver_string(&data, &q) {
                let low = val.to_ascii_lowercase();
                if !matches!(low.as_str(), "application" | "electron" | "host process") {
                    return Some(val);
                }
            }
        }
    }
    None
}

fn friendly_app_name(path: Option<&str>, exe_name: &str) -> String {
    if let Some(p) = path {
        let key = p.replace('/', "\\").to_ascii_lowercase();
        if let Ok(map) = desc_cache().lock() {
            if let Some(cached) = map.get(&key) {
                return cached.clone().unwrap_or_else(|| short_app_label(exe_name));
            }
        }
        let fetched = read_pe_display_name(p);
        if let Ok(mut map) = desc_cache().lock() {
            if map.len() >= MAX_CACHE_ENTRIES {
                map.clear();
            }
            map.insert(key, fetched.clone());
        }
        if let Some(name) = fetched {
            return name;
        }
    }
    short_app_label(exe_name)
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(tag);
    out.extend_from_slice(payload);
    let crc = crc32_ieee(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// 零外部依赖的 32 位 RGBA 无损 PNG 编码（用于 32x32 图标缓存）
fn encode_rgba_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = (w as usize) * 4;
    let mut raw = Vec::with_capacity((stride + 1) * (h as usize));
    for y in 0..h as usize {
        raw.push(0u8); // filter type None
        let row_start = y * stride;
        raw.extend_from_slice(&rgba[row_start..row_start + stride]);
    }
    let mut zlib = Vec::with_capacity(raw.len() + 16);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut pos = 0usize;
    while pos < raw.len() {
        let chunk_len = (raw.len() - pos).min(65535);
        let is_last = pos + chunk_len >= raw.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len16 = chunk_len as u16;
        zlib.extend_from_slice(&len16.to_le_bytes());
        zlib.extend_from_slice(&(!len16).to_le_bytes());
        zlib.extend_from_slice(&raw[pos..pos + chunk_len]);
        pos += chunk_len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&w.to_be_bytes());
    ihdr[4..8].copy_from_slice(&h.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // RGBA
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn encode_base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((bytes.len() + 2) / 3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { T[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn render_icon_dib(hicon: *mut c_void, size: i32, fill_byte: u8) -> Option<Vec<u8>> {
    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;
    const DI_NORMAL: u32 = 0x0003;

    let hdc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
    if hdc.is_null() {
        return None;
    }
    let bmi = BitmapInfo {
        bmi_header: BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: size,
            bi_height: -size, // top-down
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: BI_RGB,
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        },
        bmi_colors: [0],
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let hbm = unsafe {
        CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0)
    };
    if hbm.is_null() || bits.is_null() {
        unsafe {
            if !hbm.is_null() {
                DeleteObject(hbm);
            }
            DeleteDC(hdc);
        }
        return None;
    }
    let old = unsafe { SelectObject(hdc, hbm) };
    let byte_len = (size as usize) * (size as usize) * 4;
    let buf = unsafe { std::slice::from_raw_parts_mut(bits as *mut u8, byte_len) };
    buf.fill(fill_byte);
    let ok = unsafe { DrawIconEx(hdc, 0, 0, hicon, size, size, 0, std::ptr::null_mut(), DI_NORMAL) };
    let out = if ok != 0 { Some(buf.to_vec()) } else { None };
    unsafe {
        SelectObject(hdc, old);
        DeleteObject(hbm);
        DeleteDC(hdc);
    }
    out
}

fn extract_exe_icon_data_url(path: &str) -> String {
    const SHGFI_ICON: u32 = 0x0000_0100;
    const SHGFI_LARGEICON: u32 = 0x0000_0000;
    const SIZE: i32 = 32;

    let key = path.replace('/', "\\").to_ascii_lowercase();
    if let Ok(map) = icon_cache().lock() {
        if let Some(cached) = map.get(&key) {
            return cached.clone();
        }
    }

    let mut result = String::new();
    let w = wide_z(path);
    let mut shfi: ShFileInfoW = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        SHGetFileInfoW(
            w.as_ptr(),
            0,
            &mut shfi,
            std::mem::size_of::<ShFileInfoW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if ok != 0 && !shfi.h_icon.is_null() {
        let hicon = shfi.h_icon;
        if let Some(black) = render_icon_dib(hicon, SIZE, 0x00) {
            let has_alpha = black.chunks_exact(4).any(|p| p[3] != 0);
            let mut rgba = vec![0u8; black.len()];
            if has_alpha {
                // DrawIconEx 32bpp 图标位图直接为 BGRA 排列，转换为标准 RGBA
                for (src, dst) in black.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
                    dst[0] = src[2];
                    dst[1] = src[1];
                    dst[2] = src[0];
                    dst[3] = src[3];
                }
            } else if let Some(white) = render_icon_dib(hicon, SIZE, 0xFF) {
                // 兼容传统无 Alpha 通道的 Win32 掩码图标：对比黑/白底精确还原透明度
                for ((b, wpx), dst) in black
                    .chunks_exact(4)
                    .zip(white.chunks_exact(4))
                    .zip(rgba.chunks_exact_mut(4))
                {
                    let a = 255u8.saturating_sub(wpx[0].saturating_sub(b[0]));
                    dst[0] = b[2];
                    dst[1] = b[1];
                    dst[2] = b[0];
                    dst[3] = a;
                }
            }
            if rgba.chunks_exact(4).any(|p| p[3] > 0) {
                let png = encode_rgba_png(SIZE as u32, SIZE as u32, &rgba);
                result = format!("data:image/png;base64,{}", encode_base64(&png));
            }
        }
        unsafe {
            DestroyIcon(hicon);
        }
    }

    if let Ok(mut map) = icon_cache().lock() {
        if map.len() >= MAX_CACHE_ENTRIES {
            map.clear();
        }
        map.insert(key, result.clone());
    }
    result
}

// ======================= 配置读写与内存/工作区查询 =======================

fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("cleaner")
        .join("booster.json")
}

fn normalize_cfg(mut cfg: BoosterConfig) -> BoosterConfig {
    cfg.checked = cfg
        .checked
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    cfg.whitelist = cfg
        .whitelist
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    cfg
}

pub fn load_config() -> BoosterConfig {
    load_config_at(&config_path())
}

/// 严格读取（fail-closed）：终止进程与释放端口前使用，配置文件损坏或为重解析点时绝不静默丢失白名单
pub fn load_config_strict() -> Result<BoosterConfig, String> {
    load_config_strict_at(&config_path())
}

fn load_config_strict_at(path: &Path) -> Result<BoosterConfig, String> {
    use std::os::windows::fs::MetadataExt;
    if std::fs::symlink_metadata(path)
        .map(|m| (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
        .unwrap_or(false)
    {
        return Err("内存加速配置文件为重解析点，为防止白名单保护失效已中止操作".into());
    }
    match std::fs::read_to_string(path) {
        Ok(txt) => serde_json::from_str::<BoosterConfig>(txt.trim_start_matches('\u{feff}'))
            .map(normalize_cfg)
            .map_err(|e| format!("内存加速配置文件损坏，为保护白名单进程已中止操作：{e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BoosterConfig::default()),
        Err(e) => Err(format!("无法读取内存加速配置文件（已保守中止）：{e}")),
    }
}

fn load_config_at(path: &Path) -> BoosterConfig {
    load_config_strict_at(path).unwrap_or_default()
}

pub fn save_config(cfg: BoosterConfig) -> Result<BoosterConfig, String> {
    save_config_at(&config_path(), cfg)
}

/// 仅更新底部三个开关选项，避免双窗口并发时误覆盖另一窗口刚改的白名单或勾选状态
pub fn patch_options(trim_memory: bool, kill_tree: bool, deep_trim: bool) -> Result<BoosterConfig, String> {
    let mut cfg = load_config();
    cfg.trim_memory = trim_memory;
    cfg.kill_tree = kill_tree;
    cfg.deep_trim = deep_trim;
    save_config(cfg)
}

fn save_config_at(path: &Path, cfg: BoosterConfig) -> Result<BoosterConfig, String> {
    let clean = normalize_cfg(cfg);
    let bytes = serde_json::to_vec_pretty(&clean).map_err(|e| e.to_string())?;
    atomic_write_bytes(path, &bytes)?;
    Ok(clean)
}

fn is_whitelisted(cfg: &BoosterConfig, key: &str, exe_name: &str) -> bool {
    let k_low = key.to_ascii_lowercase();
    let e_low = exe_name.to_ascii_lowercase();
    let stem = exe_stem(exe_name);
    cfg.whitelist.contains(&k_low) || cfg.whitelist.contains(&e_low) || cfg.whitelist.contains(&stem)
}

pub fn update_whitelist(key: &str, add: bool) -> Result<BoosterConfig, String> {
    let norm = key.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return Err("无效的进程标识".into());
    }
    let mut cfg = load_config();
    if add {
        cfg.whitelist.insert(norm.clone());
        cfg.checked.remove(&norm);
    } else {
        cfg.whitelist.remove(&norm);
    }
    save_config(cfg)
}

pub fn set_group_checked(key: &str, checked: bool) -> Result<BoosterConfig, String> {
    let norm = key.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return Err("无效的进程标识".into());
    }
    let mut cfg = load_config();
    if checked {
        if !cfg.whitelist.contains(&norm) {
            cfg.checked.insert(norm);
        }
    } else {
        cfg.checked.remove(&norm);
    }
    save_config(cfg)
}

pub fn mem_status() -> MemStatus {
    let mut ms = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let ok = unsafe { GlobalMemoryStatusEx(&mut ms).is_ok() };
    if !ok || ms.ullTotalPhys == 0 {
        return MemStatus::default();
    }
    let used = ms.ullTotalPhys.saturating_sub(ms.ullAvailPhys);
    MemStatus {
        percent: ms.dwMemoryLoad.min(100),
        total_bytes: ms.ullTotalPhys,
        used_bytes: used,
        avail_bytes: ms.ullAvailPhys,
    }
}

pub fn work_area() -> Option<(i32, i32, i32, i32)> {
    let mut r = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut r as *mut _ as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    };
    if ok && r.right > r.left && r.bottom > r.top {
        Some((r.left, r.top, r.right, r.bottom))
    } else {
        None
    }
}

/// 多显示器感知：根据托盘点击坐标定位所在显示器的工作区（回退至主显示器）
pub fn work_area_for_point(anchor: Option<(i32, i32)>) -> Option<(i32, i32, i32, i32)> {
    const MONITOR_DEFAULTTONEAREST: u32 = 2;
    if let Some((x, y)) = anchor {
        let hmon = unsafe { MonitorFromPoint(WinPoint { x, y }, MONITOR_DEFAULTTONEAREST) };
        if !hmon.is_null() {
            let mut mi = MonitorInfo {
                cb_size: std::mem::size_of::<MonitorInfo>() as u32,
                rc_monitor: RECT::default(),
                rc_work: RECT::default(),
                dw_flags: 0,
            };
            if unsafe { GetMonitorInfoW(hmon, &mut mi) } != 0
                && mi.rc_work.right > mi.rc_work.left
                && mi.rc_work.bottom > mi.rc_work.top
            {
                return Some((mi.rc_work.left, mi.rc_work.top, mi.rc_work.right, mi.rc_work.bottom));
            }
        }
    }
    work_area()
}

// ======================= 进程、窗口与 TCP 监听端口枚举 =======================

fn session_of(pid: u32) -> Option<u32> {
    let mut sid = 0u32;
    let ok = unsafe { ProcessIdToSessionId(pid, &mut sid) != 0 };
    if ok { Some(sid) } else { None }
}

fn query_creation_time(handle: HANDLE) -> Option<u64> {
    let (mut create, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let ok = unsafe { GetProcessTimes(handle, &mut create, &mut exit, &mut kernel, &mut user).is_ok() };
    if ok {
        let t = filetime_u64(create);
        if t > 0 { Some(t) } else { None }
    } else {
        None
    }
}

fn query_image_path(handle: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok()
    };
    if ok && len > 0 {
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    } else {
        None
    }
}

fn query_proc_memory(handle: HANDLE) -> (u64, u64) {
    let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        GetProcessMemoryInfo(
            handle,
            &mut pmc as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
            pmc.cb,
        )
        .is_ok()
    };
    if ok {
        (pmc.PrivateUsage as u64, pmc.WorkingSetSize as u64)
    } else {
        (0, 0)
    }
}

fn query_is_critical(handle: HANDLE) -> bool {
    let mut crit = BOOL(0);
    unsafe { IsProcessCritical(handle, &mut crit).is_err() || crit.as_bool() }
}

fn snapshot_processes() -> Vec<ProcInfo> {
    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => OwnedHandle(h),
        Err(_) => return Vec::new(),
    };
    let mut pe = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut has_row = unsafe { Process32FirstW(snap.0, &mut pe).is_ok() };
    while has_row {
        let pid = pe.th32ProcessID;
        let ppid = pe.th32ParentProcessID;
        let nul = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
        let exe_name = String::from_utf16_lossy(&pe.szExeFile[..nul]);
        let session = session_of(pid);
        let (path, created_100ns, private_bytes, working_set, critical) = if pid <= 4 {
            (None, None, 0, 0, true)
        } else if let Ok(h) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
            let guard = OwnedHandle(h);
            let p = query_image_path(guard.0);
            let ct = query_creation_time(guard.0);
            let (priv_b, ws_b) = query_proc_memory(guard.0);
            let crit = query_is_critical(guard.0);
            (p, ct, priv_b, ws_b, crit)
        } else {
            (None, None, 0, 0, true)
        };
        out.push(ProcInfo {
            pid,
            ppid,
            exe_name,
            path,
            session,
            created_100ns,
            private_bytes,
            working_set,
            critical,
        });
        has_row = unsafe { Process32NextW(snap.0, &mut pe).is_ok() };
    }
    out
}

fn windows_dir_prefix() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!("{}\\", root.trim().trim_end_matches('\\').to_ascii_lowercase())
}

fn protected_reason(
    p: &ProcInfo,
    self_family: &HashSet<u32>,
    my_session: u32,
    win_prefix: &str,
) -> Option<&'static str> {
    if self_family.contains(&p.pid) {
        return Some("Cleara 自身");
    }
    if p.pid <= 4 || p.critical {
        return Some("系统关键进程");
    }
    let stem = exe_stem(&p.exe_name);
    if PROTECTED_STEMS.contains(&stem.as_str())
        || PROTECTED_STEM_PREFIXES.iter().any(|pref| stem.starts_with(pref))
    {
        return Some("系统/驱动/输入法核心组件");
    }
    if p.session != Some(my_session) {
        return Some("系统服务/其他会话");
    }
    let Some(ref path) = p.path else {
        return Some("系统受保护进程");
    };
    let low = path.replace('/', "\\").to_ascii_lowercase();
    if low.is_empty() || low.starts_with(win_prefix) {
        return Some("Windows 系统组件");
    }
    if PROTECTED_PATH_HINTS.iter().any(|hint| low.contains(hint)) {
        return Some("系统默认能力/硬件驱动组件");
    }
    None
}

fn is_protected_core(
    p: &ProcInfo,
    self_family: &HashSet<u32>,
    my_session: u32,
    win_prefix: &str,
) -> bool {
    protected_reason(p, self_family, my_session, win_prefix).is_some()
}

fn collect_self_family(procs: &[ProcInfo], self_pid: u32) -> HashSet<u32> {
    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut children_map: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in procs {
        children_map.entry(p.ppid).or_default().push(p.pid);
    }
    let mut set = HashSet::new();
    let mut q = VecDeque::new();
    set.insert(self_pid);
    q.push_back(self_pid);
    while let Some(cur) = q.pop_front() {
        let cur_ct = by_pid.get(&cur).and_then(|p| p.created_100ns);
        if let Some(kids) = children_map.get(&cur) {
            for &kid in kids {
                if set.contains(&kid) {
                    continue;
                }
                let kid_ct = by_pid.get(&kid).and_then(|p| p.created_100ns);
                if match (cur_ct, kid_ct) {
                    (Some(a), Some(b)) => b >= a,
                    _ => true,
                } {
                    set.insert(kid);
                    q.push_back(kid);
                }
            }
        }
    }
    set
}

fn collect_verified_descendants(
    roots: &[u32],
    procs: &[ProcInfo],
    eligible: &HashSet<u32>,
) -> Vec<u32> {
    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut children_map: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in procs {
        children_map.entry(p.ppid).or_default().push(p.pid);
    }
    let mut visited: HashSet<u32> = roots.iter().copied().collect();
    let mut descendants = Vec::new();
    let mut q: VecDeque<u32> = roots.iter().copied().collect();
    while let Some(cur) = q.pop_front() {
        let Some(parent_ct) = by_pid.get(&cur).and_then(|p| p.created_100ns) else {
            continue;
        };
        if let Some(kids) = children_map.get(&cur) {
            for &kid in kids {
                if visited.contains(&kid) || !eligible.contains(&kid) {
                    continue;
                }
                let Some(kid_ct) = by_pid.get(&kid).and_then(|p| p.created_100ns) else {
                    continue;
                };
                if kid_ct >= parent_ct {
                    visited.insert(kid);
                    descendants.push(kid);
                    q.push_back(kid);
                }
            }
        }
    }
    descendants
}

#[derive(Default)]
struct WinInventory {
    visible: HashMap<u32, Vec<(isize, String, i64)>>,
    tray_hidden: HashMap<u32, Vec<(isize, String)>>,
}

fn is_dwm_cloaked(hwnd: HWND) -> bool {
    const DWMWA_CLOAKED: u32 = 14;
    let mut cloaked: u32 = 0;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd.0 as *mut c_void,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        )
    };
    hr == 0 && cloaked != 0
}

unsafe extern "system" fn enum_win_inventory_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    let is_tool = (ex & WS_EX_TOOLWINDOW.0) != 0;
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return BOOL(1);
    }
    let len = GetWindowTextLengthW(hwnd);
    let title = if len > 0 && len < 512 {
        let mut buf = vec![0u16; (len as usize) + 1];
        let got = GetWindowTextW(hwnd, &mut buf);
        if got > 0 {
            String::from_utf16_lossy(&buf[..got as usize]).trim().to_string()
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    let ctx = &mut *(lparam.0 as *mut WinInventory);
    if IsWindowVisible(hwnd).as_bool() && !is_tool && !title.is_empty() && !is_dwm_cloaked(hwnd) {
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_ok() && rect.right > rect.left && rect.bottom > rect.top
        {
            let area = (rect.right - rect.left) as i64 * (rect.bottom - rect.top) as i64;
            ctx.visible.entry(pid).or_default().push((hwnd.0 as isize, title, area));
            return BOOL(1);
        }
    }

    // 最小化到托盘或隐藏主窗口的 GUI 程序（无 owner 的顶层有标题窗口，避免把系统内部 IME/消息窗口误认作托盘应用）
    if !is_tool && !title.is_empty() {
        let owner = GetWindow(hwnd, GW_OWNER).ok();
        let has_owner = owner.map(|o| !o.0.is_null()).unwrap_or(false);
        let low = title.to_ascii_lowercase();
        let noisy_title = low == "default ime"
            || low == "msctfime ui"
            || low.starts_with("gdi+")
            || low.contains("broadcasteventwindow")
            || low == "d3dproxywindow";
        if !has_owner && !noisy_title {
            ctx.tray_hidden.entry(pid).or_default().push((hwnd.0 as isize, title));
        }
    }
    BOOL(1)
}

fn collect_window_inventory() -> WinInventory {
    let mut inv = WinInventory {
        visible: HashMap::new(),
        tray_hidden: HashMap::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_win_inventory_cb), LPARAM(&mut inv as *mut _ as isize));
    }
    inv
}

fn port_from_network_u32(raw: u32) -> u16 {
    u16::from_be((raw & 0xFFFF) as u16)
}

fn classify_bind_scope(addr: &str) -> &'static str {
    match addr {
        "127.0.0.1" | "::1" => "仅本机",
        "0.0.0.0" | "::" => "全网卡",
        _ => "指定地址",
    }
}

#[derive(Clone, Debug)]
struct RawListener {
    pid: u32,
    port: u16,
    protocol: &'static str,
    local_addr: String,
}

fn fetch_tcp_table(af: u32) -> Option<(Vec<u8>, usize)> {
    const TCP_TABLE_OWNER_PID_LISTENER: u32 = 3;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    let mut size = 0u32;
    let first = unsafe {
        GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            af,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        )
    };
    if (first != ERROR_INSUFFICIENT_BUFFER && first != 0) || size < 4 || size > 16 * 1024 * 1024 {
        return None;
    }
    let mut cap_req = (size as usize).saturating_add(1024);
    for _ in 0..4 {
        if cap_req > 16 * 1024 * 1024 {
            return None;
        }
        let mut buf = vec![0u8; cap_req];
        let mut cap = buf.len() as u32;
        let rc = unsafe {
            GetExtendedTcpTable(
                buf.as_mut_ptr() as *mut c_void,
                &mut cap,
                0,
                af,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if rc == 0 {
            let valid = (cap as usize).min(buf.len());
            return if valid >= 4 { Some((buf, valid)) } else { None };
        }
        if rc == ERROR_INSUFFICIENT_BUFFER {
            cap_req = (cap as usize).max(cap_req.saturating_mul(2)).saturating_add(1024);
            continue;
        }
        return None;
    }
    None
}

fn enum_tcp_listeners() -> Vec<RawListener> {
    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;

    let mut out = Vec::new();

    if let Some((buf, valid_len)) = fetch_tcp_table(AF_INET) {
        let count = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        let row_sz = std::mem::size_of::<MibTcpRowOwnerPid>();
        let max_rows = valid_len.saturating_sub(4) / row_sz;
        for i in 0..count.min(max_rows) {
            let offset = 4 + i * row_sz;
            let row: MibTcpRowOwnerPid = unsafe {
                std::ptr::read_unaligned(buf.as_ptr().add(offset) as *const MibTcpRowOwnerPid)
            };
            let port = port_from_network_u32(row.dw_local_port);
            if port == 0 {
                continue;
            }
            let ip = Ipv4Addr::from(row.dw_local_addr.to_ne_bytes()).to_string();
            out.push(RawListener {
                pid: row.dw_owning_pid,
                port,
                protocol: "TCP",
                local_addr: ip,
            });
        }
    }

    if let Some((buf, valid_len)) = fetch_tcp_table(AF_INET6) {
        let count = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        let row_sz = std::mem::size_of::<MibTcp6RowOwnerPid>();
        let max_rows = valid_len.saturating_sub(4) / row_sz;
        for i in 0..count.min(max_rows) {
            let offset = 4 + i * row_sz;
            let row: MibTcp6RowOwnerPid = unsafe {
                std::ptr::read_unaligned(buf.as_ptr().add(offset) as *const MibTcp6RowOwnerPid)
            };
            let port = port_from_network_u32(row.dw_local_port);
            if port == 0 {
                continue;
            }
            let ip = Ipv6Addr::from(row.uc_local_addr).to_string();
            out.push(RawListener {
                pid: row.dw_owning_pid,
                port,
                protocol: "TCP6",
                local_addr: ip,
            });
        }
    }

    // 同一 PID 同时监听 IPv4 与 IPv6 相同端口时去重；若任一栈绑定全网卡(0.0.0.0/::)，优先展示全网卡暴露面
    let mut by_pair: HashMap<(u32, u16), usize> = HashMap::new();
    let mut deduped: Vec<RawListener> = Vec::with_capacity(out.len());
    for l in out {
        let is_wildcard = l.local_addr == "0.0.0.0" || l.local_addr == "::";
        if let Some(&idx) = by_pair.get(&(l.pid, l.port)) {
            let cur_wild = deduped[idx].local_addr == "0.0.0.0" || deduped[idx].local_addr == "::";
            if is_wildcard && !cur_wild {
                deduped[idx] = l;
            }
        } else {
            by_pair.insert((l.pid, l.port), deduped.len());
            deduped.push(l);
        }
    }
    deduped
}

fn classify_group_kind(has_visible: bool, has_tray_hidden: bool) -> &'static str {
    if has_visible {
        "foreground"
    } else if has_tray_hidden {
        "tray"
    } else {
        "background"
    }
}

pub fn scan_booster() -> BoosterSnapshot {
    let _com = crate::exec::ComStaGuard::enter();
    let cfg = load_config();
    let mem = mem_status();
    let self_pid = std::process::id();
    let my_session = session_of(self_pid).unwrap_or(1);
    let win_prefix = windows_dir_prefix();
    let procs = snapshot_processes();
    let self_family = collect_self_family(&procs, self_pid);
    let inv = collect_window_inventory();
    let raw_listeners = enum_tcp_listeners();

    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut pid_ports: HashMap<u32, Vec<u16>> = HashMap::new();
    for l in &raw_listeners {
        pid_ports.entry(l.pid).or_default().push(l.port);
    }

    let mut eligible_pids = HashSet::new();
    let mut by_key: HashMap<String, Vec<&ProcInfo>> = HashMap::new();

    for p in &procs {
        if is_protected_core(p, &self_family, my_session, &win_prefix) {
            continue;
        }
        let Some(ref path) = p.path else { continue };
        let key = path.replace('/', "\\").to_ascii_lowercase();
        if is_whitelisted(&cfg, &key, &p.exe_name) {
            continue;
        }
        eligible_pids.insert(p.pid);
        by_key.entry(key).or_default().push(p);
    }

    let mut groups = Vec::new();

    for (key, list) in &by_key {
        let mut best_vis_title: Option<(i64, String)> = None;
        let mut best_tray_title: Option<String> = None;
        for p in list {
            if let Some(ws) = inv.visible.get(&p.pid) {
                for (_, t, area) in ws {
                    if best_vis_title
                        .as_ref()
                        .map(|(cur_a, _)| *area > *cur_a)
                        .unwrap_or(true)
                    {
                        best_vis_title = Some((*area, t.clone()));
                    }
                }
            }
            if let Some(ts) = inv.tray_hidden.get(&p.pid) {
                if let Some((_, t)) = ts.first() {
                    if best_tray_title
                        .as_ref()
                        .map(|cur| t.chars().count() > cur.chars().count())
                        .unwrap_or(true)
                    {
                        best_tray_title = Some(t.clone());
                    }
                }
            }
        }
        let kind = classify_group_kind(best_vis_title.is_some(), best_tray_title.is_some());
        let roots: Vec<u32> = list.iter().map(|p| p.pid).collect();
        let descs = if cfg.kill_tree && kind != "background" {
            collect_verified_descendants(&roots, &procs, &eligible_pids)
        } else {
            Vec::new()
        };
        let own_set: HashSet<u32> = roots.iter().copied().collect();
        let own_exe = list[0].exe_name.clone();
        let display_path = list[0].path.clone().unwrap_or_else(|| key.clone());
        let app_name = friendly_app_name(Some(&display_path), &own_exe);
        let window_title = best_vis_title.map(|(_, t)| t).or(best_tray_title).unwrap_or_default();

        let mut child_names: Vec<String> = Vec::new();
        let mut seen_child_low = HashSet::new();
        let mut total_priv: u64 = list.iter().map(|p| p.private_bytes).sum();
        let mut total_ws: u64 = list.iter().map(|p| p.working_set).sum();
        let mut port_set: BTreeSet<u16> = BTreeSet::new();

        for &rpid in &roots {
            if let Some(ps) = pid_ports.get(&rpid) {
                port_set.extend(ps.iter().copied());
            }
        }
        for dpid in &descs {
            if own_set.contains(dpid) {
                continue;
            }
            if let Some(ps) = pid_ports.get(dpid) {
                port_set.extend(ps.iter().copied());
            }
            if let Some(dp) = by_pid.get(dpid) {
                total_priv = total_priv.saturating_add(dp.private_bytes);
                total_ws = total_ws.saturating_add(dp.working_set);
                let low = dp.exe_name.to_ascii_lowercase();
                if low != own_exe.to_ascii_lowercase() && seen_child_low.insert(low) {
                    child_names.push(exe_stem(&dp.exe_name));
                }
            }
        }
        child_names.sort();
        let total_count = roots.len() + descs.len();
        let icon_data = if kind != "background" || total_priv >= 16 * 1024 * 1024 || !port_set.is_empty() {
            extract_exe_icon_data_url(&display_path)
        } else {
            String::new()
        };

        groups.push(BoosterGroup {
            key: key.clone(),
            name: app_name,
            window_title,
            exe_name: own_exe,
            path: display_path,
            kind: kind.into(),
            icon_data,
            process_count: total_count,
            private_bytes: total_priv,
            working_set_bytes: total_ws,
            size_text: fmt_size(total_priv),
            children_names: child_names.into_iter().take(5).collect(),
            ports: port_set.into_iter().take(6).collect(),
            checked: cfg.checked.contains(key),
        });
    }

    groups.sort_by(|a, b| {
        b.private_bytes
            .cmp(&a.private_bytes)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });

    // 汇总全部本机 TCP 监听端口
    let mut ports = Vec::with_capacity(raw_listeners.len());
    for l in raw_listeners {
        let Some(p) = by_pid.get(&l.pid) else { continue };
        let core_reason = protected_reason(p, &self_family, my_session, &win_prefix);
        let p_key = p
            .path
            .as_deref()
            .map(|s| s.replace('/', "\\").to_ascii_lowercase())
            .unwrap_or_default();
        let wl = !p_key.is_empty() && is_whitelisted(&cfg, &p_key, &p.exe_name);
        let (is_prot, prot_reason) = if let Some(r) = core_reason {
            (true, r.to_string())
        } else if wl {
            (true, "白名单保护".to_string())
        } else if p.created_100ns.is_none() {
            (true, "受权限保护".to_string())
        } else {
            (false, String::new())
        };
        let parent_name = by_pid
            .get(&p.ppid)
            .filter(|par| match (par.created_100ns, p.created_100ns) {
                (Some(a), Some(b)) => b >= a,
                _ => false,
            })
            .map(|par| friendly_app_name(par.path.as_deref(), &par.exe_name))
            .unwrap_or_default();
        let display_path = p.path.clone().unwrap_or_default();
        let icon_data = if !display_path.is_empty() {
            extract_exe_icon_data_url(&display_path)
        } else {
            String::new()
        };
        ports.push(ListeningPort {
            pid: l.pid,
            created_100ns: p.created_100ns.map(|v| v.to_string()).unwrap_or_default(),
            port: l.port,
            protocol: l.protocol.into(),
            scope: classify_bind_scope(&l.local_addr).into(),
            local_addr: l.local_addr,
            name: friendly_app_name(p.path.as_deref(), &p.exe_name),
            exe_name: p.exe_name.clone(),
            path: display_path,
            parent_name,
            icon_data,
            private_bytes: p.private_bytes,
            size_text: fmt_size(p.private_bytes),
            protected: is_prot,
            protected_reason: prot_reason,
            whitelisted: wl,
        });
    }
    ports.sort_by(|a, b| {
        a.protected
            .cmp(&b.protected)
            .then_with(|| a.port.cmp(&b.port))
            .then_with(|| a.pid.cmp(&b.pid))
    });

    let active_audio = query_active_audio_pids();
    let trim_exempt = collect_trim_exempt_pids(&procs, &inv, &eligible_pids, &active_audio);
    let app_count = groups.iter().filter(|g| g.kind != "background").count();
    let bg_group_count = groups.iter().filter(|g| g.kind == "background").count();
    let bg_count = procs
        .iter()
        .filter(|p| {
            eligible_pids.contains(&p.pid)
                && !trim_exempt.contains(&p.pid)
                && p.working_set >= 4 * 1024 * 1024
        })
        .count();
    let port_count = ports.len();
    let whitelist: Vec<String> = cfg.whitelist.iter().cloned().collect();

    BoosterSnapshot {
        memory: mem,
        elevated: win::is_elevated(),
        app_count,
        bg_count,
        bg_group_count,
        port_count,
        groups,
        ports,
        whitelist,
        config: cfg,
    }
}

// ======================= 内存瘦身、进程温和关闭与端口释放 =======================

/// 实时探测正在向默认音频输出设备放音的进程 PID（WASAPI IAudioSessionManager2），
/// 防止「整理后台」清空正在播放音乐/视频/语音通话的进程工作集导致断音或声卡驱动异常
fn query_active_audio_pids() -> HashSet<u32> {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        eConsole, eMultimedia, eRender, AudioSessionStateActive, IAudioSessionControl2,
        IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let mut out = HashSet::new();
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    // S_OK (0) / S_FALSE (1) 表示本线程新初始化 COM，退出时释放；RPC_E_CHANGED_MODE 表示已有 STA，直接使用且不反初始化
    let should_uninit = hr.is_ok();
    let _com = ComGuard(should_uninit);

    let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
        (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
    else {
        return out;
    };

    for role in [eConsole, eMultimedia] {
        let Ok(dev) = (unsafe { enumerator.GetDefaultAudioEndpoint(eRender, role) }) else {
            continue;
        };
        let Ok(mgr) = (unsafe { dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else {
            continue;
        };
        let Ok(sess_enum) = (unsafe { mgr.GetSessionEnumerator() }) else {
            continue;
        };
        let Ok(count) = (unsafe { sess_enum.GetCount() }) else {
            continue;
        };
        for i in 0..count {
            let Ok(ctrl) = (unsafe { sess_enum.GetSession(i) }) else {
                continue;
            };
            let Ok(state) = (unsafe { ctrl.GetState() }) else {
                continue;
            };
            if state != AudioSessionStateActive {
                continue;
            }
            if let Ok(c2) = ctrl.cast::<IAudioSessionControl2>() {
                if let Ok(pid) = unsafe { c2.GetProcessId() } {
                    if pid > 4 {
                        out.insert(pid);
                    }
                }
            }
        }
    }
    out
}

/// 计算「整理后台内存」时必须免打扰的 PID 集合：
/// 1) 全部前台/托盘应用组及其同 exe 兄弟与子进程树（如 Chrome 音频/GPU/标签页、微信语音、代理软件等）
/// 2) 正在放音的 WASAPI 音频会话进程及其父进程、同 exe 组与子进程
/// 3) 常见音乐播放器/录屏软件，避免播放卡顿
fn collect_trim_exempt_pids(
    procs: &[ProcInfo],
    inv: &WinInventory,
    eligible_pids: &HashSet<u32>,
    active_audio: &HashSet<u32>,
) -> HashSet<u32> {
    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut by_key: HashMap<String, Vec<u32>> = HashMap::new();
    for p in procs {
        if !eligible_pids.contains(&p.pid) {
            continue;
        }
        if let Some(ref path) = p.path {
            let k = path.replace('/', "\\").to_ascii_lowercase();
            by_key.entry(k).or_default().push(p.pid);
        }
    }

    let mut roots: Vec<u32> = Vec::new();
    let mut exempt = HashSet::new();
    let mut exempt_keys: HashSet<String> = HashSet::new();

    for (k, pids) in &by_key {
        let has_gui = pids
            .iter()
            .any(|pid| inv.visible.contains_key(pid) || inv.tray_hidden.contains_key(pid));
        let is_media = pids
            .first()
            .and_then(|pid| by_pid.get(pid))
            .map(|p| MEDIA_TRIM_EXEMPT_STEMS.contains(&exe_stem(&p.exe_name).as_str()))
            .unwrap_or(false);
        if has_gui || is_media {
            exempt_keys.insert(k.clone());
        }
    }

    for &apid in active_audio {
        exempt.insert(apid);
        roots.push(apid);
        if let Some(p) = by_pid.get(&apid) {
            if let Some(ref path) = p.path {
                exempt_keys.insert(path.replace('/', "\\").to_ascii_lowercase());
            }
            if p.ppid > 4 {
                exempt.insert(p.ppid);
                roots.push(p.ppid);
                if let Some(par) = by_pid.get(&p.ppid) {
                    if let Some(ref path) = par.path {
                        exempt_keys.insert(path.replace('/', "\\").to_ascii_lowercase());
                    }
                }
            }
        }
    }

    for k in &exempt_keys {
        if let Some(pids) = by_key.get(k) {
            for &pid in pids {
                if exempt.insert(pid) {
                    roots.push(pid);
                }
            }
        }
    }

    for desc in collect_verified_descendants(&roots, procs, eligible_pids) {
        exempt.insert(desc);
    }
    exempt
}

fn enable_profile_privilege() -> bool {
    let mut tok = HANDLE::default();
    let opened = unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut tok,
        )
        .is_ok()
    };
    if !opened || tok.is_invalid() {
        return false;
    }
    let _guard = OwnedHandle(tok);
    let name_w = wide_z("SeProfileSingleProcessPrivilege");
    let mut luid = LUID::default();
    if unsafe { LookupPrivilegeValueW(PCWSTR::null(), PCWSTR(name_w.as_ptr()), &mut luid).is_err() } {
        return false;
    }
    let tp = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    unsafe { AdjustTokenPrivileges(tok, false, Some(&tp), 0, None, None).is_ok() }
}

/// 安全温和的深度内存回收：仅释放「低优先级备用缓存页」（MemoryPurgeLowPriorityStandbyList = 5），
/// 绝不调用会瞬间清空全机系统服务/音频驱动工作集的 MemoryEmptyWorkingSets (2) 或引发磁盘阻塞的 FlushModifiedList (3)
fn run_deep_system_trim() -> bool {
    if !win::is_elevated() {
        return false;
    }
    let _ = enable_profile_privilege();
    const SYSTEM_MEMORY_LIST_INFORMATION: i32 = 80;
    const MEMORY_PURGE_LOW_PRIORITY_STANDBY_LIST: i32 = 5;
    let status = unsafe {
        NtSetSystemInformation(
            SYSTEM_MEMORY_LIST_INFORMATION,
            &MEMORY_PURGE_LOW_PRIORITY_STANDBY_LIST as *const i32 as *const c_void,
            4,
        )
    };
    status >= 0
}

fn terminate_verified_pid(pid: u32, expected_created: u64) -> Result<bool, ()> {
    let h = unsafe {
        OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        )
    }
    .map_err(|_| ())?;
    let guard = OwnedHandle(h);
    let Some(actual) = query_creation_time(guard.0) else {
        return Ok(false);
    };
    if actual != expected_created {
        return Ok(false);
    }
    unsafe { TerminateProcess(guard.0, 0).map_err(|_| ())? };
    Ok(true)
}

fn is_pid_alive_same(pid: u32, expected_created: u64) -> bool {
    const STILL_ACTIVE: u32 = 259;
    let Ok(h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let guard = OwnedHandle(h);
    if query_creation_time(guard.0) != Some(expected_created) {
        return false;
    }
    let mut code = 0u32;
    if unsafe { GetExitCodeProcess(guard.0, &mut code).is_ok() } {
        code == STILL_ACTIVE
    } else {
        true
    }
}

/// 温和整理单个闲置进程的工作集（绝不降级其内存优先级，避免后续恢复使用时卡顿）
fn trim_single_process(pid: u32, expected_created: u64, before_ws: u64) -> Option<u64> {
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA;
    let h = unsafe { OpenProcess(access, false, pid) }.ok()?;
    let guard = OwnedHandle(h);
    if query_creation_time(guard.0) != Some(expected_created) {
        return None;
    }
    unsafe {
        if EmptyWorkingSet(guard.0).is_err() {
            return None;
        }
    }
    let (_, after_ws) = query_proc_memory(guard.0);
    Some(before_ws.saturating_sub(after_ws))
}

/// 仅对单个进程组整理工作集内存（不关闭程序，不丢失状态）
pub fn trim_group_memory(key: &str) -> Result<String, String> {
    let target_key = key.trim().to_ascii_lowercase();
    if target_key.is_empty() {
        return Err("无效的程序标识".into());
    }
    let cfg = load_config_strict()?;
    let self_pid = std::process::id();
    let my_session = session_of(self_pid).unwrap_or(1);
    let win_prefix = windows_dir_prefix();
    let procs = snapshot_processes();
    let self_family = collect_self_family(&procs, self_pid);

    let mut trimmed = 0usize;
    let mut saved = 0u64;
    let mut label = String::new();
    for p in &procs {
        if is_protected_core(p, &self_family, my_session, &win_prefix) {
            continue;
        }
        let Some(ref path) = p.path else { continue };
        let k = path.replace('/', "\\").to_ascii_lowercase();
        if k != target_key || is_whitelisted(&cfg, &k, &p.exe_name) {
            continue;
        }
        if label.is_empty() {
            label = friendly_app_name(Some(path), &p.exe_name);
        }
        if let Some(ct) = p.created_100ns {
            if let Some(delta) = trim_single_process(p.pid, ct, p.working_set) {
                trimmed += 1;
                saved = saved.saturating_add(delta);
            }
        }
    }
    if trimmed == 0 {
        return Err("未找到可整理的目标进程（可能已退出或受保护）".into());
    }
    Ok(format!(
        "已整理「{}」（{} 个进程），回收工作集约 {}",
        label,
        trimmed,
        fmt_size(saved)
    ))
}

/// 精确安全释放单个监听端口所属进程（严格校验 PID + 64位十进制 created_100ns + 实时端口监听归属）
pub fn kill_port_process(
    pid: u32,
    expected_created_str: &str,
    expected_port: u16,
    kill_children: bool,
) -> Result<String, String> {
    let expected_created = expected_created_str
        .trim()
        .parse::<u64>()
        .unwrap_or(0);
    if pid <= 4 || expected_created == 0 {
        return Err("该进程受系统保护，禁止结束".into());
    }
    let cfg = load_config_strict()?;
    let self_pid = std::process::id();
    let my_session = session_of(self_pid).unwrap_or(1);
    let win_prefix = windows_dir_prefix();
    let procs = snapshot_processes();
    let self_family = collect_self_family(&procs, self_pid);
    let inv = collect_window_inventory();

    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let Some(target) = by_pid.get(&pid) else {
        return Err("该进程已退出，端口已自动释放".into());
    };
    if target.created_100ns != Some(expected_created) {
        return Err("该进程已更换，为防止误杀已中止操作，请刷新列表".into());
    }
    if expected_port > 0 {
        let listeners = enum_tcp_listeners();
        if !listeners.iter().any(|l| l.pid == pid && l.port == expected_port) {
            return Err(format!("进程 PID {} 已不再监听端口 :{}，无需结束", pid, expected_port));
        }
    }
    if let Some(reason) = protected_reason(target, &self_family, my_session, &win_prefix) {
        return Err(format!("拒绝结束：{}", reason));
    }
    let key = target
        .path
        .as_deref()
        .map(|s| s.replace('/', "\\").to_ascii_lowercase())
        .unwrap_or_default();
    if !key.is_empty() && is_whitelisted(&cfg, &key, &target.exe_name) {
        return Err("该进程已在白名单中，拒绝结束".into());
    }

    let mut eligible = HashSet::new();
    for p in &procs {
        if is_protected_core(p, &self_family, my_session, &win_prefix) {
            continue;
        }
        let pk = p
            .path
            .as_deref()
            .map(|s| s.replace('/', "\\").to_ascii_lowercase())
            .unwrap_or_default();
        if !pk.is_empty() && is_whitelisted(&cfg, &pk, &p.exe_name) {
            continue;
        }
        eligible.insert(p.pid);
    }

    let mut pids = vec![pid];
    if kill_children {
        pids.extend(collect_verified_descendants(&[pid], &procs, &eligible));
    }
    pids.sort_unstable();
    pids.dedup();

    // 先温和发 WM_CLOSE 并等待进程真实退出；不论此前可见还是隐藏，强杀前统一复查可见保存框
    let mut sent_close_vis = false;
    let mut sent_close_hidden = false;
    for &p_id in &pids {
        if let Some(ws) = inv.visible.get(&p_id) {
            for &(hwnd_raw, _, _) in ws {
                let ok = unsafe {
                    PostMessageW(Some(HWND(hwnd_raw as *mut c_void)), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok()
                };
                sent_close_vis |= ok;
            }
        } else if let Some(ts) = inv.tray_hidden.get(&p_id) {
            for &(hwnd_raw, _) in ts {
                let ok = unsafe {
                    PostMessageW(Some(HWND(hwnd_raw as *mut c_void)), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok()
                };
                sent_close_hidden |= ok;
            }
        }
    }
    let pid_cts: Vec<(u32, u64)> = pids
        .iter()
        .filter_map(|&p_id| by_pid.get(&p_id).and_then(|pi| pi.created_100ns).map(|ct| (p_id, ct)))
        .collect();
    if sent_close_vis || sent_close_hidden {
        let start = Instant::now();
        let wait = if sent_close_vis {
            Duration::from_secs(4)
        } else {
            Duration::from_millis(2000)
        };
        while start.elapsed() < wait {
            if !pid_cts.iter().any(|&(p_id, ct)| is_pid_alive_same(p_id, ct)) {
                break;
            }
            std::thread::sleep(GRACEFUL_POLL);
        }
    }
    let final_vis = collect_window_inventory().visible;
    if pids.iter().any(|p_id| final_vis.contains_key(p_id)) {
        return Err("该程序仍有可见窗口停留（可能有未保存内容），已为你完整保留".into());
    }

    let mut closed = 0usize;
    let mut freed = 0u64;
    let mut denied = 0usize;
    for p_id in pids {
        let Some(pi) = by_pid.get(&p_id) else { continue };
        let Some(ct) = pi.created_100ns else { continue };
        if !is_pid_alive_same(p_id, ct) {
            closed += 1;
            freed = freed.saturating_add(pi.private_bytes);
            continue;
        }
        match terminate_verified_pid(p_id, ct) {
            Ok(true) => {
                closed += 1;
                freed = freed.saturating_add(pi.private_bytes);
            }
            Ok(false) => {}
            Err(()) => denied += 1,
        }
    }

    let label = friendly_app_name(target.path.as_deref(), &target.exe_name);
    if closed == 0 {
        if denied > 0 {
            return Err(format!("无法结束「{}」（权限不足，请确认以管理员身份运行）", label));
        }
        return Err(format!("「{}」状态已变化，未执行强制结束，请刷新端口列表", label));
    }
    Ok(format!(
        "已释放端口并结束「{}」（{} 个进程，释放约 {}）",
        label,
        closed,
        fmt_size(freed)
    ))
}

pub fn run_boost(
    selected_keys: Option<Vec<String>>,
    trim_bg: bool,
    kill_tree: bool,
    deep_trim: bool,
) -> BoostReport {
    let before_mem = mem_status();
    let cfg = match load_config_strict() {
        Ok(c) => c,
        Err(err) => {
            return BoostReport {
                closed_groups: 0,
                closed_procs: 0,
                closed_bytes: 0,
                retained_groups: 0,
                trimmed_procs: 0,
                trimmed_bytes: 0,
                deep_trimmed: false,
                denied_count: 0,
                real_avail_gain: 0,
                before_percent: before_mem.percent,
                after_percent: before_mem.percent,
                summary: err,
            };
        }
    };
    let target_keys: BTreeSet<String> = match selected_keys {
        Some(list) => list
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
        None => cfg.checked.clone(),
    };

    let self_pid = std::process::id();
    let my_session = session_of(self_pid).unwrap_or(1);
    let win_prefix = windows_dir_prefix();
    let procs = snapshot_processes();
    let self_family = collect_self_family(&procs, self_pid);
    let inv = collect_window_inventory();

    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut eligible_pids = HashSet::new();
    let mut key_to_pids: HashMap<String, Vec<u32>> = HashMap::new();

    for p in &procs {
        if is_protected_core(p, &self_family, my_session, &win_prefix) {
            continue;
        }
        let Some(ref path) = p.path else { continue };
        let key = path.replace('/', "\\").to_ascii_lowercase();
        if is_whitelisted(&cfg, &key, &p.exe_name) {
            continue;
        }
        eligible_pids.insert(p.pid);
        key_to_pids.entry(key).or_default().push(p.pid);
    }

    struct PendingGroup {
        all_pids: Vec<(u32, u64, u64)>,
        sent_close_vis: bool,
        sent_close_hidden: bool,
    }
    let mut pending: Vec<PendingGroup> = Vec::new();
    let mut selected_pid_set = HashSet::new();

    for key in &target_keys {
        if is_whitelisted(&cfg, key, "") {
            continue;
        }
        let Some(roots) = key_to_pids.get(key) else { continue };
        let has_gui_window = roots
            .iter()
            .any(|pid| inv.visible.contains_key(pid) || inv.tray_hidden.contains_key(pid));
        // 与 scan_booster 严格一致：仅对前台/托盘应用组展开子进程树，避免静默结束未展示的后台子进程
        let descs = if kill_tree && has_gui_window {
            collect_verified_descendants(roots, &procs, &eligible_pids)
        } else {
            Vec::new()
        };
        let mut group_pids: Vec<u32> = roots.clone();
        group_pids.extend(descs);
        group_pids.sort_unstable();
        group_pids.dedup();

        let mut sent_close_vis = false;
        let mut sent_close_hidden = false;
        let mut tuples = Vec::new();
        for pid in group_pids {
            let Some(p) = by_pid.get(&pid) else { continue };
            let Some(ct) = p.created_100ns else { continue };
            selected_pid_set.insert(pid);
            tuples.push((pid, ct, p.private_bytes));
            if let Some(ws) = inv.visible.get(&pid) {
                for &(hwnd_raw, _, _) in ws {
                    let ok = unsafe {
                        PostMessageW(Some(HWND(hwnd_raw as *mut c_void)), WM_CLOSE, WPARAM(0), LPARAM(0))
                            .is_ok()
                    };
                    sent_close_vis |= ok;
                }
            } else if let Some(ts) = inv.tray_hidden.get(&pid) {
                for &(hwnd_raw, _) in ts {
                    let ok = unsafe {
                        PostMessageW(Some(HWND(hwnd_raw as *mut c_void)), WM_CLOSE, WPARAM(0), LPARAM(0))
                            .is_ok()
                    };
                    sent_close_hidden |= ok;
                }
            }
        }
        if !tuples.is_empty() {
            pending.push(PendingGroup {
                all_pids: tuples,
                sent_close_vis,
                sent_close_hidden,
            });
        }
    }

    let any_vis_close = pending.iter().any(|g| g.sent_close_vis);
    let any_hid_close = pending.iter().any(|g| g.sent_close_hidden);
    if any_vis_close || any_hid_close {
        let start = Instant::now();
        let wait_limit = if any_vis_close {
            GRACEFUL_WAIT
        } else {
            Duration::from_millis(1500)
        };
        while start.elapsed() < wait_limit {
            let any_still_alive = pending
                .iter()
                .filter(|g| g.sent_close_vis || g.sent_close_hidden)
                .any(|g| g.all_pids.iter().any(|&(pid, ct, _)| is_pid_alive_same(pid, ct)));
            if !any_still_alive {
                break;
            }
            std::thread::sleep(GRACEFUL_POLL);
        }
    }

    let after_wait_vis = if !pending.is_empty() {
        collect_window_inventory().visible
    } else {
        HashMap::new()
    };
    let mut retained_pids = HashSet::new();
    let mut retained_groups = 0usize;
    let mut closed_groups = 0usize;
    let mut closed_procs = 0usize;
    let mut closed_bytes = 0u64;
    let mut denied_count = 0usize;

    for g in pending {
        // 统一复查任何残留或新弹出的可见窗口（如保存提示框），绝不强杀仍有可见窗口的程序
        let still_has_window = g
            .all_pids
            .iter()
            .any(|(pid, _, _)| after_wait_vis.contains_key(pid));
        if still_has_window {
            retained_groups += 1;
            for (pid, _, _) in g.all_pids {
                retained_pids.insert(pid);
            }
            continue;
        }
        let mut group_freed_any = false;
        for (pid, ct, priv_b) in g.all_pids {
            if !is_pid_alive_same(pid, ct) {
                closed_procs += 1;
                closed_bytes = closed_bytes.saturating_add(priv_b);
                group_freed_any = true;
                continue;
            }
            match terminate_verified_pid(pid, ct) {
                Ok(true) => {
                    closed_procs += 1;
                    closed_bytes = closed_bytes.saturating_add(priv_b);
                    group_freed_any = true;
                }
                Ok(false) => {}
                Err(()) => denied_count += 1,
            }
        }
        if group_freed_any {
            closed_groups += 1;
        }
    }

    let mut trimmed_procs = 0usize;
    let mut trimmed_bytes = 0u64;
    if trim_bg {
        let active_audio = query_active_audio_pids();
        let trim_exempt = collect_trim_exempt_pids(&procs, &inv, &eligible_pids, &active_audio);
        for p in &procs {
            if !eligible_pids.contains(&p.pid)
                || selected_pid_set.contains(&p.pid)
                || retained_pids.contains(&p.pid)
                || trim_exempt.contains(&p.pid)
            {
                continue;
            }
            let Some(ct) = p.created_100ns else { continue };
            if p.working_set < 4 * 1024 * 1024 {
                continue;
            }
            if let Some(saved) = trim_single_process(p.pid, ct, p.working_set) {
                trimmed_procs += 1;
                trimmed_bytes = trimmed_bytes.saturating_add(saved);
            }
        }
    }

    let deep_trimmed = if deep_trim { run_deep_system_trim() } else { false };
    let after_mem = mem_status();
    let real_avail_gain = after_mem.avail_bytes.saturating_sub(before_mem.avail_bytes);

    let mut parts = Vec::new();
    if closed_groups > 0 {
        parts.push(format!(
            "已结束 {} 项（{} 个进程，释放约 {}）",
            closed_groups,
            closed_procs,
            fmt_size(closed_bytes)
        ));
    }
    if retained_groups > 0 {
        parts.push(format!("{} 项仍有窗口停留（可能待保存），已完整保留", retained_groups));
    }
    if trimmed_procs > 0 {
        parts.push(format!(
            "整理 {} 个后台进程，回收约 {}",
            trimmed_procs,
            fmt_size(trimmed_bytes)
        ));
    }
    if deep_trimmed {
        parts.push("已完成深度内存回收".into());
    }
    if denied_count > 0 {
        parts.push(format!("{} 个受权限保护已跳过", denied_count));
    }
    let summary = if parts.is_empty() {
        if real_avail_gain > 0 {
            format!("整理完成，系统可用内存增加 {}", fmt_size(real_avail_gain))
        } else {
            "当前内存状态较清爽，可勾选不需要的应用/后台进程或在「端口」页释放占用服务".into()
        }
    } else {
        parts.join("；")
    };

    BoostReport {
        closed_groups,
        closed_procs,
        closed_bytes,
        retained_groups,
        trimmed_procs,
        trimmed_bytes,
        deep_trimmed,
        denied_count,
        real_avail_gain,
        before_percent: before_mem.percent,
        after_percent: after_mem.percent,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_proc(pid: u32, ppid: u32, exe: &str, path: Option<&str>, created: u64) -> ProcInfo {
        ProcInfo {
            pid,
            ppid,
            exe_name: exe.into(),
            path: path.map(str::to_string),
            session: Some(1),
            created_100ns: Some(created),
            private_bytes: 100 * 1024 * 1024,
            working_set: 80 * 1024 * 1024,
            critical: false,
        }
    }

    #[test]
    fn protected_core_blocks_system_windows_self_and_other_session() {
        let mut self_fam = HashSet::new();
        self_fam.insert(999);
        let wp = r"c:\windows\";
        assert!(is_protected_core(&fake_proc(4, 0, "System", Some(r"C:\app.exe"), 1), &self_fam, 1, wp));
        assert!(is_protected_core(&fake_proc(999, 100, "app.exe", Some(r"C:\app.exe"), 1), &self_fam, 1, wp));
        assert!(is_protected_core(&fake_proc(200, 100, "explorer.exe", Some(r"C:\Other\explorer.exe"), 1), &self_fam, 1, wp));
        assert!(is_protected_core(&fake_proc(201, 100, "tool.exe", Some(r"C:\Windows\System32\tool.exe"), 1), &self_fam, 1, wp));
        assert!(is_protected_core(&fake_proc(202, 100, "denied.exe", None, 1), &self_fam, 1, wp));
        let mut other_sess = fake_proc(203, 100, "user.exe", Some(r"D:\Apps\user.exe"), 1);
        other_sess.session = Some(2);
        assert!(is_protected_core(&other_sess, &self_fam, 1, wp));
        assert!(!is_protected_core(&fake_proc(204, 100, "demo.exe", Some(r"D:\Apps\demo.exe"), 1), &self_fam, 1, wp));

        // 音频驱动、输入法、触控板与 Windows 内置能力必须全程受保护（即使在 Session 1 且位于 C:\Windows 外）
        assert!(is_protected_core(
            &fake_proc(205, 100, "RtkAudUService64.exe", Some(r"C:\Program Files\Realtek\Audio\HDA\RtkAudUService64.exe"), 1),
            &self_fam,
            1,
            wp
        ));
        assert!(is_protected_core(
            &fake_proc(206, 100, "SogouIME.exe", Some(r"D:\IME\SogouIME.exe"), 1),
            &self_fam,
            1,
            wp
        ));
        assert!(is_protected_core(
            &fake_proc(207, 100, "ScreenSketch.exe", Some(r"C:\Program Files\WindowsApps\Microsoft.ScreenSketch_11.0\ScreenSketch.exe"), 1),
            &self_fam,
            1,
            wp
        ));
        assert!(is_protected_core(
            &fake_proc(208, 100, "DtsApo4Service.exe", Some(r"C:\Program Files\DTS\DtsApo4Service.exe"), 1),
            &self_fam,
            1,
            wp
        ));
    }

    #[test]
    fn trim_exempt_protects_foreground_children_and_active_audio() {
        let procs = vec![
            fake_proc(10, 1, "chrome.exe", Some(r"C:\Program Files\Google\Chrome\chrome.exe"), 100),
            fake_proc(11, 10, "chrome.exe", Some(r"C:\Program Files\Google\Chrome\chrome.exe"), 110),
            fake_proc(12, 10, "audio_helper.exe", Some(r"D:\Tools\audio_helper.exe"), 120),
            fake_proc(20, 1, "player.exe", Some(r"D:\Apps\player.exe"), 100),
            fake_proc(30, 1, "idle_bg.exe", Some(r"D:\Apps\idle_bg.exe"), 100),
        ];
        let eligible: HashSet<u32> = [10, 11, 12, 20, 30].into_iter().collect();
        let mut inv = WinInventory::default();
        inv.visible.insert(10, vec![(1, "Chrome".into(), 1000)]);
        let active_audio: HashSet<u32> = [20].into_iter().collect();

        let exempt = collect_trim_exempt_pids(&procs, &inv, &eligible, &active_audio);
        assert!(exempt.contains(&10), "前台主进程免整理");
        assert!(exempt.contains(&11), "前台同 exe 音频/GPU 子进程免整理");
        assert!(exempt.contains(&12), "前台子进程树免整理");
        assert!(exempt.contains(&20), "正在放音的音频会话进程免整理");
        assert!(!exempt.contains(&30), "纯闲置后台进程允许温和整理");
    }

    #[test]
    fn descendants_enforce_creation_time_and_stop_at_ineligible() {
        let procs = vec![
            fake_proc(10, 1, "app.exe", Some(r"D:\app.exe"), 100),
            fake_proc(11, 10, "child_ok.exe", Some(r"D:\child.exe"), 120),
            fake_proc(12, 10, "reused_pid.exe", Some(r"D:\old.exe"), 50),
            fake_proc(13, 10, "whitelisted.exe", Some(r"D:\wl.exe"), 130),
            fake_proc(14, 13, "grandchild_behind_wl.exe", Some(r"D:\gc.exe"), 140),
        ];
        let eligible: HashSet<u32> = [10, 11, 12, 14].into_iter().collect();
        let got = collect_verified_descendants(&[10], &procs, &eligible);
        assert_eq!(got, vec![11]);
    }

    #[test]
    fn booster_config_roundtrip_normalizes_case() {
        let dir = std::env::temp_dir().join(format!("cleaner-boost-cfg-{}", crate::util::random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("booster.json");
        let mut cfg = BoosterConfig::default();
        cfg.checked.insert(r"C:\Apps\Demo.EXE".into());
        cfg.whitelist.insert("WeChat.EXE".into());
        save_config_at(&p, cfg).unwrap();
        let loaded = load_config_at(&p);
        assert!(loaded.checked.contains(r"c:\apps\demo.exe"));
        assert!(loaded.whitelist.contains("wechat.exe"));

        // 损坏的 booster.json 在严格模式下必须报错，绝不能悄悄回退为空白名单
        std::fs::write(&p, b"{ broken json").unwrap();
        assert!(load_config_strict_at(&p).is_err());

        // 64 位 FILETIME 十进制字符串往返不能丢精度（超出 JS Number.MAX_SAFE_INTEGER）
        let ft: u64 = 134_125_768_912_345_671;
        let as_str = ft.to_string();
        assert_eq!(as_str.parse::<u64>().unwrap(), ft);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tcp_port_decode_scope_and_png_encoder_work() {
        // 8080 = 0x1F90 -> network byte order low 16 bits = 0x901F
        assert_eq!(port_from_network_u32(0x0000_901F), 8080);
        assert_eq!(classify_bind_scope("127.0.0.1"), "仅本机");
        assert_eq!(classify_bind_scope("::1"), "仅本机");
        assert_eq!(classify_bind_scope("0.0.0.0"), "全网卡");
        assert_eq!(classify_group_kind(true, true), "foreground");
        assert_eq!(classify_group_kind(false, true), "tray");
        assert_eq!(classify_group_kind(false, false), "background");

        let rgba = vec![255u8; 4 * 4 * 4];
        let png = encode_rgba_png(4, 4, &rgba);
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
        assert_eq!(u32::from_be_bytes([png[16], png[17], png[18], png[19]]), 4);
        assert_eq!(u32::from_be_bytes([png[20], png[21], png[22], png[23]]), 4);
    }
}
