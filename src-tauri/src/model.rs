use crate::util::FileIdentity;
use serde::{Deserialize, Serialize};

/// 风险等级：safe / suggest / caution / ban
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScanItem {
    pub id: String,
    pub cat: String,
    pub name: String,
    pub tot: String,
    pub mb: f64,
    pub files: u64,
    pub risk: String,
    pub path: String,
    pub acc: String,
    pub lock: String,
    pub why: String,
    pub default_on: bool,
    pub pending: bool,
    #[serde(default)]
    pub samples: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub group: u32,
    pub items: Vec<ScanItem>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub categories: Vec<Category>,
    pub total_mb: f64,
    pub default_mb: f64,
    pub elapsed_ms: u128,
    pub scanned_paths: usize,
    pub truncated: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    pub done: usize,
    pub total: usize,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub drive: String,
    pub fs: String,
    pub total_gb: f64,
    pub free_gb: f64,
    pub used_gb: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub publisher: String,
    #[serde(default)]
    pub version: String,
    pub location: String,
    pub size_mb: f64,
    pub size_text: String,
    pub drive: String,
    pub can_move: bool,
    #[serde(default)]
    pub can_uninstall: bool,
    #[serde(default)]
    pub uninstall_hint: String,
    pub reason: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub is_junction: bool,
    #[serde(default)]
    pub estimated: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DirMeasure {
    pub path: String,
    pub bytes: u64,
    pub files: u64,
    pub size_mb: f64,
    pub size_text: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AgentInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub found: bool,
    pub detail: String,
    pub endpoint: String,
    pub models: Vec<String>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
    pub tools: bool,
    pub context: u64,
    pub reasoning: bool,
    pub reasoning_levels: Vec<String>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    pub ok: bool,
    pub status: u16,
    pub models: Vec<ModelInfo>,
    pub error: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CustomRule {
    pub id: String,
    pub name: String,
    #[serde(default = "default_custom_cat")]
    pub cat: String,
    #[serde(default = "default_custom_risk")]
    pub risk: String,
    pub patterns: Vec<String>,
    #[serde(default)]
    pub older_than_days: u64,
    #[serde(default)]
    pub name_contains: String,
    #[serde(default)]
    pub why: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_custom_cat() -> String {
    "app".into()
}

fn default_custom_risk() -> String {
    "caution".into()
}

fn default_true() -> bool {
    true
}

fn default_theme() -> String {
    "frost-light".into()
}

fn default_delete_mode() -> String {
    "permanent".into()
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub mode: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    #[serde(default)]
    pub reasoning_effort: String,
    #[serde(default = "default_delete_mode")]
    pub delete_mode: String,
    pub redact_paths: bool,
    pub scan_big_files: bool,
    #[serde(default)]
    pub whitelist: Vec<String>,
    #[serde(default)]
    pub custom_rules: Vec<CustomRule>,
    /// 视觉皮肤：frost-light | smoked-dark | warm-sand | glacier-dark | glacier-light
    #[serde(default = "default_theme")]
    pub theme: String,
    /// 关闭主窗口时是否隐藏到系统托盘以保持内存加速常驻
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: "auto".into(),
            base_url: String::new(),
            api_key: String::new(),
            model: String::new(),
            reasoning_effort: String::new(),
            delete_mode: default_delete_mode(),
            redact_paths: true,
            scan_big_files: true,
            whitelist: Vec::new(),
            custom_rules: Vec::new(),
            theme: default_theme(),
            minimize_to_tray: true,
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct ChatMsg {
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub images: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub id: String,
    pub name: String,
    pub path: String,
    pub tot: String,
    pub mb: f64,
    pub files: u64,
    pub risk: String,
    pub why: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UninstallProposal {
    pub app_id: String,
    pub name: String,
    pub publisher: String,
    pub size_text: String,
    pub source: String,
    pub location: String,
    pub can_uninstall: bool,
    #[serde(default)]
    pub uninstall_hint: String,
    pub reason: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ChatReply {
    pub content: String,
    pub tools: Vec<String>,
    pub offline: bool,
    pub model: String,
    #[serde(default)]
    pub provider: String,
    pub proposals: Vec<Proposal>,
    #[serde(default)]
    pub uninstall_proposals: Vec<UninstallProposal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_scan: Option<ScanResult>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExtractProposalsResult {
    pub proposals: Vec<Proposal>,
    pub rejected_count: usize,
    #[serde(default)]
    pub rejected_reasons: Vec<String>,
    #[serde(default)]
    pub has_app_root: bool,
    pub message: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ChatStreamEvent {
    pub request_id: String,
    pub kind: String,
    pub text: String,
    pub tool: String,
    pub model: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntry {
    pub batch_id: String,
    pub time: u64,
    pub item_id: String,
    pub item_name: String,
    pub cat: String,
    pub files: u64,
    pub bytes: u64,
    #[serde(default)]
    pub skipped: u64,
    pub failed: u64,
    pub elevated: bool,
    #[serde(default)]
    pub delete_mode: String,
    pub sample: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JobItem {
    pub id: String,
    pub name: String,
    pub cat: String,
    pub path: String,
}

/// 预览阶段冻结的单个普通文件记录（执行时严格核对唯一身份，绝不重新枚举）
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FrozenFile {
    pub path: String,
    pub size: u64,
    pub identity: FileIdentity,
    pub item_id: String,
    pub item_name: String,
    pub cat: String,
    #[serde(default)]
    pub dup_group: Option<String>,
}

/// 重复文件组的幸存副本断言：执行前验证至少一个未选副本仍存在且未变动
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DupSurvivor {
    pub path: String,
    pub identity: FileIdentity,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct FrozenJob {
    pub plan_id: String,
    pub batch_id: String,
    pub created_at: u64,
    pub delete_mode: String,
    pub needs_admin: bool,
    pub requires_ack: bool,
    #[serde(default)]
    pub whitelist: Vec<String>,
    #[serde(default)]
    pub empty_recycle_bin: bool,
    #[serde(default)]
    pub recycle_bytes: u64,
    #[serde(default)]
    pub recycle_items: u64,
    #[serde(default)]
    pub files: Vec<FrozenFile>,
    #[serde(default)]
    pub dup_survivors: std::collections::HashMap<String, Vec<DupSurvivor>>,
}

/// 清理过程中因占用、受系统保护或临时变动而温和跳过的条目
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SkipEntry {
    pub path: String,
    pub reason: String,
    /// in_use | no_permission | changed
    pub kind: String,
}

/// 清理实时进度事件（主进程直接推送，或从一次性提权子进程只读快照转发）
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct CleanProgress {
    /// elevating | recycle | cleaning | locks | done
    pub phase: String,
    #[serde(default)]
    pub item_id: String,
    pub item_name: String,
    #[serde(default)]
    pub item_done_files: u64,
    #[serde(default)]
    pub item_total_files: u64,
    #[serde(default)]
    pub item_freed_bytes: u64,
    #[serde(default)]
    pub completed_ids: Vec<String>,
    pub done_files: u64,
    pub total_files: u64,
    pub freed_bytes: u64,
    pub skipped_files: u64,
    pub current_file: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct JobResult {
    pub batch_id: String,
    pub entries: Vec<JournalEntry>,
    pub deleted_files: u64,
    pub deleted_bytes: u64,
    #[serde(default)]
    pub skipped_in_use: u64,
    #[serde(default)]
    pub skipped_no_permission: u64,
    #[serde(default)]
    pub skipped_changed: u64,
    #[serde(default)]
    pub skipped_items: Vec<SkipEntry>,
    pub failed: Vec<(String, String)>,
    pub locked_by: Vec<String>,
    pub elevated: bool,
    pub error: String,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub plan_id: String,
    pub delete_mode: String,
    pub files: u64,
    pub bytes: u64,
    pub needs_admin: bool,
    pub requires_ack: bool,
    pub big_count: usize,
    pub dup_count: usize,
    pub blocked: Vec<(String, String)>,
    pub unsupported: Vec<String>,
}

// ======================= 软件搬家（NTFS Junction） =======================

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MovePreflight {
    pub ok: bool,
    pub app_name: String,
    pub source_path: String,
    pub target_path: String,
    pub target_drive: String,
    pub target_fs: String,
    pub source_bytes: u64,
    pub source_files: u64,
    pub required_bytes: u64,
    pub free_bytes: u64,
    pub needs_admin: bool,
    pub is_already_junction: bool,
    pub locked_by: Vec<String>,
    pub blockers: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MoveRecord {
    pub id: String,
    pub app_name: String,
    pub source_path: String,
    pub target_path: String,
    pub backup_path: String,
    pub bytes: u64,
    pub files: u64,
    pub moved_at: u64,
    /// observing | completed | reverted
    pub status: String,
    pub backup_exists: bool,
    pub junction_valid: bool,
    pub elevated: bool,
    #[serde(default)]
    pub sample_hashes: usize,
    #[serde(default)]
    pub target_volume_serial: u32,
    #[serde(default)]
    pub target_file_index: u64,
    #[serde(default)]
    pub backup_volume_serial: u32,
    #[serde(default)]
    pub backup_file_index: u64,
    #[serde(default)]
    pub reverted_backup_path: String,
    #[serde(default)]
    pub revert_note: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MoveProgress {
    pub step: usize,
    pub total_steps: usize,
    pub label: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub done_files: u64,
    pub total_files: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MoveWorkerRequest {
    /// execute | revert | purge | startup
    pub action: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub source_path: String,
    #[serde(default)]
    pub target_drive: String,
    #[serde(default)]
    pub record: Option<MoveRecord>,
    #[serde(default)]
    pub whitelist: Vec<String>,
    #[serde(default)]
    pub startup_id: String,
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct MoveWorkerResponse {
    pub ok: bool,
    pub error: String,
    pub record: Option<MoveRecord>,
    pub reclaimed_bytes: u64,
    pub startup: Option<StartupItem>,
}

// ======================= 智能整理 =======================

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeProgress {
    pub kind: String,
    pub phase: String,
    pub done: u64,
    pub total: u64,
    pub detail: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DupFile {
    pub path: String,
    pub name: String,
    pub dir: String,
    pub modified: String,
    pub modified_ts: u64,
    pub keep_suggested: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity: Option<FileIdentity>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DupGroup {
    pub hash: String,
    pub size_bytes: u64,
    pub size_text: String,
    pub wasted_bytes: u64,
    pub files: Vec<DupFile>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DupScanResult {
    pub roots: Vec<String>,
    pub min_mb: u64,
    pub groups: Vec<DupGroup>,
    pub total_groups: usize,
    pub duplicate_files: usize,
    pub wasted_bytes: u64,
    pub scanned_files: u64,
    #[serde(default)]
    pub skipped_hardlinks: u64,
    pub elapsed_ms: u128,
    pub truncated: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StartupItem {
    pub id: String,
    pub name: String,
    pub command: String,
    pub location: String,
    pub scope: String,
    pub kind: String,
    pub enabled: bool,
    pub needs_admin: bool,
    pub target_exists: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeMove {
    pub name: String,
    pub from: String,
    pub to: String,
    pub group: String,
    pub bytes: u64,
    pub size_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<FileIdentity>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeGroupSummary {
    pub name: String,
    pub count: usize,
    pub bytes: u64,
    pub size_text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct OrganizePlan {
    pub plan_id: String,
    pub target: String,
    pub target_path: String,
    pub strategy: String,
    pub total_files: usize,
    pub total_bytes: u64,
    pub skipped_count: usize,
    pub groups: Vec<OrganizeGroupSummary>,
    pub entries: Vec<OrganizeMove>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeBatch {
    pub batch_id: String,
    pub time: u64,
    pub target_path: String,
    pub strategy: String,
    pub moved_count: usize,
    pub total_bytes: u64,
    pub undone: bool,
    #[serde(default)]
    pub created_dirs: Vec<String>,
    pub entries: Vec<OrganizeMove>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UndoResult {
    pub restored: u64,
    pub skipped: u64,
    pub remaining: usize,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiskNode {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub size_text: String,
    pub files: u64,
    pub is_dir: bool,
    pub share: f64,
    pub children: Vec<DiskNode>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiskTreeResult {
    pub root: String,
    pub total_bytes: u64,
    pub total_text: String,
    pub total_files: u64,
    pub elapsed_ms: u128,
    pub truncated: bool,
    pub children: Vec<DiskNode>,
}

// ======================= 5. C 盘空间体检与增长追踪 =======================

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiagnoseEntry {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub size_text: String,
    pub recent_7d_bytes: u64,
    pub recent_30d_bytes: u64,
    #[serde(default)]
    pub delta_bytes: Option<i64>,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub can_open: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub hardlink_note: bool,
    #[serde(default)]
    pub group_id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiagnoseGroup {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub bytes: u64,
    pub size_text: String,
    pub share: f64,
    pub recent_30d_bytes: u64,
    #[serde(default)]
    pub delta_bytes: Option<i64>,
    pub items: Vec<DiagnoseEntry>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiagnoseAction {
    pub id: String,
    pub title: String,
    pub priority_label: String,
    /// high | medium | low
    pub priority: String,
    pub estimate_text: String,
    pub estimate_bytes: u64,
    pub why: String,
    pub steps: Vec<String>,
    /// virtual_memory | system_protection | cleanmgr | storage_sense | installed_apps | nav | open_path | ask_ai | none
    pub action_kind: String,
    pub action_label: String,
    #[serde(default)]
    pub action_target: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub command_hint: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotDiffSummary {
    pub baseline_time: u64,
    pub baseline_label: String,
    pub baseline_used_bytes: u64,
    pub used_delta_bytes: i64,
    pub growers: Vec<DiagnoseEntry>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiskDiagnoseResult {
    pub drive: String,
    pub scanned_at: u64,
    pub elapsed_ms: u128,
    pub elevated: bool,
    pub truncated: bool,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub accounted_bytes: u64,
    pub other_bytes: u64,
    pub pagefile_bytes: u64,
    pub hiberfil_bytes: u64,
    #[serde(default)]
    pub best_alt_drive: String,
    #[serde(default)]
    pub best_alt_free_gb: f64,
    pub snapshot_count: usize,
    pub shadow_readable: bool,
    pub caveats: Vec<String>,
    pub groups: Vec<DiagnoseGroup>,
    pub recent_growers: Vec<DiagnoseEntry>,
    #[serde(default)]
    pub vs_prev: Option<SnapshotDiffSummary>,
    #[serde(default)]
    pub vs_first: Option<SnapshotDiffSummary>,
    pub actions: Vec<DiagnoseAction>,
}

// ======================= 6. 内存加速（常驻托盘与进程整理） =======================

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct BoosterConfig {
    pub checked: std::collections::BTreeSet<String>,
    pub whitelist: std::collections::BTreeSet<String>,
    pub trim_memory: bool,
    pub kill_tree: bool,
    pub deep_trim: bool,
}

impl Default for BoosterConfig {
    fn default() -> Self {
        Self {
            checked: std::collections::BTreeSet::new(),
            whitelist: std::collections::BTreeSet::new(),
            trim_memory: true,
            kill_tree: true,
            deep_trim: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct MemStatus {
    pub percent: u32,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub avail_bytes: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BoosterGroup {
    pub key: String,
    pub name: String,
    pub window_title: String,
    pub exe_name: String,
    pub path: String,
    /// foreground | tray | background
    pub kind: String,
    #[serde(default)]
    pub icon_data: String,
    pub process_count: usize,
    pub private_bytes: u64,
    #[serde(default)]
    pub working_set_bytes: u64,
    pub size_text: String,
    pub children_names: Vec<String>,
    #[serde(default)]
    pub ports: Vec<u16>,
    pub checked: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ListeningPort {
    pub pid: u32,
    /// 十进制字符串传递 64 位 Win32 FILETIME，防止 JS Number 53 位精度截断导致端口校验误拒
    pub created_100ns: String,
    pub port: u16,
    pub protocol: String,
    pub local_addr: String,
    pub scope: String,
    pub name: String,
    pub exe_name: String,
    pub path: String,
    pub parent_name: String,
    #[serde(default)]
    pub icon_data: String,
    pub private_bytes: u64,
    pub size_text: String,
    pub protected: bool,
    #[serde(default)]
    pub protected_reason: String,
    pub whitelisted: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BoosterSnapshot {
    pub memory: MemStatus,
    pub elevated: bool,
    pub app_count: usize,
    pub bg_count: usize,
    pub bg_group_count: usize,
    pub port_count: usize,
    pub groups: Vec<BoosterGroup>,
    pub ports: Vec<ListeningPort>,
    pub whitelist: Vec<String>,
    pub config: BoosterConfig,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct BoostReport {
    pub closed_groups: usize,
    pub closed_procs: usize,
    pub closed_bytes: u64,
    pub retained_groups: usize,
    pub trimmed_procs: usize,
    pub trimmed_bytes: u64,
    pub deep_trimmed: bool,
    pub denied_count: usize,
    pub real_avail_gain: u64,
    pub before_percent: u32,
    pub after_percent: u32,
    pub summary: String,
}
