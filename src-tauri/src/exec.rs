//! 执行引擎：强制逐文件删除（永不递归删目录），执行严格 Windows 路径规范化、
//! 全盘组件边界禁止区校验、祖先重解析点拦截、云端占位符跳过、文件身份二次核验与 Scoped COM 管理。

use crate::util::{
    canonical_key, has_reparse_ancestor_or_self, is_cloud_attr, is_fixed_drive_letter,
    is_in_sync_root, is_whitelisted, object_identity, object_identity_from_handle,
    path_has_component_prefix, validate_local_abs_path, FileIdentity,
};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

const FILE_BASIC_INFO_CLASS: u32 = 0;
const FILE_DISPOSITION_INFO_CLASS: u32 = 4;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const DELETE_ACCESS: u32 = 0x0001_0000;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
const FILE_WRITE_ATTRIBUTES: u32 = 0x0000_0100;

#[repr(C)]
struct FileDispositionInfo {
    delete_file: u8,
}

#[repr(C)]
struct FileBasicInfo {
    creation_time: i64,
    last_access_time: i64,
    last_write_time: i64,
    change_time: i64,
    file_attributes: u32,
    _pad: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn SetFileInformationByHandle(
        handle: *mut std::ffi::c_void,
        file_information_class: u32,
        file_information: *const std::ffi::c_void,
        buffer_size: u32,
    ) -> i32;
}
use windows::core::HSTRING;
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FileOperation, IFileOperation, IFileOperationProgressSink, IShellItem,
    SHCreateItemFromParsingName, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_NOERRORUI, FOF_SILENT,
};

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

#[derive(Default, Debug)]
pub struct DeleteOutcome {
    pub deleted: Vec<String>,
    pub skipped: Vec<crate::model::SkipEntry>,
    pub failed: Vec<(String, String)>,
}

enum DeleteIssue {
    Gone,
    InUse(String),
    NoPermission(String),
    Changed(String),
    Error(String),
}

fn classify_io_error(e: &std::io::Error, fallback: &str) -> DeleteIssue {
    match e.raw_os_error() {
        Some(2) | Some(3) => DeleteIssue::Gone,
        Some(32) | Some(33) => DeleteIssue::InUse("正在被其他程序使用".into()),
        Some(5) | Some(1314) => DeleteIssue::NoPermission("受系统保护或暂无权限".into()),
        _ if e.kind() == std::io::ErrorKind::NotFound => DeleteIssue::Gone,
        _ if e.kind() == std::io::ErrorKind::PermissionDenied => {
            DeleteIssue::NoPermission("受系统保护或暂无权限".into())
        }
        _ => DeleteIssue::Error(format!("{fallback}：{e}")),
    }
}

fn classify_verify_reason(raw: &str, why: String) -> DeleteIssue {
    if let Err(e) = std::fs::symlink_metadata(raw) {
        if matches!(e.raw_os_error(), Some(2) | Some(3)) || e.kind() == std::io::ErrorKind::NotFound {
            return DeleteIssue::Gone;
        }
    }
    if why == "文件已不存在或无法读取" {
        return match std::fs::symlink_metadata(raw) {
            Err(e) => classify_io_error(&e, "无法读取文件"),
            Ok(_) => DeleteIssue::Changed("文件状态刚发生变化，已跳过".into()),
        };
    }
    if why.contains("唯一身份") {
        return match std::fs::symlink_metadata(raw) {
            Err(e) => classify_io_error(&e, "无法核验文件状态"),
            Ok(_) => DeleteIssue::InUse("正在被其他程序使用".into()),
        };
    }
    if why.contains("修改或替换") {
        return DeleteIssue::Changed("清理期间有变动，已自动跳过".into());
    }
    if why.contains("白名单")
        || why.contains("云同步")
        || why.contains("云端占位")
        || why.contains("重解析点")
        || why.contains("符号链接")
    {
        return DeleteIssue::Changed(why);
    }
    DeleteIssue::Error(why)
}

