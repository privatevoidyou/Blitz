mod agents;
mod booster;
mod chat;
mod diagnose;
mod exec;
mod job;
mod journal;
mod locks;
mod model;
mod mover;
mod organize;
mod scan;
mod settings;
mod util;
mod win;

use model::{
    AgentInfo, AppInfo, BoostReport, BoosterConfig, BoosterSnapshot, ChatMsg, ChatReply,
    ChatStreamEvent, DirMeasure, DiskDiagnoseResult, DiskInfo, DiskTreeResult, DupGroup,
    DupScanResult, ExtractProposalsResult, FrozenJob, JobItem, JobResult, JournalEntry, MemStatus,
    MovePreflight, MoveRecord, OrganizeBatch, OrganizePlan, Plan, ProbeResult, Proposal,
    ScanProgress, ScanResult, Settings, StartupItem, UndoResult,
};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::Emitter;

static TRAY_READY: AtomicBool = AtomicBool::new(false);
static LAST_BOOSTER_SHOW_MS: AtomicU64 = AtomicU64::new(0);
static LAST_BOOSTER_HIDE_MS: AtomicU64 = AtomicU64::new(0);
static BOOSTER_TRIM_BUSY: AtomicBool = AtomicBool::new(false);

fn lock_or_recover<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(
        lp_mutex_attributes: *const std::ffi::c_void,
        b_initial_owner: i32,
        lp_name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn CreateEventW(
        lp_event_attributes: *const std::ffi::c_void,
        b_manual_reset: i32,
        b_initial_state: i32,
        lp_name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn OpenEventW(
        dw_desired_access: u32,
        b_inherit_handle: i32,
        lp_name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn SetEvent(h_event: *mut std::ffi::c_void) -> i32;
    fn WaitForSingleObject(h_handle: *mut std::ffi::c_void, dw_milliseconds: u32) -> u32;
    fn GetLastError() -> u32;
    fn CloseHandle(h_object: *mut std::ffi::c_void) -> i32;
}

struct SingleInstanceGuard {
    mutex_handle: *mut std::ffi::c_void,
    wake_event: *mut std::ffi::c_void,
}
unsafe impl Send for SingleInstanceGuard {}
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.wake_event.is_null() {
                CloseHandle(self.wake_event);
            }
            if !self.mutex_handle.is_null() {
                CloseHandle(self.mutex_handle);
            }
        }
    }
}

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// 单实例守卫：若 Cleaner 已常驻托盘，唤醒已有主窗口并退出重复启动的进程，防双托盘图标与并发写入冲突
fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const EVENT_MODIFY_STATE: u32 = 0x0002;
    let mutex_name = wide_z("Local\\Cleaner_SingleInstance_v1");
    let wake_name = wide_z("Local\\Cleaner_WakeMain_v1");
    let h_mutex = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
    if h_mutex.is_null() {
        return Some(SingleInstanceGuard {
            mutex_handle: std::ptr::null_mut(),
            wake_event: std::ptr::null_mut(),
        });
    }
    let last_err = unsafe { GetLastError() };
    if last_err == ERROR_ALREADY_EXISTS {
        let ev = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, wake_name.as_ptr()) };
        if !ev.is_null() {
            unsafe {
                SetEvent(ev);
                CloseHandle(ev);
            }
        }
        unsafe {
            CloseHandle(h_mutex);
        }
        return None;
    }
    let h_event = unsafe { CreateEventW(std::ptr::null(), 0, 0, wake_name.as_ptr()) };
    Some(SingleInstanceGuard {
        mutex_handle: h_mutex,
        wake_event: h_event,
    })
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn show_main(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn toggle_booster_at(app: &tauri::AppHandle, anchor: Option<(i32, i32)>) {
    use tauri::{Manager, PhysicalPosition};
    let Some(w) = app.get_webview_window("booster") else {
        show_main(app);
        return;
    };
    if w.is_visible().unwrap_or(false) {
        let _ = w.hide();
        LAST_BOOSTER_HIDE_MS.store(now_millis(), Ordering::Relaxed);
        return;
    }
    // 点击托盘图标或悬浮按钮时，mousedown 会先触发 Focused(false) 隐藏弹窗，紧接着 mouseup 再到此处；
    // 360ms 内刚因失焦隐藏的，视作用户主动关闭弹窗，不再立刻弹出闪烁
    if now_millis().saturating_sub(LAST_BOOSTER_HIDE_MS.load(Ordering::Relaxed)) < 360 {
        return;
    }
    let scale = w.scale_factor().unwrap_or(1.0);
    let (pw, ph) = w
        .outer_size()
        .map(|s| (s.width as i32, s.height as i32))
        .unwrap_or(((372.0 * scale) as i32, (548.0 * scale) as i32));
    if let Some((left, top, right, bottom)) = booster::work_area_for_point(anchor) {
        let margin = (10.0 * scale).round() as i32;
        let max_x = (right - pw - margin).max(left + margin);
        let max_y = (bottom - ph - margin).max(top + margin);
        let (x, y) = match anchor {
            Some((ax, ay)) => {
                let cx = (ax - pw / 2).clamp(left + margin, max_x);
                let cy = if ay <= top + (bottom - top) / 3 {
                    top + margin
                } else {
                    max_y
                };
                (cx, cy)
            }
            None => (max_x, max_y),
        };
        let _ = w.set_position(PhysicalPosition::new(x, y));
    }
    LAST_BOOSTER_SHOW_MS.store(now_millis(), Ordering::Relaxed);
    let _ = w.emit("booster-opened", ());
    let _ = w.show();
    let _ = w.set_focus();
}

pub struct AppState {
    pub scan: Mutex<Option<ScanResult>>,
    pub proposals: Mutex<Vec<Proposal>>,
    pub frozen_plans: Mutex<HashMap<String, FrozenJob>>,
    pub dup_groups: Mutex<Vec<DupGroup>>,
    pub organize_plans: Mutex<HashMap<String, OrganizePlan>>,
    pub mutation_lock: Arc<tokio::sync::Mutex<()>>,
}

const MAX_CACHED_PLANS: usize = 8;

const BUSY_ERR: &str = "当前已有另一项磁盘变更操作正在执行，请等待完成后再试";

/// 仅在 debug 调试模式写本地诊断日志，避免正式版向 %TEMP% 持续追加无界日志
#[cfg(debug_assertions)]
pub fn log_line(msg: &str) {
    use std::io::Write;
    let p = std::env::temp_dir().join("cleaner-frontend.log");
    if std::fs::symlink_metadata(&p).is_ok() && util::is_reparse_point(&p) {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let secs = util::now_secs();
        let _ = writeln!(f, "[{}] {}", secs, msg);
    }
}

#[cfg(not(debug_assertions))]
pub fn log_line(_msg: &str) {}

#[tauri::command]
fn frontend_log(msg: String) {
    log_line(&format!("JS {}", msg));
}

#[tauri::command]
fn is_elevated() -> bool {
    win::is_elevated()
}

#[tauri::command]
fn relaunch_as_admin(app: tauri::AppHandle) -> Result<(), String> {
    if win::is_elevated() {
        return Ok(());
    }
    if tauri::is_dev() {
        return Err("开发模式下请以管理员身份启动开发终端；正式打包版启动时会自动申请管理员权限。".into());
    }
    win::relaunch_as_admin()?;
    app.exit(0);
    Ok(())
}

#[tauri::command]
async fn scan_all(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<ScanResult, String> {
    let st = settings::load_strict()?;
    let with_big = st.scan_big_files;
    let whitelist = st.whitelist;
    let custom_rules = st.custom_rules;
    let res = tauri::async_runtime::spawn_blocking(move || {
        scan::run_scan_with_rules(
            &|name, done, total| {
                let _ = app.emit(
                    "scan-progress",
                    ScanProgress {
                        done,
                        total,
                        name: name.to_string(),
                    },
                );
            },
            with_big,
            whitelist,
            custom_rules,
        )
    })
    .await
    .map_err(|e| e.to_string())?;
    *lock_or_recover(&state.scan) = Some(res.clone());
    Ok(res)
}

#[tauri::command]
fn get_last_scan(state: tauri::State<'_, AppState>) -> Option<ScanResult> {
    lock_or_recover(&state.scan).clone()
}

#[tauri::command]
fn list_disks() -> Vec<DiskInfo> {
    win::disks()
}

#[tauri::command]
async fn list_installed_apps() -> Result<Vec<AppInfo>, String> {
    tauri::async_runtime::spawn_blocking(win::installed_apps)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn uninstall_app(
    state: tauri::State<'_, AppState>,
    app_id: String,
) -> Result<String, String> {
    let _guard = state.mutation_lock.try_lock().map_err(|_| BUSY_ERR.to_string())?;
    tauri::async_runtime::spawn_blocking(move || win::launch_uninstaller(&app_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn measure_dir(path: String) -> Result<DirMeasure, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let clean = util::validate_local_abs_path(path.trim())?;
        let p = Path::new(&clean);
        if !p.is_dir() || util::has_reparse_ancestor_or_self(p) {
            return Err(format!("目录不存在或为重解析点：{}", clean));
        }
        let (bytes, files) = util::exact_dir_size(p);
        Ok(DirMeasure {
            path: clean,
            bytes,
            files,
            size_mb: util::to_mb(bytes),
            size_text: util::fmt_size(bytes),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_in_explorer(path: String) -> Result<(), String> {
    win::open_in_explorer(&path)
}

#[tauri::command]
async fn detect_agents() -> Vec<AgentInfo> {
    agents::detect_agents().await
}

#[tauri::command]
async fn probe_endpoint(base_url: String, api_key: String) -> ProbeResult {
    agents::probe(&base_url, &api_key).await
}

#[tauri::command]
fn get_settings() -> Settings {
    settings::load()
}

#[tauri::command]
fn settings_path() -> String {
    settings::config_path()
}

#[tauri::command]
fn save_settings(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    mut s: Settings,
) -> Result<String, String> {
    job::validate_delete_mode(&s.delete_mode)?;
    if !matches!(
        s.mode.as_str(),
        "auto" | "codex" | "claude" | "ollama" | "custom" | "offline"
    ) {
        s.mode = if s.base_url.trim().is_empty() {
            "auto".into()
        } else {
            "custom".into()
        };
    }
    if s.mode == "custom" {
        util::validate_endpoint_url(&s.base_url)?;
    } else if s.mode == "ollama" && !s.base_url.trim().is_empty() {
        util::validate_endpoint_url(&s.base_url)?;
    }
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut cleaned_rules = Vec::new();
    for mut r in s.custom_rules.drain(..) {
        let norm_id = r.id.trim().to_lowercase();
        if norm_id.is_empty() || !seen_ids.insert(norm_id) {
            continue;
        }
        if r.enabled {
            let mut valid_patterns = Vec::new();
            for pat in &r.patterns {
                let checked = scan::validate_custom_pattern(pat)?;
                valid_patterns.push(checked);
            }
            if valid_patterns.is_empty() {
                return Err(format!("自定义规则「{}」至少需要 1 条有效路径", r.name));
            }
            r.patterns = valid_patterns;
        }
        if r.risk != "suggest" {
            r.risk = "caution".into();
        }
        cleaned_rules.push(r);
    }
    s.custom_rules = cleaned_rules;
    settings::save(&s)?;
    let _ = app.emit("theme-changed", &s.theme);
    // 保护配置变更后立即作废尚未执行的预览快照
    lock_or_recover(&state.frozen_plans).clear();
    lock_or_recover(&state.organize_plans).clear();
    Ok(settings::config_path())
}

/// 仅局部更新界面/模型偏好，绝不提交完整 Settings 快照，防止覆盖用户的白名单或自定义规则
#[tauri::command]
fn patch_ui_prefs(
    app: tauri::AppHandle,
    theme: Option<String>,
    model: Option<String>,
    reasoning_effort: Option<String>,
) -> Result<Settings, String> {
    let mut st = settings::load_strict()?;
    let theme_updated = theme.is_some();
    if let Some(t) = theme {
        st.theme = t;
    }
    if let Some(m) = model {
        st.model = m;
    }
    if let Some(e) = reasoning_effort {
        st.reasoning_effort = e;
    }
    settings::save(&st)?;
    if theme_updated {
        let _ = app.emit("theme-changed", &st.theme);
    }
    Ok(st)
}

#[tauri::command]
fn clear_agent_proposals(state: tauri::State<'_, AppState>) {
    lock_or_recover(&state.proposals).clear();
    lock_or_recover(&state.frozen_plans).clear();
}

#[tauri::command]
async fn plan_cleanup(
    state: tauri::State<'_, AppState>,
    items: Vec<JobItem>,
) -> Result<Plan, String> {
    let st = settings::load_strict()?;
    let last_scan = lock_or_recover(&state.scan).clone();
    let proposals = lock_or_recover(&state.proposals).clone();
    let dup_groups = lock_or_recover(&state.dup_groups).clone();

    // 严格核对每条前端入参必须源自后端已颁发的扫描条目、只读顾问建议或查重快照，绝不接受任意未审阅路径
    let mut verified_items: Vec<JobItem> = Vec::new();
    let mut rejected: Vec<(String, String)> = Vec::new();
    for it in items {
        let matched = match it.cat.as_str() {
            "sys" | "app" | "lnk" | "big" => last_scan
                .as_ref()
                .and_then(|sc| {
                    sc.categories
                        .iter()
                        .find(|c| c.id == it.cat)
                        .and_then(|c| c.items.iter().find(|x| x.id == it.id && x.path == it.path && !x.pending))
                })
                .map(|x| JobItem {
                    id: x.id.clone(),
                    name: x.name.clone(),
                    cat: x.cat.clone(),
                    path: x.path.clone(),
                }),
            "agent" => proposals
                .iter()
                .find(|p| p.id == it.id && p.path == it.path)
                .map(|p| JobItem {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    cat: "agent".into(),
                    path: p.path.clone(),
                }),
            "dup" => dup_groups
                .iter()
                .flat_map(|g| g.files.iter())
                .find(|f| f.path.eq_ignore_ascii_case(&it.path))
                .map(|f| JobItem {
                    id: it.id.clone(),
                    name: f.name.clone(),
                    cat: "dup".into(),
                    path: f.path.clone(),
                }),
            _ => Some(it.clone()),
        };
        match matched {
            Some(v) => verified_items.push(v),
            None => rejected.push((it.path, "该条目不在当前后端已审阅的扫描/建议快照中，已拒绝".into())),
        }
    }

    let (mut plan, frozen) = tauri::async_runtime::spawn_blocking(move || {
        job::build_frozen_plan(
            &verified_items,
            &st.delete_mode,
            &st.whitelist,
            &st.custom_rules,
            &dup_groups,
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    plan.blocked.extend(rejected);
    {
        let mut cache = lock_or_recover(&state.frozen_plans);
        let now = util::now_secs();
        cache.retain(|_, v| now.saturating_sub(v.created_at) <= 300);
        if cache.len() >= MAX_CACHED_PLANS {
            if let Some(oldest) = cache.iter().min_by_key(|(_, v)| v.created_at).map(|(k, _)| k.clone()) {
                cache.remove(&oldest);
            }
        }
        cache.insert(frozen.plan_id.clone(), frozen);
    }
    Ok(plan)
}

#[tauri::command]
async fn run_cleanup(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    plan_id: String,
    acknowledged: bool,
) -> Result<JobResult, String> {
    let _guard = state.mutation_lock.try_lock().map_err(|_| BUSY_ERR.to_string())?;
    let mut frozen = lock_or_recover(&state.frozen_plans)
        .remove(&plan_id)
        .ok_or_else(|| "清理计划不存在、已使用或因配置更新而失效，请重新打开确认窗口".to_string())?;
    if frozen.requires_ack && !acknowledged {
        lock_or_recover(&state.frozen_plans).insert(plan_id, frozen);
        return Err("本次清理包含需二次确认的高风险操作，请先勾选确认框".into());
    }
    // 执行前合并最新白名单（fail-closed）
    let latest_wl = settings::load_strict()?.whitelist;
    for w in latest_wl {
        if !frozen.whitelist.contains(&w) {
            frozen.whitelist.push(w);
        }
    }
    let cleaned_agent_ids: HashSet<String> = frozen
        .files
        .iter()
        .filter(|f| f.cat == "agent")
        .map(|f| f.item_id.clone())
        .collect();
    let res = tauri::async_runtime::spawn_blocking(move || {
        job::run_frozen_cleanup_with_progress(frozen, &mut |p| {
            let _ = app.emit("clean-progress", p);
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    if !cleaned_agent_ids.is_empty() && res.error.is_empty() {
        lock_or_recover(&state.proposals).retain(|p| !cleaned_agent_ids.contains(&p.id));
    }
    Ok(res)
}

#[tauri::command]
fn list_journal() -> Vec<JournalEntry> {
    journal::list()
}

#[tauri::command]
fn clear_journal() -> Result<(), String> {
    journal::clear()
}

#[tauri::command]
fn open_recycle_bin() -> Result<(), String> {
    job::open_recycle_bin()
}

#[tauri::command]
fn journal_path() -> String {
    journal::file_path()
}

#[tauri::command]
async fn locks_for_item(id: String, cat: String, path: String) -> Result<Vec<String>, String> {
    let st = settings::load_strict()?;
    tauri::async_runtime::spawn_blocking(move || {
        let files = scan::files_for_item_with_rules(&id, &cat, &path, &st.whitelist, &st.custom_rules);
        let paths: Vec<String> = files
            .iter()
            .take(200)
            .filter_map(|(p, _)| util::strict_path_string(p))
            .collect();
        locks::processes_using(&paths)
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn chat_send(
    state: tauri::State<'_, AppState>,
    messages: Vec<ChatMsg>,
) -> Result<ChatReply, String> {
    let st = settings::load_strict()?;
    let scan = lock_or_recover(&state.scan).clone();
    let reply = chat::chat(messages, &st, scan).await?;
    if let Some(ref sc) = reply.updated_scan {
        *lock_or_recover(&state.scan) = Some(sc.clone());
    }
    if !reply.proposals.is_empty() {
        let mut store = lock_or_recover(&state.proposals);
        for p in &reply.proposals {
            if let Some(existing) = store.iter_mut().find(|x| x.path.eq_ignore_ascii_case(&p.path)) {
                *existing = p.clone();
            } else {
                store.push(p.clone());
            }
        }
    }
    Ok(reply)
}

#[tauri::command]
async fn chat_send_stream(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    request_id: String,
    messages: Vec<ChatMsg>,
) -> Result<ChatReply, String> {
    let st = settings::load_strict()?;
    let scan = lock_or_recover(&state.scan).clone();
    let rid = request_id.clone();
    let reply = chat::chat_stream(messages, &st, scan, move |kind, payload, model| {
        let _ = app.emit(
            "chat-stream",
            ChatStreamEvent {
                request_id: rid.clone(),
                kind: kind.to_string(),
                text: if kind == "delta" { payload.to_string() } else { String::new() },
                tool: if kind == "tool" { payload.to_string() } else { String::new() },
                model: model.to_string(),
            },
        );
    })
    .await?;
    if let Some(ref sc) = reply.updated_scan {
        *lock_or_recover(&state.scan) = Some(sc.clone());
    }
    if !reply.proposals.is_empty() {
        let mut store = lock_or_recover(&state.proposals);
        for p in &reply.proposals {
            if let Some(existing) = store.iter_mut().find(|x| x.path.eq_ignore_ascii_case(&p.path)) {
                *existing = p.clone();
            } else {
                store.push(p.clone());
            }
        }
    }
    Ok(reply)
}

#[tauri::command]
async fn extract_chat_proposals(
    state: tauri::State<'_, AppState>,
    reply_text: String,
) -> Result<ExtractProposalsResult, String> {
    let st = settings::load_strict()?;
    let res = chat::extract_proposals_from_text(&reply_text, &st).await?;
    if !res.proposals.is_empty() {
        let mut store = lock_or_recover(&state.proposals);
        for p in &res.proposals {
            if let Some(existing) = store.iter_mut().find(|x| x.path.eq_ignore_ascii_case(&p.path)) {
                *existing = p.clone();
            } else {
                store.push(p.clone());
            }
        }
    }
    Ok(res)
}

#[tauri::command]
async fn preflight_move(
    app_name: String,
    source_path: String,
    target_drive: String,
) -> Result<MovePreflight, String> {
    let wl = settings::load_strict()?.whitelist;
    tauri::async_runtime::spawn_blocking(move || {
        mover::preflight(&app_name, &source_path, &target_drive, &wl)
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn execute_move(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_name: String,
    source_path: String,
    target_drive: String,
) -> Result<MoveRecord, String> {
    let _guard = state.mutation_lock.try_lock().map_err(|_| BUSY_ERR.to_string())?;
    let wl = settings::load_strict()?.whitelist;
    tauri::async_runtime::spawn_blocking(move || {
        mover::execute(&app_name, &source_path, &target_drive, &wl, &|p| {
            let _ = app.emit("move-progress", p);
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn list_move_records() -> Vec<MoveRecord> {
    mover::list_records()
}

#[tauri::command]
async fn purge_move_backup(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<u64, String> {
    let _guard = state.mutation_lock.try_lock().map_err(|_| BUSY_ERR.to_string())?;
    let wl = settings::load_strict()?.whitelist;
    tauri::async_runtime::spawn_blocking(move || mover::purge_backup(&id, &wl))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn revert_move(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<MoveRecord, String> {
    let _guard = state.mutation_lock.try_lock().map_err(|_| BUSY_ERR.to_string())?;
    let wl = settings::load_strict()?.whitelist;
    tauri::async_runtime::spawn_blocking(move || mover::revert(&id, &wl))
        .await
        .map_err(|e| e.to_string())?
}

// ======================= 智能整理命令 =======================

#[tauri::command]
async fn scan_duplicates(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    roots: Vec<String>,
    min_mb: u64,
) -> Result<DupScanResult, String> {
    let wl = settings::load_strict()?.whitelist;
    let res = tauri::async_runtime::spawn_blocking(move || {
        organize::scan_duplicates(roots, min_mb, &wl, &|p| {
            let _ = app.emit("organize-progress", p);
        })
    })
    .await
    .map_err(|e| e.to_string())?;
    *lock_or_recover(&state.dup_groups) = res.groups.clone();
    Ok(res)
}

#[tauri::command]
fn default_dup_roots() -> Vec<String> {
    organize::default_dup_roots()
}

#[tauri::command]
async fn list_startup_items() -> Result<Vec<StartupItem>, String> {
    tauri::async_runtime::spawn_blocking(organize::list_startup_items)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_startup_enabled(
    state: tauri::State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<StartupItem, String> {
    let _guard = state.mutation_lock.try_lock().map_err(|_| BUSY_ERR.to_string())?;
    tauri::async_runtime::spawn_blocking(move || organize::set_startup_enabled(&id, enabled))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn preview_organize(
    state: tauri::State<'_, AppState>,
    target: String,
    strategy: String,
) -> Result<OrganizePlan, String> {
    let wl = settings::load_strict()?.whitelist;
    let plan = tauri::async_runtime::spawn_blocking(move || {
        organize::preview_organize(&target, &strategy, &wl)
    })
    .await
    .map_err(|e| e.to_string())??;
    {
        let mut cache = lock_or_recover(&state.organize_plans);
        if cache.len() >= MAX_CACHED_PLANS {
            if let Some(first_key) = cache.keys().next().cloned() {
                cache.remove(&first_key);
            }
        }
        cache.insert(plan.plan_id.clone(), plan.clone());
    }
    Ok(plan)
}

#[tauri::command]
async fn apply_organize(
    state: tauri::State<'_, AppState>,
    plan_id: String,
    selected_groups: Vec<String>,
) -> Result<OrganizeBatch, String> {
    let _guard = state.mutation_lock.try_lock().map_err(|_| BUSY_ERR.to_string())?;
    let wl = settings::load_strict()?.whitelist;
    let plan = lock_or_recover(&state.organize_plans)
        .remove(&plan_id)
        .ok_or_else(|| "归档预览不存在、已执行或因配置更新而失效，请先刷新预览".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        organize::apply_frozen_organize(&plan, &selected_groups, &wl)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn list_organize_batches() -> Vec<OrganizeBatch> {
    organize::list_organize_batches()
}

#[tauri::command]
async fn undo_organize(
    state: tauri::State<'_, AppState>,
    batch_id: String,
) -> Result<UndoResult, String> {
    let _guard = state.mutation_lock.try_lock().map_err(|_| BUSY_ERR.to_string())?;
    tauri::async_runtime::spawn_blocking(move || organize::undo_organize(&batch_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn scan_disk_tree(app: tauri::AppHandle, root: String) -> Result<DiskTreeResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        organize::scan_disk_tree(&root, &|p| {
            let _ = app.emit("organize-progress", p);
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn diagnose_c_drive(app: tauri::AppHandle) -> Result<DiskDiagnoseResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        diagnose::run_c_diagnose(&|p| {
            let _ = app.emit("diagnose-progress", p);
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_system_tool(tool_id: String) -> Result<String, String> {
    win::open_system_tool(&tool_id)
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    win::open_http_url(&url)
}

#[tauri::command]
async fn booster_scan() -> Result<BoosterSnapshot, String> {
    tauri::async_runtime::spawn_blocking(booster::scan_booster)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn booster_mem() -> MemStatus {
    booster::mem_status()
}

#[tauri::command]
fn booster_set_checked(app: tauri::AppHandle, key: String, checked: bool) -> Result<BoosterConfig, String> {
    let cfg = booster::set_group_checked(&key, checked)?;
    let _ = app.emit("booster-changed", ());
    Ok(cfg)
}

#[tauri::command]
fn booster_update_whitelist(app: tauri::AppHandle, key: String, add: bool) -> Result<BoosterConfig, String> {
    let cfg = booster::update_whitelist(&key, add)?;
    let _ = app.emit("booster-changed", ());
    Ok(cfg)
}

#[tauri::command]
fn booster_save_config(app: tauri::AppHandle, cfg: BoosterConfig) -> Result<BoosterConfig, String> {
    let saved = booster::save_config(cfg)?;
    let _ = app.emit("booster-changed", ());
    Ok(saved)
}

#[tauri::command]
fn booster_patch_options(
    app: tauri::AppHandle,
    trim_memory: bool,
    kill_tree: bool,
    deep_trim: bool,
) -> Result<BoosterConfig, String> {
    let saved = booster::patch_options(trim_memory, kill_tree, deep_trim)?;
    let _ = app.emit("booster-changed", ());
    Ok(saved)
}

#[tauri::command]
async fn booster_run(
    app: tauri::AppHandle,
    selected_keys: Option<Vec<String>>,
    trim_bg: bool,
    kill_tree: bool,
    deep_trim: bool,
) -> Result<BoostReport, String> {
    let rep = tauri::async_runtime::spawn_blocking(move || {
        booster::run_boost(selected_keys, trim_bg, kill_tree, deep_trim)
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Some(tray) = app.tray_by_id("cleaner-tray") {
        let _ = tray.set_tooltip(Some(format!(
            "Cleara · 内存 {}%（左键打开加速，右键菜单）",
            rep.after_percent
        )));
    }
    let _ = app.emit("booster-changed", ());
    Ok(rep)
}

#[tauri::command]
async fn booster_trim_group(app: tauri::AppHandle, key: String) -> Result<String, String> {
    let msg = tauri::async_runtime::spawn_blocking(move || booster::trim_group_memory(&key))
        .await
        .map_err(|e| e.to_string())??;
    let _ = app.emit("booster-changed", ());
    Ok(msg)
}

#[tauri::command]
fn get_theme() -> String {
    settings::load().theme
}

#[tauri::command]
async fn booster_kill_port(
    app: tauri::AppHandle,
    pid: u32,
    created_100ns: String,
    port: u16,
    kill_children: bool,
) -> Result<String, String> {
    let msg = tauri::async_runtime::spawn_blocking(move || {
        booster::kill_port_process(pid, &created_100ns, port, kill_children)
    })
    .await
    .map_err(|e| e.to_string())??;
    let _ = app.emit("booster-changed", ());
    Ok(msg)
}

#[tauri::command]
fn toggle_booster_popup(app: tauri::AppHandle) {
    toggle_booster_at(&app, None);
}

#[tauri::command]
fn show_main_window(app: tauri::AppHandle) {
    use tauri::Manager;
    if let Some(b) = app.get_webview_window("booster") {
        let _ = b.hide();
    }
    show_main(&app);
}

fn try_exit_safely(app: &tauri::AppHandle) -> bool {
    use tauri::Manager;
    if let Some(st) = app.try_state::<AppState>() {
        if st.mutation_lock.try_lock().is_err() {
            show_main(app);
            return false;
        }
    }
    app.exit(0);
    true
}

#[tauri::command]
fn quit_app(app: tauri::AppHandle) -> Result<(), String> {
    if try_exit_safely(&app) {
        Ok(())
    } else {
        Err(BUSY_ERR.into())
    }
}

/// 提权 worker 的对外入口（main.rs 在 --worker / --ops-worker 模式下调用）
pub fn job_worker(job_path: &str, result_path: &str, expected_sha: &str, progress_path: Option<&str>) {
    job::worker_entry(job_path, result_path, expected_sha, progress_path);
}

pub fn ops_worker(req_path: &str, res_path: &str, expected_sha: &str) {
    mover::ops_worker_entry(req_path, res_path, expected_sha);
}

pub fn run() {
    let Some(instance_guard) = acquire_single_instance() else {
        return;
    };
    let wake_event_raw = instance_guard.wake_event as usize;
    log_line("app start");
    let builder = tauri::Builder::default()
        .manage(AppState {
            scan: Mutex::new(None),
            proposals: Mutex::new(Vec::new()),
            frozen_plans: Mutex::new(HashMap::new()),
            dup_groups: Mutex::new(Vec::new()),
            organize_plans: Mutex::new(HashMap::new()),
            mutation_lock: Arc::new(tokio::sync::Mutex::new(())),
        })
        .setup(move |app| {
            use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
            use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
            use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
            if wake_event_raw != 0 {
                let wake_handle = app.handle().clone();
                std::thread::spawn(move || {
                    const INFINITE: u32 = 0xFFFF_FFFF;
                    let ev = wake_event_raw as *mut std::ffi::c_void;
                    while unsafe { WaitForSingleObject(ev, INFINITE) } == 0 {
                        show_main(&wake_handle);
                    }
                });
            }
            log_line(&format!("setup: is_dev={}", tauri::is_dev()));
            if let Some(w) = app.get_webview_window("main") {
                let url = w
                    .url()
                    .map(|u| u.to_string())
                    .unwrap_or_else(|e| format!("ERR {e}"));
                log_line(&format!("setup: window url={}", url));
                let handle = app.handle().clone();
                w.on_window_event(move |ev| {
                    if let WindowEvent::CloseRequested { api, .. } = ev {
                        if TRAY_READY.load(Ordering::Relaxed) && settings::load().minimize_to_tray {
                            api.prevent_close();
                            if let Some(mw) = handle.get_webview_window("main") {
                                let _ = mw.hide();
                            }
                        } else {
                            handle.exit(0);
                        }
                    }
                });
            }

            // 预创建常驻托盘的「内存加速」磨砂悬浮小窗（初始隐藏，点托盘秒弹）
            if let Ok(bw) = WebviewWindowBuilder::new(
                app,
                "booster",
                WebviewUrl::App("index.html?mode=booster".into()),
            )
            .title("Cleara · 内存加速")
            .inner_size(372.0, 548.0)
            .decorations(false)
            .resizable(false)
            .skip_taskbar(true)
            .always_on_top(true)
            .visible(false)
            .build()
            {
                let b_handle = app.handle().clone();
                bw.on_window_event(move |ev| match ev {
                    WindowEvent::Focused(false) => {
                        let elapsed = now_millis().saturating_sub(LAST_BOOSTER_SHOW_MS.load(Ordering::Relaxed));
                        if elapsed > 280 {
                            if let Some(w) = b_handle.get_webview_window("booster") {
                                if w.is_visible().unwrap_or(false) {
                                    LAST_BOOSTER_HIDE_MS.store(now_millis(), Ordering::Relaxed);
                                    let _ = w.hide();
                                }
                            }
                        }
                    }
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        if let Some(w) = b_handle.get_webview_window("booster") {
                            let _ = w.hide();
                        }
                    }
                    _ => {}
                });
            }

            // 安装系统托盘图标：左键呼出内存加速悬浮小窗，右键菜单支持快速整理、打开主界面与退出
            let m_boost = MenuItem::with_id(app, "tray_booster", "打开内存加速", true, None::<&str>);
            let m_trim = MenuItem::with_id(app, "tray_quick_trim", "一键整理后台内存", true, None::<&str>);
            let m_main = MenuItem::with_id(app, "tray_main", "打开 Cleara 主窗口", true, None::<&str>);
            let m_sep = PredefinedMenuItem::separator(app);
            let m_quit = MenuItem::with_id(app, "tray_quit", "退出 Cleara", true, None::<&str>);
            if let (Ok(m_boost), Ok(m_trim), Ok(m_main), Ok(m_sep), Ok(m_quit)) =
                (m_boost, m_trim, m_main, m_sep, m_quit)
            {
                if let Ok(menu) = Menu::with_items(app, &[&m_boost, &m_trim, &m_main, &m_sep, &m_quit]) {
                    let mem = booster::mem_status();
                    let mut tb = TrayIconBuilder::with_id("cleaner-tray")
                        .menu(&menu)
                        .show_menu_on_left_click(false)
                        .tooltip(format!(
                            "Cleara · 内存 {}%（左键打开加速，右键菜单）",
                            mem.percent
                        ))
                        .on_menu_event(|app, ev| match ev.id().as_ref() {
                            "tray_booster" => toggle_booster_at(app, None),
                            "tray_quick_trim" => {
                                if BOOSTER_TRIM_BUSY
                                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                                    .is_ok()
                                {
                                    let h = app.clone();
                                    std::thread::spawn(move || {
                                        let rep = booster::run_boost(Some(vec![]), true, false, false);
                                        if let Some(tray) = h.tray_by_id("cleaner-tray") {
                                            let _ = tray.set_tooltip(Some(format!(
                                                "Cleara · 内存 {}%（{}）",
                                                rep.after_percent, rep.summary
                                            )));
                                        }
                                        let _ = h.emit("booster-changed", ());
                                        BOOSTER_TRIM_BUSY.store(false, Ordering::SeqCst);
                                    });
                                }
                            }
                            "tray_main" => show_main(app),
                            "tray_quit" => {
                                let _ = try_exit_safely(app);
                            }
                            _ => {}
                        })
                        .on_tray_icon_event(|tray, ev| {
                            if let TrayIconEvent::Click {
                                button: MouseButton::Left,
                                button_state: MouseButtonState::Up,
                                position,
                                ..
                            } = ev
                            {
                                toggle_booster_at(
                                    tray.app_handle(),
                                    Some((position.x.round() as i32, position.y.round() as i32)),
                                );
                            }
                        });
                    if let Some(icon) = app.default_window_icon().cloned() {
                        tb = tb.icon(icon);
                    }
                    if tb.build(app).is_ok() {
                        TRAY_READY.store(true, Ordering::Relaxed);
                        log_line("tray icon installed");
                    }
                }
            }
            Ok(())
        })
        .on_page_load(|_webview, payload| {
            log_line(&format!("page_load {:?} {}", payload.event(), payload.url()));
        })
        .invoke_handler(tauri::generate_handler![
            scan_all,
            get_last_scan,
            list_disks,
            list_installed_apps,
            uninstall_app,
            measure_dir,
            open_in_explorer,
            detect_agents,
            probe_endpoint,
            get_settings,
            get_theme,
            settings_path,
            save_settings,
            patch_ui_prefs,
            clear_agent_proposals,
            chat_send,
            chat_send_stream,
            extract_chat_proposals,
            plan_cleanup,
            run_cleanup,
            list_journal,
            clear_journal,
            journal_path,
            open_recycle_bin,
            locks_for_item,
            preflight_move,
            execute_move,
            list_move_records,
            purge_move_backup,
            revert_move,
            scan_duplicates,
            default_dup_roots,
            list_startup_items,
            set_startup_enabled,
            preview_organize,
            apply_organize,
            list_organize_batches,
            undo_organize,
            scan_disk_tree,
            diagnose_c_drive,
            open_system_tool,
            open_external_url,
            booster_scan,
            booster_mem,
            booster_set_checked,
            booster_update_whitelist,
            booster_save_config,
            booster_patch_options,
            booster_run,
            booster_trim_group,
            booster_kill_port,
            toggle_booster_popup,
            show_main_window,
            quit_app,
            is_elevated,
            relaunch_as_admin,
            frontend_log
        ]);

    let app = match builder.build(tauri::generate_context!()) {
        Ok(a) => a,
        Err(e) => {
            log_line(&format!("build() failed: {e}"));
            return;
        }
    };

    app.run(|_handle, _event| {});
    drop(instance_guard);
    log_line("run() returned");
}
