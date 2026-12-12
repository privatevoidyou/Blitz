//! Restart Manager：查出哪些进程占着指定文件
//! 严格按照 Windows SDK 声明 RM_UNIQUE_PROCESS（12 字节：u32 + 两段 u32 FILETIME，避免 u64 8 字节对齐错位）

use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;

#[link(name = "rstrtmgr")]
extern "system" {
    fn RmStartSession(p_session_handle: *mut u32, flags: u32, session_key: *mut u16) -> u32;
    fn RmRegisterResources(
        session: u32,
        n_files: u32,
        filenames: *const *const u16,
        n_apps: u32,
        apps: *const u32,
        n_services: u32,
        services: *const *const u16,
    ) -> u32;
    fn RmGetList(
        session: u32,
        needed: *mut u32,
        count: *mut u32,
        infos: *mut RmProcessInfo,
        reasons: *mut u32,
    ) -> u32;
    fn RmEndSession(session: u32) -> u32;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RmFileTime {
    low_date_time: u32,
    high_date_time: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RmUniqueProcess {
    process_id: u32,
    process_start_time: RmFileTime,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RmProcessInfo {
    process: RmUniqueProcess,
    app_name: [u16; 256],
    service_short_name: [u16; 64],
    application_type: u32,
    app_status: u32,
    ts_session_id: u32,
    restartable: i32,
}

const ERROR_MORE_DATA: u32 = 234;

/// 严格检测占用进程：区分 `Ok(vec![])`（确认无占用）与 `Err(msg)`（检测失败/状态未知，关键操作须保守阻止）
pub fn processes_using_strict(paths: &[String]) -> Result<Vec<String>, String> {
    if paths.is_empty() {
        return Ok(vec![]);
    }
    let mut handle: u32 = 0;
    let mut key = [0u16; 33];
    let rc_start = unsafe { RmStartSession(&mut handle, 0, key.as_mut_ptr()) };
    if rc_start != 0 {
        return Err(format!("Restart Manager 启动会话失败（错误码 {rc_start}）"));
    }

    struct SessionGuard(u32);
    impl Drop for SessionGuard {
        fn drop(&mut self) {
            unsafe {
                RmEndSession(self.0);
            }
        }
    }
    let _guard = SessionGuard(handle);

    let wide: Vec<Vec<u16>> = paths
        .iter()
        .map(|p| OsString::from(p).encode_wide().chain(Some(0)).collect())
        .collect();
    let ptrs: Vec<*const u16> = wide.iter().map(|w| w.as_ptr()).collect();
    let registered = unsafe {
        RmRegisterResources(
            handle,
            ptrs.len() as u32,
            ptrs.as_ptr(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
        )
    };
    if registered != 0 {
        return Err(format!("Restart Manager 注册检测资源失败（错误码 {registered}）"));
    }

    let mut needed: u32 = 0;
    let mut count: u32 = 0;
    let mut reasons: u32 = 0;
    let mut infos: Vec<RmProcessInfo> = Vec::new();

    for _ in 0..4 {
        let ptr = if infos.is_empty() {
            std::ptr::null_mut()
        } else {
            infos.as_mut_ptr()
        };
        let rc = unsafe { RmGetList(handle, &mut needed, &mut count, ptr, &mut reasons) };
        if rc == 0 {
            let mut names = Vec::new();
            for info in infos.iter().take(count as usize) {
                let app = String::from_utf16_lossy(&info.app_name)
                    .trim_end_matches('\0')
                    .trim()
                    .to_string();
                let label = if !app.is_empty() {
                    app
                } else {
                    let svc = String::from_utf16_lossy(&info.service_short_name)
                        .trim_end_matches('\0')
                        .trim()
                        .to_string();
                    if !svc.is_empty() {
                        svc
                    } else {
                        format!("PID {}", info.process.process_id)
                    }
                };
                if !names.contains(&label) {
                    names.push(label);
                }
            }
            return Ok(names);
        }
        if rc == ERROR_MORE_DATA && needed > 0 {
            let cap = (needed as usize).saturating_add(4);
            infos = vec![unsafe { std::mem::zeroed() }; cap];
            count = cap as u32;
            continue;
        }
        return Err(format!("Restart Manager 查询占用列表失败（错误码 {rc}）"));
    }

    Err("Restart Manager 查询占用进程时并发变化过多，状态未知".into())
}

/// 展示用途的宽松封装：失败时明确返回提示文本而非误报“无占用”
pub fn processes_using(paths: &[String]) -> Vec<String> {
    match processes_using_strict(paths) {
        Ok(list) => list,
        Err(e) => vec![format!("占用状态未知（{e}）")],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn rm_struct_abi_matches_windows_sdk() {
        assert_eq!(std::mem::size_of::<RmUniqueProcess>(), 12);
        assert_eq!(std::mem::size_of::<RmProcessInfo>(), 668);
    }

    #[test]
    fn detect_self_lock() {
        let p = std::env::temp_dir().join(format!("cleaner-lock-{}.txt", crate::util::random_token_hex()));
        std::fs::write(&p, b"x").unwrap();
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&p)
            .unwrap();
        let procs = processes_using_strict(&[p.to_string_lossy().to_string()]).unwrap();
        println!("占用进程: {:?}", procs);
        assert!(!procs.is_empty(), "应当检测到占用进程");
        assert!(
            procs.iter().any(|s| {
                let low = s.to_lowercase();
                low.contains("cleara") || low.contains("cleaner") || s.starts_with("PID ")
            }),
            "进程名不应因结构体对齐错位被截断: {:?}",
            procs
        );
        drop(f);
        let _ = std::fs::remove_file(&p);
    }
}