fn record_issue(out: &mut DeleteOutcome, path: String, issue: DeleteIssue) -> bool {
    let (kind, reason) = match issue {
        DeleteIssue::Gone => return false,
        DeleteIssue::InUse(r) => ("in_use", r),
        DeleteIssue::NoPermission(r) => ("no_permission", r),
        DeleteIssue::Changed(r) => ("changed", r),
        DeleteIssue::Error(r) => {
            out.failed.push((path, r));
            return false;
        }
    };
    out.skipped.push(crate::model::SkipEntry {
        path,
        reason,
        kind: kind.into(),
    });
    true
}

/// 系统盘禁止目录（相对盘符根，组件边界匹配）
const SYS_VOLUME_FORBIDDEN: &[&str] = &[
    "windows\\system32",
    "windows\\syswow64",
    "windows\\winsxs",
    "windows\\boot",
    "windows\\system",
    "windows\\installer",
    "windows\\panther",
    "windows\\servicing",
    "windows\\policydefinitions",
    "windows\\assembly",
    "windows\\drivers",
    "windows\\inf",
    "windows\\fonts",
    "windows\\ime",
    "windows\\inputmethod",
    "windows\\speech",
    "windows\\speech_onecore",
    "windows\\media",
    "windows\\globalization",
    "windows\\resources",
    "windows\\systemapps",
    "windows\\systemresources",
    "windows\\immersivecontrolpanel",
    "windows\\microsoft.net",
    "windows\\security",
    "programdata\\package cache",
    "programdata\\microsoft\\windows defender",
    "programdata\\microsoft\\crypto",
    "programdata\\microsoft\\windows\\systemdata",
    "program files\\windowsapps",
    "program files\\windows defender",
];

/// 所有盘符通用的禁止系统目录（组件边界匹配）
const ANY_VOLUME_FORBIDDEN: &[&str] = &[
    "$recycle.bin",
    "system volume information",
    "recovery",
    "efi",
    "boot",
    "msocache",
    "config.msi",
    "perflogs",
];

const FORBIDDEN_FILE: &[&str] = &[
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "dumpstack.log",
    "dumpstack.log.tmp",
    "bootmgr",
    "bootnxt",
    "ntuser.dat",
    "usrclass.dat",
];

fn system_drive_lower() -> String {
    std::env::var("SystemDrive")
        .ok()
        .filter(|s| s.len() == 2 && s.as_bytes()[1] == b':')
        .unwrap_or_else(|| "C:".into())
        .to_lowercase()
}

fn check_clean_forbidden(clean: &str) -> Option<&'static str> {
    let low = clean.trim_end_matches('\\').to_lowercase();
    if low.len() <= 2 {
        return Some("盘符根目录，禁止操作");
    }
    let drive = &low[..2];
    let rel = low.get(3..).unwrap_or("");
    if rel.is_empty() {
        return Some("盘符根目录，禁止操作");
    }

    for seg in ANY_VOLUME_FORBIDDEN {
        if path_has_component_prefix(rel, seg) {
            return Some("磁盘系统关键目录，禁止操作");
        }
    }

    // 跨全盘拦截 Windows 核心子树（保护双系统 / 离线 Windows 分区）
    for seg in SYS_VOLUME_FORBIDDEN {
        if path_has_component_prefix(rel, seg) {
            return Some("Windows 核心目录，禁止操作");
        }
    }

    let sys_drv = system_drive_lower();
    if drive == "c:" || drive == sys_drv {
        if rel == "windows" || rel == "users" || rel == "program files" || rel == "program files (x86)" || rel == "programdata" {
            return Some("系统顶级目录，禁止操作");
        }
    }

    let name = rel.rsplit('\\').next().unwrap_or("");
    if FORBIDDEN_FILE.contains(&name) {
        return Some("系统核心文件，禁止操作");
    }
    None
}

pub fn forbidden_reason(path: &str) -> Option<&'static str> {
    let Ok(clean) = validate_local_abs_path(path) else {
        return Some("路径格式不合法或包含不支持的命名空间/跳转段");
    };
    if let Some(r) = check_clean_forbidden(&clean) {
        return Some(r);
    }
    // 若路径当前存在，同时对其 canonical 真实路径复检（防止 8.3 短名/联接绕过）
    let p = Path::new(&clean);
    if p.exists() {
        let canon = canonical_key(p);
        if canon.len() >= 3 && canon.as_bytes()[1] == b':' && canon.as_bytes()[2] == b'\\' {
            if let Some(r) = check_clean_forbidden(&canon) {
                return Some(r);
            }
        }
    }
    None
}

/// 需要管理员权限才能操作的路径（组件边界匹配）
pub fn needs_admin(path: &str) -> bool {
    let Ok(clean) = validate_local_abs_path(path) else {
        return false;
    };
    let low = clean.trim_end_matches('\\').to_lowercase();
    let drive = &low[..2];
    let sys_drv = system_drive_lower();
    if drive != "c:" && drive != sys_drv {
        return false;
    }
    let rel = low.get(3..).unwrap_or("");
    path_has_component_prefix(rel, "windows")
        || path_has_component_prefix(rel, "program files")
        || path_has_component_prefix(rel, "program files (x86)")
        || path_has_component_prefix(rel, "programdata")
}

/// 删除前对单个普通文件执行全套保守验证（可选比对预览时冻结的 FileIdentity）
pub fn verify_regular_file_for_delete(
    raw: &str,
    whitelist: &[String],
    expected: Option<FileIdentity>,
) -> Result<String, String> {
    let clean = validate_local_abs_path(raw)?;
    let drv_ch = clean.chars().next().unwrap_or(' ');
    if !is_fixed_drive_letter(drv_ch) {
        return Err("目标不在本地固定磁盘上（已拒绝网络映射盘或可移动设备）".into());
    }
    if let Some(reason) = forbidden_reason(&clean) {
        return Err(reason.into());
    }
    let p = Path::new(&clean);
    if is_whitelisted(p, whitelist) {
        return Err("命中用户白名单，已跳过".into());
    }
    if is_in_sync_root(p) {
        return Err("位于云同步目录（OneDrive）内，已保守跳过".into());
    }
    if has_reparse_ancestor_or_self(p) {
        return Err("路径或其上级目录包含符号链接/目录联接，已保守跳过".into());
    }
    let md = std::fs::symlink_metadata(p).map_err(|_| "文件已不存在或无法读取".to_string())?;
    if !md.file_type().is_file() {
        return Err("目标不是普通文件（拒绝递归删除目录）".into());
    }
    if (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err("目标为重解析点，已跳过".into());
    }
    if is_cloud_attr(md.file_attributes()) {
        return Err("目标为云端占位文件，已保守跳过".into());
    }
    if let Some(exp) = expected {
        let cur = object_identity(p).ok_or_else(|| "无法核验文件唯一身份，已保守跳过".to_string())?;
        if cur.volume_serial != exp.volume_serial
            || cur.file_index != exp.file_index
            || cur.size != exp.size
            || cur.mtime_low != exp.mtime_low
            || cur.mtime_high != exp.mtime_high
        {
            return Err("文件在预览确认后发生过修改或替换，已保守跳过".into());
        }
    }
    Ok(clean)
}

pub struct ComStaGuard {
    should_uninit: bool,
}

impl ComStaGuard {
    pub fn enter() -> Result<Self, String> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self { should_uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self { should_uninit: false })
        } else {
            Err(format!("初始化 Windows COM 失败：{hr:?}"))
        }
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// 批量移入回收站（强制逐个核验为普通文件且启用 FOFX_RECYCLEONDELETE，拒绝静默永久删与目录递归）
#[cfg(test)]
pub fn delete_to_recycle_bin_checked(
    targets: &[(String, Option<FileIdentity>)],
    whitelist: &[String],
) -> DeleteOutcome {
    delete_to_recycle_bin_checked_with_progress(targets, whitelist, &mut |_, _, _| {})
}

pub fn delete_to_recycle_bin_checked_with_progress(
    targets: &[(String, Option<FileIdentity>)],
    whitelist: &[String],
    on_step: &mut dyn FnMut(&str, bool, bool),
) -> DeleteOutcome {
    let mut out = DeleteOutcome::default();
    if targets.is_empty() {
        return out;
    }
    let _com = match ComStaGuard::enter() {
        Ok(g) => g,
        Err(e) => {
            out.failed.push(("-".into(), e));
            return out;
        }
    };

    let mut verified: Vec<String> = Vec::new();
    for (raw, exp) in targets {
        match verify_regular_file_for_delete(raw, whitelist, *exp) {
            Ok(clean) => verified.push(clean),
            Err(why) => {
                let skipped = record_issue(&mut out, raw.clone(), classify_verify_reason(raw, why));
                on_step(raw, false, skipped);
            }
        }
    }
    if verified.is_empty() {
        return out;
    }

    // 显式内层作用域，确保 IFileOperation 与 IShellItem 在 ComStaGuard drop 前释放
    let mut queued_paths: Vec<String> = Vec::new();
    {
        let op: IFileOperation = match unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_ALL) } {
            Ok(op) => op,
            Err(e) => {
                out.failed.push(("-".into(), format!("创建文件操作对象失败：{e}")));
                return out;
            }
        };
        let flags = FOF_ALLOWUNDO
            | FOFX_RECYCLEONDELETE
            | FOF_NOCONFIRMATION
            | FOF_NOERRORUI
            | FOF_SILENT;
        if let Err(e) = unsafe { op.SetOperationFlags(flags) } {
            out.failed.push(("-".into(), format!("设置强制回收站标志失败（已中止）：{e}")));
            return out;
        }

        for p in &verified {
            let h = HSTRING::from(p.as_str());
            let parsed: Result<IShellItem, windows::core::Error> =
                unsafe { SHCreateItemFromParsingName(&h, None) };
            match parsed {
                Ok(item) => {
                    let sink: Option<&IFileOperationProgressSink> = None;
                    match unsafe { op.DeleteItem(&item, sink) } {
                        Ok(_) => queued_paths.push(p.clone()),
                        Err(e) => {
                            out.failed.push((p.clone(), format!("加入回收站队列失败：{e}")));
                            on_step(p, false, false);
                        }
                    }
                }
                Err(e) => {
                    out.failed.push((p.clone(), format!("路径无效：{e}")));
                    on_step(p, false, false);
                }
            }
        }

        let mut aborted = false;
        if !queued_paths.is_empty() {
            if let Err(e) = unsafe { op.PerformOperations() } {
                out.failed.push(("-".into(), format!("回收站操作未完全成功（可能回收站已禁用或文件过大）：{e}")));
            }
            aborted = unsafe { op.GetAnyOperationsAborted() }
                .map(|b| b.as_bool())
                .unwrap_or(true);
            if aborted {
                out.failed.push(("-".into(), "系统回收站操作被中止或部分取消".into()));
            }
        }
        drop(op);

        for p in queued_paths {
            match std::fs::symlink_metadata(&p) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && !aborted => {
                    on_step(&p, true, false);
                    out.deleted.push(p);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    on_step(&p, false, false);
                    out.failed.push((p, "回收站操作曾报告中止，请前往回收站人工核实该文件状态".into()));
                }
                Ok(_) => {
                    let skipped = record_issue(
                        &mut out,
                        p.clone(),
                        DeleteIssue::InUse("正在被使用或暂无法移入回收站".into()),
                    );
                    on_step(&p, false, skipped);
                }
                Err(e) => {
                    on_step(&p, false, false);
                    out.failed.push((p, format!("无法确认回收站移除结果（已保守记为失败）：{e}")));
                }
            }
        }
    }
    out
}

fn identity_matches(cur: FileIdentity, exp: FileIdentity) -> bool {
    cur.volume_serial == exp.volume_serial
        && cur.file_index == exp.file_index
        && cur.size == exp.size
        && cur.mtime_low == exp.mtime_low
        && cur.mtime_high == exp.mtime_high
}

/// 零重开句柄级永久删除：以 FILE_FLAG_OPEN_REPARSE_POINT | DELETE 打开句柄，
/// 在该句柄自身上核验 FileIdentity / 非目录 / 非重解析点 / 非云占位，再通过 SetFileInformationByHandle 解除链接。
fn unlink_verified_by_handle(path: &Path, expected: Option<FileIdentity>) -> Result<(), DeleteIssue> {
    let open_handle = |access: u32| {
        std::fs::OpenOptions::new()
            .access_mode(access)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    };
    let (file, can_write_attr) = match open_handle(DELETE_ACCESS | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES) {
        Ok(f) => (f, true),
        Err(_) => (
            open_handle(DELETE_ACCESS | FILE_READ_ATTRIBUTES)
                .map_err(|e| classify_io_error(&e, "无法打开待删文件"))?,
            false,
        ),
    };
    let handle = file.as_raw_handle();
    let cur = object_identity_from_handle(handle)
        .ok_or_else(|| DeleteIssue::Changed("无法核验文件状态，已自动跳过".to_string()))?;
    if (cur.attributes & FILE_ATTRIBUTE_DIRECTORY) != 0 {
        return Err(DeleteIssue::Error("目标为目录，已拒绝删除".into()));
    }
    if (cur.attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(DeleteIssue::Changed("目标为快捷链接/重解析点，已自动跳过".into()));
    }
    if is_cloud_attr(cur.attributes) {
        return Err(DeleteIssue::Changed("目标为云端占位文件，已自动跳过".into()));
    }
    if let Some(exp) = expected {
        if !identity_matches(cur, exp) {
            return Err(DeleteIssue::Changed("清理期间有变动，已自动跳过".into()));
        }
    }
    if (cur.attributes & FILE_ATTRIBUTE_READONLY) != 0 {
        if !can_write_attr {
            return Err(DeleteIssue::NoPermission("文件受只读或权限保护".into()));
        }
        let next_attrs = {
            let a = cur.attributes & !FILE_ATTRIBUTE_READONLY;
            if a == 0 { FILE_ATTRIBUTE_NORMAL } else { a }
        };
        let basic = FileBasicInfo {
            creation_time: 0,
            last_access_time: 0,
            last_write_time: 0,
            change_time: 0,
            file_attributes: next_attrs,
            _pad: 0,
        };
        let ok_attr = unsafe {
            SetFileInformationByHandle(
                handle,
                FILE_BASIC_INFO_CLASS,
                &basic as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<FileBasicInfo>() as u32,
            )
        };
        if ok_attr == 0 {
            return Err(classify_io_error(&std::io::Error::last_os_error(), "清除只读属性失败"));
        }
    }
    let disp = FileDispositionInfo { delete_file: 1 };
    let ok = unsafe {
        SetFileInformationByHandle(
            handle,
            FILE_DISPOSITION_INFO_CLASS,
            &disp as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<FileDispositionInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(classify_io_error(&std::io::Error::last_os_error(), "删除文件失败"));
    }
    Ok(())
}

/// 批量彻底删除（仅通过已核验句柄删除单个普通文件，绝不递归目录，消除校验到删除间路径替换窗口）
#[cfg(test)]
pub fn delete_permanently_checked(
    targets: &[(String, Option<FileIdentity>)],
    whitelist: &[String],
) -> DeleteOutcome {
    delete_permanently_checked_with_progress(targets, whitelist, &mut |_, _, _| {})
}

pub fn delete_permanently_checked_with_progress(
    targets: &[(String, Option<FileIdentity>)],
    whitelist: &[String],
    on_step: &mut dyn FnMut(&str, bool, bool),
) -> DeleteOutcome {
    let mut out = DeleteOutcome::default();
    for (raw, exp) in targets {
        let clean = match verify_regular_file_for_delete(raw, whitelist, *exp) {
            Ok(c) => c,
            Err(why) => {
                let skipped = record_issue(&mut out, raw.clone(), classify_verify_reason(raw, why));
                on_step(raw, false, skipped);
                continue;
            }
        };
        match unlink_verified_by_handle(Path::new(&clean), *exp) {
            Ok(()) => {
                on_step(&clean, true, false);
                out.deleted.push(clean);
            }
            Err(issue) => {
                let skipped = record_issue(&mut out, clean.clone(), issue);
                on_step(&clean, false, skipped);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::random_token_hex;

    #[test]
    fn forbidden_paths_strict_boundaries() {
        assert!(forbidden_reason(r"C:\Windows\System32\ntdll.dll").is_some());
        assert!(forbidden_reason(r"C:\Windows\WinSxS\abc").is_some());
        assert!(forbidden_reason(r"C:\Windows\Panther\unattend.xml").is_some());
        assert!(forbidden_reason(r"C:\Windows\INF\hdxrt.inf").is_some());
        assert!(forbidden_reason(r"C:\Windows\Fonts\segoeui.ttf").is_some());
        assert!(forbidden_reason(r"C:\Windows\IME\imjp\dict.dat").is_some());
        assert!(forbidden_reason(r"C:\Windows\Media\chimes.wav").is_some());
        assert!(forbidden_reason(r"C:\Windows\SystemApps\ShellExperienceHost\app.dll").is_some());
        assert!(forbidden_reason(r"D:\$Recycle.Bin\item").is_some());
        assert!(forbidden_reason(r"E:\System Volume Information\x").is_some());
        assert!(forbidden_reason(r"C:\pagefile.sys").is_some());
        assert!(forbidden_reason(r"\\?\C:\Windows\Temp\a.tmp").is_some());
        assert!(forbidden_reason(r"C:\Temp\..\Windows\System32\a.dll").is_some());
        assert!(forbidden_reason(r"C:\Temp\foo.\a.tmp").is_some());
        assert!(forbidden_reason(r"C:\Windows\System32Backup\note.txt").is_none());
        assert!(forbidden_reason(r"C:\Windows\Temp\a.tmp").is_none());
    }

    #[test]
    fn refuses_directory_deletion() {
        let dir = std::env::temp_dir().join(format!("cleaner-nodir-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let ds = dir.to_string_lossy().to_string();
        let out1 = delete_permanently_checked(&[(ds.clone(), None)], &[]);
        assert!(out1.deleted.is_empty());
        let out2 = delete_to_recycle_bin_checked(&[(ds, None)], &[]);
        assert!(out2.deleted.is_empty());
        assert!(dir.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn permanent_delete_checks_identity() {
        let dir = std::env::temp_dir().join(format!("cleaner-perm-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.txt");
        std::fs::write(&p, b"hello").unwrap();
        let id = object_identity(&p).unwrap();
        // 修改文件内容后应被保守跳过
        std::fs::write(&p, b"hello-modified").unwrap();
        let skip = delete_permanently_checked(&[(p.to_string_lossy().to_string(), Some(id))], &[]);
        assert!(skip.deleted.is_empty());
        assert!(p.is_file());
        // 使用最新身份可正常删除
        let id2 = object_identity(&p).unwrap();
        let out = delete_permanently_checked(&[(p.to_string_lossy().to_string(), Some(id2))], &[]);
        assert_eq!(out.deleted.len(), 1);
        assert!(!p.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recycle_bin_roundtrip() {
        let dir = std::env::temp_dir().join(format!("cleaner-rcy-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut files = Vec::new();
        for i in 0..2 {
            let p = dir.join(format!("f{i}.txt"));
            std::fs::write(&p, b"hello").unwrap();
            let id = object_identity(&p).unwrap();
            files.push((p.to_string_lossy().to_string(), Some(id)));
        }
        let out = delete_to_recycle_bin_checked(&files, &[]);
        assert_eq!(out.deleted.len(), 2, "failed={:?}", out.failed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn locked_file_is_classified_as_in_use_skip_not_error() {
        let dir = std::env::temp_dir().join(format!("cleaner-lockskip-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let locked = dir.join("busy.tmp");
        let missing = dir.join("gone.tmp");
        std::fs::write(&locked, b"busy").unwrap();
        let _guard = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&locked)
            .unwrap();
        let out = delete_permanently_checked(
            &[
                (locked.to_string_lossy().to_string(), None),
                (missing.to_string_lossy().to_string(), None),
            ],
            &[],
        );
        assert!(out.deleted.is_empty());
        assert!(out.failed.is_empty(), "占用与已消失文件不应归为失败：{:?}", out.failed);
        assert_eq!(out.skipped.len(), 1);
        assert_eq!(out.skipped[0].kind, "in_use");
        drop(_guard);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
