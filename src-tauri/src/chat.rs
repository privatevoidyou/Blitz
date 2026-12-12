use crate::agents::{self, ResolvedProvider};
use crate::exec;
use crate::model::{
    AppInfo, ChatMsg, ChatReply, DiskInfo, ExtractProposalsResult, Proposal, ScanResult, Settings,
    UninstallProposal,
};
use crate::mover;
use crate::organize;
use crate::scan;
use crate::util::{
    fmt_size, has_reparse_ancestor_or_self, is_cloud_attr, is_fixed_drive_letter, is_in_sync_root,
    is_protected_root_or_library, is_whitelisted, path_has_component_prefix, random_token_hex,
    redact, to_mb, validate_endpoint_url, validate_local_abs_path, walk_files, Filter,
};
use crate::win;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

const MAX_SSE_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_HTTP_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_TOOL_CALLS: usize = 32;

const SYSTEM: &str = "你是 Cleara 的只读清理与整理顾问。你可以触发只读垃圾扫描、查看任意本地目录的子文件夹占用大小、查看已安装软件、磁盘占用、启动项与软件搬家记录，\
但绝对不能删除、移动或修改任何文件，也不能替用户勾选任何条目。\
回答用简体中文，因为展示区域较窄，请用简短的要点列表说明（少用宽表格），写清具体路径、体积与删后影响。\
如果要卸载或迁移已安装的软件本体，请引导用户前往左侧「卸载与搬家」，不要建议直接删 Program Files 下的安装目录。\n\
当用户让你「扫一下 C 盘」「看看哪些能删」「帮我再找找能删的」时，必须主动行动，绝不要推给用户自己去点按钮：\n\
1. 先调用 get_scan_summary（若尚未扫描，工具会自动执行一次只读全面扫描并返回结果）和 disk_usage。\n\
2. 接着调用 inspect_directory 检查 C:\\（含 pagefile.sys / hiberfil.sys 等系统大文件）、<用户目录>（重点看隐藏点目录如 .cache 等）、<用户目录>\\AppData\\Local、<用户目录>\\AppData\\Roaming、C:\\ProgramData（对占用较大的厂商目录可再下钻一层），定位真实占用空间大的虚拟内存/休眠文件、可重建缓存、临时文件、日志、旧安装包缓存或卸载残留。\n\
3. 只要发现真实存在且 canPropose 为 true 的安全缓存/临时/日志/残留目录，就在本轮直接调用 propose_cleanup_items 提交（包含扫描结果里值得重点提示的或额外挖出的目录），让它们立刻出现在左侧「AI 推荐」里（默认不勾选，由用户自行决定）。\n\
4. 当用户发来截图（例如文件夹窗口、Edge/Chrome 网站存储列表或软件界面）要求分析并加入清理时：先仔细读取截图里的目录名、站点域名或用户配置名，再用 inspect_directory（可带 query 关键词筛选并查看 lastModified）核实磁盘上真实存在的路径；严禁猜测不存在的路径，严禁整目录提交当前活跃的浏览器 Default 文件夹、Cookies、Login Data、书签或历史记录。\n\
   - 对于 Edge/Chrome 的 IndexedDB 中按域名命名的子目录（如 https_域名_0.indexeddb.leveldb 及对应 .blob）或用户明确弃用的旧配置目录（如 Profile 2），核实真实存在后可按 risk=\"caution\" 提交到左侧「AI 推荐」（默认不勾选，并提醒清理前先完全关闭浏览器以免占用跳过）。\n\
   - 对于 WebStorage 下仅以数字编号存放、由浏览器内部数据库索引的桶目录，请坦诚告知建议直接在浏览器地址栏打开 edge://settings/content/all（或 Chrome 站点数据页）按网站安全删除，避免绕过索引误删。\n\
5. 当用户询问某个已安装软件（如预装工具、旧软件）有什么用、能不能卸载，且你判断平时不用可以安全卸载时：先调用 list_installed_apps（传 query 精准搜索软件名）核实它的真实 id 与卸载状态，再直接调用 propose_uninstall_apps 把它推送到本条回复下方的「官方卸载卡片」（绝不直接建议删除 Program Files 文件夹，也不会静默卸载，用户点按钮后才走官方安全卸载入口）。\n\
绝不能提交已安装软件本体目录、聊天记录/图片/视频数据库、用户文档/桌面/下载/图片视频、OneDrive、整个 AppData、Program Files 或 Windows 根目录。";

const CLI_PROPOSAL_GUIDE: &str = "\n如果本轮回答里明确推荐了可以直接安全删除的缓存、临时文件、日志或卸载残留目录（绝不包含已安装软件本体目录、个人文件夹或仅作警示反例的路径），\
请在回答最后额外附带一个 fenced 代码块，格式严格如下（若无可安全直接删除的路径则不要附带）：\n\
```cleaner-proposals\n\
[{\"name\":\"中文名称\",\"path\":\"完整 Windows 绝对路径\",\"risk\":\"suggest\",\"reason\":\"为什么可删及影响\"}]\n\
```\n\
如果本轮回答里明确认为某些已安装软件可以安全卸载，还可额外附带一个 fenced 代码块（使用快照 installedApps 中真实的 id 或精确名称）：\n\
```cleaner-uninstall\n\
[{\"appId\":\"reg:...\",\"name\":\"精确软件名\",\"reason\":\"简短卸载说明及影响\"}]\n\
```";

const EXTRACT_SYSTEM: &str = "你是严格的路径提取器。根据下面这段 AI 磁盘清理分析文本，仅提取文中明确认为【可以直接安全删除】的缓存、临时文件、日志或无依赖残留路径。\n\
严格规则：\n\
1. 绝对不要提取已安装软件本体目录（如 Program Files 下的程序目录、Chrome\\Application、Microsoft Office、驱动/反作弊等）。\n\
2. 绝对不要提取文中作为反例、警告「不要删/影响启动/请用卸载」的路径。\n\
3. 绝对不要提取个人文档、桌面、下载、图片、视频、聊天记录目录。\n\
4. 仅输出纯 JSON 数组，不要任何解释文字：格式为 [{\"name\":\"中文短名\",\"path\":\"完整 Windows 路径\",\"risk\":\"suggest\",\"reason\":\"简短说明\"}]；如果没有符合条件的路径，直接输出 []。";

fn tools_schema() -> Value {
    json!([
        {"type":"function","function":{
            "name":"get_scan_summary",
            "description":"获取最近一次垃圾扫描的分类与条目摘要（只读）；若当前尚未扫描，会自动立即执行一次全面只读扫描并同步到主界面。",
            "parameters":{"type":"object","properties":{"rescan":{"type":"boolean","description":"是否强制重新扫描，默认 false"}},"required":[]}}},
        {"type":"function","function":{
            "name":"inspect_directory",
            "description":"只读查看本地固定磁盘上某个目录内占用空间最大的子文件夹和文件（按体积降序，返回最后修改时间 lastModified 并标注 canPropose，自动跳过重解析点与 OneDrive 同步盘）。支持 <用户目录> 与 %LOCALAPPDATA% 等占位符，也可用 query 按名称关键词筛选（例如按域名查找 Edge IndexedDB 子目录）。",
            "parameters":{"type":"object","properties":{
                "path":{"type":"string","description":"要查看的本地目录路径，例如 C:\\、C:\\ProgramData 或 <用户目录>\\AppData\\Local"},
                "limit":{"type":"integer","description":"最多返回条数，默认 15，最大 50"},
                "query":{"type":"string","description":"可选，按文件或子目录名称不区分大小写模糊筛选"}
            },"required":["path"]}}},
        {"type":"function","function":{
            "name":"get_item_detail",
            "description":"按 id 获取某个扫描条目的详情",
            "parameters":{"type":"object","properties":{"id":{"type":"string","description":"扫描条目 id"}},"required":["id"]}}},
        {"type":"function","function":{
            "name":"list_installed_apps",
            "description":"列出或按关键词搜索本机已安装软件（含 Steam/Epic），返回真实 id、厂商、安装路径、体积、是否可搬家与是否支持直接官方卸载。",
            "parameters":{"type":"object","properties":{
                "query":{"type":"string","description":"可选，按软件名或厂商不区分大小写模糊筛选"},
                "limit":{"type":"integer","description":"最多返回条数，默认 25，最大 80"}
            },"required":[]}}},
        {"type":"function","function":{
            "name":"disk_usage",
            "description":"各分区容量与剩余空间",
            "parameters":{"type":"object","properties":{},"required":[]}}},
        {"type":"function","function":{
            "name":"list_startup_items",
            "description":"列出当前开机启动项及启用状态（只读）",
            "parameters":{"type":"object","properties":{},"required":[]}}},
        {"type":"function","function":{
            "name":"list_move_records",
            "description":"列出已通过目录联接（Junction）迁移的软件台账（只读）",
            "parameters":{"type":"object","properties":{},"required":[]}}},
        {"type":"function","function":{
            "name":"propose_cleanup_items",
            "description":"提交清理建议项。路径必须真实存在；后端会校验、实测体积，并注入左侧「AI 推荐」列表（默认不勾选）。",
            "parameters":{"type":"object","properties":{
                "items":{"type":"array","items":{"type":"object","properties":{
                    "name":{"type":"string","description":"条目名称，中文"},
                    "path":{"type":"string","description":"完整 Windows 路径，例如 C:\\Users\\me\\AppData\\Local\\Temp"},
                    "risk":{"type":"string","enum":["safe","suggest","caution"]},
                    "reason":{"type":"string","description":"为什么可以清理，删除后有什么影响"}
                },"required":["name","path","risk","reason"]}}
            },"required":["items"]}}},
        {"type":"function","function":{
            "name":"propose_uninstall_apps",
            "description":"为可安全卸载的已安装软件在回复下方生成一键官方卸载卡片（严格按后端实时登记的 appId 匹配，绝不执行任意命令，仍需用户点击确认后才启动官方卸载程序或跳转 Windows 已安装的应用）。",
            "parameters":{"type":"object","properties":{
                "items":{"type":"array","items":{"type":"object","properties":{
                    "appId":{"type":"string","description":"来自 list_installed_apps 的真实 id（如 reg:... 或 steam:...）"},
                    "name":{"type":"string","description":"软件精确名称（辅助匹配）"},
                    "reason":{"type":"string","description":"为什么可以卸载及卸载后的影响"}
                },"required":["name","reason"]}}
            },"required":["items"]}}}
    ])
}

/// 后端强守卫：彻底保护浏览器个人资料根目录/凭据/书签/扩展，以及聊天软件数据库与媒体目录
fn is_sensitive_browser_or_chat_path(low: &str) -> bool {
    let trimmed = low.trim_end_matches('\\');
    let parts: Vec<&str> = trimmed.split('\\').filter(|s| !s.is_empty()).collect();

    // 1) 聊天软件个人目录与数据库（允许显式 cache/temp/update 子目录，拦截账号根目录与媒体/消息库）
    const CHAT_DATA_MARKERS: &[&str] = &[
        "\\wechat files",
        "\\xwechat_files",
        "\\tencent files",
        "\\wxwork\\",
        "\\filestorage",
        "\\msg\\",
        "\\telegram desktop\\tdata",
    ];
    if CHAT_DATA_MARKERS.iter().any(|m| trimmed.contains(m)) {
        let leaf = parts.last().copied().unwrap_or("");
        if !matches!(leaf, "cache" | "temp" | "logs" | "update" | "updates" | "crashpad") {
            return true;
        }
    }

    // 2) Chromium / Firefox 浏览器用户资料保护
    if let Some(ud_idx) = parts.iter().position(|&p| p == "user data") {
        let after = &parts[ud_idx + 1..];
        if after.is_empty() {
            return true; // 整座 User Data 根目录
        }
        // User Data\Default 或 User Data\Profile X 本体目录禁止整删（仅允许其内部明确安全的缓存/IndexedDB 站点子目录）
        if after.len() == 1 {
            let prof = after[0];
            if prof == "default"
                || prof.starts_with("profile ")
                || prof == "local state"
                || prof == "first run"
            {
                return true;
            }
        }
        // 浏览器登录态、密码、书签、历史、扩展、同步配置、WebStorage 数字桶一律禁止 AI 提议
        if after.len() >= 2 {
            let sub = after[1];
            if matches!(
                sub,
                "bookmarks"
                    | "bookmarks.bak"
                    | "cookies"
                    | "network"
                    | "login data"
                    | "login data for account"
                    | "web data"
                    | "history"
                    | "preferences"
                    | "secure preferences"
                    | "extensions"
                    | "local extension settings"
                    | "sync extension settings"
                    | "sessions"
                    | "session storage"
                    | "local storage"
                    | "webstorage"
                    | "shared dictionary"
                    | "sync data"
                    | "top sites"
                    | "favicons"
            ) {
                return true;
            }
            // IndexedDB 整目录禁止直接删，仅允许指定域名的单个站点目录（长度 >= 3，如 IndexedDB\https_foo_0.indexeddb.leveldb）
            if sub == "indexeddb" && after.len() == 2 {
                return true;
            }
        }
    }
    if trimmed.contains(r"\mozilla\firefox\profiles") {
        let leaf = parts.last().copied().unwrap_or("");
        if !matches!(leaf, "cache2" | "startupcache" | "thumbnails" | "jumpListCache") {
            return true;
        }
    }
    false
}

/// Agent 提议路径强守卫（在提议与构建冻结计划时双端调用）：
/// 必须为规范本地绝对路径，深度 ≥ 4，不在个人库及其子目录、不在云同步目录、不含重解析点、不覆盖浏览器/聊天个人数据。
pub fn agent_path_allowed(path: &str) -> bool {
    let Ok(clean) = validate_local_abs_path(path.trim()) else {
        return false;
    };
    if exec::forbidden_reason(&clean).is_some() {
        return false;
    }
    if is_protected_root_or_library(&clean, true) {
        return false;
    }
    let low = clean.trim_end_matches('\\').to_ascii_lowercase();
    let parts: Vec<&str> = low.split('\\').filter(|s| !s.is_empty()).collect();
    if matches!(parts.get(1).copied(), Some("program files") | Some("program files (x86)")) {
        return false;
    }
    if is_sensitive_browser_or_chat_path(&low) {
        return false;
    }
    let p = Path::new(&clean);
    if is_in_sync_root(p) {
        return false;
    }
    if p.exists() && has_reparse_ancestor_or_self(p) {
        return false;
    }
    true
}

fn summarize_startup_exe(cmd: &str, redact_on: bool) -> String {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let exe = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        trimmed.split_whitespace().next().unwrap_or("")
    };
    if redact_on {
        // 脱敏模式下剥离所有命令行参数，仅保留脱敏后的可执行路径
        redact(exe)
    } else {
        trimmed.to_string()
    }
}

fn replace_ci(input: &str, needle: &str, replacement: &str) -> String {
    let low = input.to_ascii_lowercase();
    let nlow = needle.to_ascii_lowercase();
    if nlow.is_empty() || !low.contains(&nlow) {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.to_ascii_lowercase().find(&nlow) {
        out.push_str(&rest[..pos]);
        out.push_str(replacement);
        rest = &rest[pos + needle.len()..];
    }
    out.push_str(rest);
    out
}

fn restore_redacted_placeholders(raw: &str) -> String {
    let mut s = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '「' | '」' | '。' | '，' | ';' | '；'))
        .to_string();
    if let Ok(up) = std::env::var("USERPROFILE") {
        if up.len() > 3 && s.contains("<用户目录>") {
            s = s.replace("<用户目录>", up.trim_end_matches('\\'));
        }
    }
    if let Ok(user) = std::env::var("USERNAME").or_else(|_| std::env::var("USER")) {
        if user.len() > 1 && s.contains("<用户>") {
            s = s.replace("<用户>", &user);
        }
    }
    for var in [
        "LOCALAPPDATA",
        "APPDATA",
        "USERPROFILE",
        "TEMP",
        "TMP",
        "PROGRAMDATA",
        "WINDIR",
    ] {
        let token = format!("%{var}%");
        if s.to_ascii_lowercase().contains(&token.to_ascii_lowercase()) {
            if let Ok(val) = std::env::var(var) {
                let clean_val = val.trim_end_matches('\\');
                if !clean_val.is_empty() {
                    s = replace_ci(&s, &token, clean_val);
                }
            }
        }
    }
    if s.len() == 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' {
        s.push('\\');
    }
    s
}

/// 只读查看本地目录内占用最大的子目录与文件（总耗时上限约 2.6 秒，绝不修改任何文件）
fn inspect_directory_json(
    raw_path: &str,
    limit: usize,
    query: Option<&str>,
    whitelist: &[String],
    redact_on: bool,
) -> Value {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    const MAX_ENTRIES: usize = 45_000;
    let q_low = query
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let expanded = restore_redacted_placeholders(raw_path);
    let clean = match validate_local_abs_path(&expanded) {
        Ok(c) => c,
        Err(why) => return json!({ "error": why }),
    };
    let drv = clean.chars().next().unwrap_or(' ');
    if !is_fixed_drive_letter(drv) {
        return json!({ "error": "仅支持查看本地固定磁盘目录" });
    }
    let root = Path::new(&clean);
    if is_whitelisted(root, whitelist) {
        return json!({ "error": "该目录在用户白名单中，已跳过" });
    }
    if is_in_sync_root(root) {
        return json!({ "error": "该目录位于 OneDrive 云同步目录内，已跳过" });
    }
    let is_drive_root = clean.len() == 3 && clean.ends_with(":\\");
    if !is_drive_root && has_reparse_ancestor_or_self(root) {
        return json!({ "error": "目录不存在或包含符号链接/目录联接" });
    }
    let Ok(rd) = std::fs::read_dir(root) else {
        return json!({ "error": "无法读取该目录（不存在或无权限）" });
    };

    let deadline = std::time::Instant::now() + Duration::from_millis(2600);
    let mut visited = 0usize;
    let mut truncated = false;
    let mut rows: Vec<(u64, u64, bool, String, String, bool, String)> = Vec::new();
    let app_roots = installed_app_roots();

    for entry in rd.flatten() {
        if std::time::Instant::now() >= deadline || visited >= MAX_ENTRIES {
            truncated = true;
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(ref ql) = q_low {
            if !name.to_ascii_lowercase().contains(ql) {
                continue;
            }
        }
        let child = entry.path();
        // 回退 entry.metadata()（读取目录枚举缓存），让 pagefile.sys / hiberfil.sys 等独占系统文件不再隐身
        let Ok(md) = std::fs::symlink_metadata(&child).or_else(|_| entry.metadata()) else {
            continue;
        };
        let attrs = md.file_attributes();
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || is_cloud_attr(attrs) {
            continue;
        }
        if is_whitelisted(&child, whitelist) || is_in_sync_root(&child) {
            continue;
        }
        let Some(child_str) = crate::util::strict_path_string(&child) else {
            continue;
        };
        let mtime_label = crate::util::rel_time(md.modified().ok());
        if md.file_type().is_file() {
            visited += 1;
            let bytes = md.len();
            if bytes >= 1024 * 1024 || (q_low.is_some() && bytes > 0) {
                let can_prop = agent_path_allowed(&child_str);
                rows.push((bytes, 1, false, name, child_str, can_prop, mtime_label));
            }
        } else if md.file_type().is_dir() {
            let low_name = name.to_ascii_lowercase();
            if is_drive_root
                && matches!(
                    low_name.as_str(),
                    "$recycle.bin" | "system volume information" | "recovery" | "windows"
                )
            {
                continue;
            }
            let mut bytes = 0u64;
            let mut files = 0u64;
            let mut walker = walkdir::WalkDir::new(&child)
                .follow_links(false)
                .follow_root_links(false)
                .max_depth(5)
                .into_iter();
            while let Some(next) = walker.next() {
                if visited >= MAX_ENTRIES || (visited & 255 == 0 && std::time::Instant::now() >= deadline) {
                    truncated = true;
                    break;
                }
                let Ok(de) = next else { continue };
                let Ok(dmd) = std::fs::symlink_metadata(de.path()) else { continue };
                let da = dmd.file_attributes();
                if (da & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || is_cloud_attr(da) {
                    if de.file_type().is_dir() {
                        walker.skip_current_dir();
                    }
                    continue;
                }
                visited += 1;
                if dmd.file_type().is_file() {
                    bytes = bytes.saturating_add(dmd.len());
                    files += 1;
                }
            }
            if bytes >= 5 * 1024 * 1024 || (q_low.is_some() && bytes > 0) {
                let can_prop = agent_path_allowed(&child_str) && !is_installed_app_root(&child_str, &app_roots);
                rows.push((bytes, files, true, name, child_str, can_prop, mtime_label));
            }
        }
    }

    rows.sort_by(|a, b| b.0.cmp(&a.0));
    let items: Vec<Value> = rows
        .into_iter()
        .take(limit.clamp(1, 50))
        .map(|(bytes, files, is_dir, name, path, can_prop, last_modified)| {
            json!({
                "name": name,
                "path": if redact_on { redact(&path) } else { path },
                "kind": if is_dir { "dir" } else { "file" },
                "size": fmt_size(bytes),
                "mb": (to_mb(bytes) * 10.0).round() / 10.0,
                "files": files,
                "lastModified": last_modified,
                "canPropose": can_prop
            })
        })
        .collect();

    json!({
        "path": if redact_on { redact(&clean) } else { clean },
        "truncated": truncated,
        "items": items
    })
}

fn quick_disk_hotspots(whitelist: &[String], redact_on: bool) -> Value {
    let mut spots = serde_json::Map::new();
    for (label, raw) in [
        ("C_root", r"C:\"),
        ("UserProfile", "%USERPROFILE%"),
        ("LocalAppData", "%LOCALAPPDATA%"),
        ("AppData", "%APPDATA%"),
        ("ProgramData", "%PROGRAMDATA%"),
    ] {
        spots.insert(label.into(), inspect_directory_json(raw, 10, None, whitelist, redact_on));
    }
    Value::Object(spots)
}

fn installed_app_roots() -> std::collections::HashSet<String> {
    win::installed_apps()
        .into_iter()
        .filter_map(|a| validate_local_abs_path(a.location.trim()).ok())
        .map(|p| p.trim_end_matches('\\').to_ascii_lowercase())
        .filter(|p| p.len() > 3)
        .collect()
}

pub fn installed_app_roots_pub() -> std::collections::HashSet<String> {
    installed_app_roots()
}

/// 双向重叠检测：既拦截位于已安装软件内部的子目录，也拦截包含已安装软件的上级父目录（防递归误删软件本体）
pub fn is_installed_app_root(clean_path: &str, app_roots: &std::collections::HashSet<String>) -> bool {
    let low = clean_path.trim_end_matches('\\').to_ascii_lowercase();
    app_roots
        .iter()
        .any(|r| path_has_component_prefix(&low, r) || path_has_component_prefix(r, &low))
}

fn propose_items(args: &Value, whitelist: &[String], redact_on: bool, out: &mut Vec<Proposal>) -> Value {
    let roots = installed_app_roots();
    propose_items_with_roots(args, whitelist, redact_on, &roots, out)
}

fn propose_items_with_roots(
    args: &Value,
    whitelist: &[String],
    redact_on: bool,
    app_roots: &std::collections::HashSet<String>,
    out: &mut Vec<Proposal>,
) -> Value {
    let empty = vec![];
    let items = args.get("items").and_then(|a| a.as_array()).unwrap_or(&empty);
    let mut rejected: Vec<Value> = vec![];

    for it in items.iter() {
        let name = it.get("name").and_then(|s| s.as_str()).unwrap_or("").trim().to_string();
        let raw_input = it.get("path").and_then(|s| s.as_str()).unwrap_or("").trim();
        let raw_path = restore_redacted_placeholders(raw_input);
        let display_path = if redact_on { redact(&raw_path) } else { raw_path.clone() };
        let risk_raw = it.get("risk").and_then(|s| s.as_str()).unwrap_or("caution");
        let reason = it.get("reason").and_then(|s| s.as_str()).unwrap_or("").trim().to_string();

        if name.is_empty() || raw_path.is_empty() {
            rejected.push(json!({"path": display_path, "why": "缺少名称或路径"}));
            continue;
        }
        let path = match validate_local_abs_path(&raw_path) {
            Ok(c) => c,
            Err(why) => {
                rejected.push(json!({"path": display_path, "why": why}));
                continue;
            }
        };
        if let Some(r) = exec::forbidden_reason(&path) {
            rejected.push(json!({"path": display_path, "why": r}));
            continue;
        }
        if is_installed_app_root(&path, app_roots) {
            rejected.push(json!({"path": display_path, "why": "这是已安装软件的本体目录，请前往左侧「卸载与搬家」卸载"}));
            continue;
        }
        if !agent_path_allowed(&path) {
            rejected.push(json!({"path": display_path, "why": "命中个人资料库、同步盘、重解析点或层级过浅，禁止建议"}));
            continue;
        }
        let p = Path::new(&path);
        if !p.exists() || has_reparse_ancestor_or_self(p) {
            rejected.push(json!({"path": display_path, "why": "路径不存在或包含重解析点"}));
            continue;
        }
        if is_whitelisted(p, whitelist) {
            rejected.push(json!({"path": display_path, "why": "命中用户白名单"}));
            continue;
        }

        let mut files: Vec<(std::path::PathBuf, u64)> = Vec::new();
        let Ok(md) = std::fs::symlink_metadata(p) else {
            rejected.push(json!({"path": display_path, "why": "无法读取路径元数据"}));
            continue;
        };
        if md.file_type().is_file() {
            if exec::verify_regular_file_for_delete(&path, whitelist, None).is_ok() {
                files.push((p.to_path_buf(), md.len()));
            }
        } else if md.file_type().is_dir() {
            walk_files(p, &Filter::All, 8, whitelist, &mut files);
        }
        if files.is_empty() {
            rejected.push(json!({"path": display_path, "why": "没有可处理的普通文件"}));
            continue;
        }

        let bytes: u64 = files.iter().map(|(_, b)| *b).sum();
        let risk = match risk_raw {
            "safe" | "suggest" => "suggest",
            _ => "caution",
        };
        let norm_new = path.to_lowercase();
        if out.iter().any(|x| x.path.to_lowercase() == norm_new) {
            continue;
        }
        out.push(Proposal {
            id: format!("agent_{}", &random_token_hex()[..12]),
            name,
            path,
            tot: fmt_size(bytes),
            mb: to_mb(bytes),
            files: files.len() as u64,
            risk: risk.to_string(),
            why: if reason.is_empty() {
                "AI 推荐 · 请核对路径后按需清理".into()
            } else {
                format!("AI 推荐 · {}", reason)
            },
        });
    }

    json!({
        "accepted": out.len(),
        "rejected": rejected,
        "note": "通过校验的建议已出现在左侧「AI 推荐」分类，默认不勾选"
    })
}

fn scan_summary(scan: &Option<ScanResult>, redact_on: bool) -> Value {
    let Some(s) = scan else {
        return json!({"error":"尚未扫描，请先让用户点击扫描"});
    };
    let cats: Vec<Value> = s
        .categories
        .iter()
        .map(|c| {
            let items: Vec<Value> = c
                .items
                .iter()
                .map(|i| {
                    json!({
                        "id": i.id,
                        "name": i.name,
                        "size": i.tot,
                        "risk": i.risk,
                        "path": if redact_on { redact(&i.path) } else { i.path.clone() },
                        "pending": i.pending
                    })
                })
                .collect();
            json!({"category": c.name, "items": items})
        })
        .collect();
    json!({
        "totalCleanable": format!("{:.2} GB", s.total_mb / 1024.0),
        "defaultChecked": format!("{:.2} GB", s.default_mb / 1024.0),
        "categories": cats
    })
}

fn item_detail(scan: &Option<ScanResult>, id: &str, redact_on: bool) -> Value {
    let Some(s) = scan else {
        return json!({"error":"尚未扫描"});
    };
    for c in &s.categories {
        for i in &c.items {
            if i.id == id {
                return json!({
                    "id": i.id,
                    "category": c.name,
                    "name": i.name,
                    "size": i.tot,
                    "files": i.files,
                    "risk": i.risk,
                    "path": if redact_on { redact(&i.path) } else { i.path.clone() },
                    "lastModified": i.acc,
                    "why": i.why,
                    "samples": i.samples.iter().map(|x| if redact_on { redact(x) } else { x.clone() }).collect::<Vec<_>>()
                });
            }
        }
    }
    json!({"error": format!("没有 id 为 {} 的条目", id)})
}

fn apps_json(limit: usize, query: Option<&str>, redact_on: bool) -> Value {
    let apps: Vec<AppInfo> = win::installed_apps();
    let q_low = query
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let filtered: Vec<&AppInfo> = apps
        .iter()
        .filter(|a| match q_low {
            Some(ref q) => {
                a.name.to_ascii_lowercase().contains(q)
                    || a.publisher.to_ascii_lowercase().contains(q)
            }
            None => true,
        })
        .collect();
    let list: Vec<Value> = filtered
        .iter()
        .take(limit)
        .map(|a| {
            json!({
                "id": a.id,
                "name": a.name,
                "publisher": a.publisher,
                "version": a.version,
                "size": a.size_text,
                "source": a.source,
                "location": if redact_on { redact(&a.location) } else { a.location.clone() },
                "canMove": a.can_move,
                "canUninstall": a.can_uninstall,
                "uninstallHint": a.uninstall_hint,
                "isJunction": a.is_junction,
                "reason": a.reason
            })
        })
        .collect();
    json!({ "totalInstalled": apps.len(), "matched": filtered.len(), "apps": list })
}

fn propose_uninstall_with_list(
    args: &Value,
    installed: &[AppInfo],
    out: &mut Vec<UninstallProposal>,
) -> Value {
    let empty = vec![];
    let items = args.get("items").and_then(|a| a.as_array()).unwrap_or(&empty);
    let mut rejected = Vec::new();
    let mut added = 0usize;

    for it in items.iter().take(8) {
        let app_id = it.get("appId").and_then(|s| s.as_str()).unwrap_or("").trim();
        let name = it.get("name").and_then(|s| s.as_str()).unwrap_or("").trim();
        let reason = it.get("reason").and_then(|s| s.as_str()).unwrap_or("").trim();

        let matched = if !app_id.is_empty() {
            installed.iter().find(|a| a.id == app_id).filter(|a| {
                // 若同时传了 appId 与 name，必须一致（或互含），防止模型把 A 软件的理由贴到 B 软件的 ID 上
                if name.is_empty() {
                    true
                } else {
                    let an = a.name.to_ascii_lowercase();
                    let nn = name.to_ascii_lowercase();
                    an == nn || an.contains(&nn) || nn.contains(&an)
                }
            })
        } else if !name.is_empty() {
            let exact: Vec<&AppInfo> = installed
                .iter()
                .filter(|a| a.name.eq_ignore_ascii_case(name))
                .collect();
            if exact.len() == 1 {
                Some(exact[0])
            } else {
                None
            }
        } else {
            None
        };

        let Some(app) = matched else {
            rejected.push(json!({
                "name": if name.is_empty() { app_id } else { name },
                "why": "未在当前系统已安装软件列表中找到唯一匹配项"
            }));
            continue;
        };
        if out.iter().any(|x| x.app_id == app.id) {
            continue;
        }
        out.push(UninstallProposal {
            app_id: app.id.clone(),
            name: app.name.clone(),
            publisher: app.publisher.clone(),
            size_text: app.size_text.clone(),
            source: app.source.clone(),
            location: app.location.clone(),
            can_uninstall: app.can_uninstall,
            uninstall_hint: app.uninstall_hint.clone(),
            reason: if reason.is_empty() {
                "AI 判断平时不用可安全移除，点击后将由你确认并调用官方卸载入口".into()
            } else {
                reason.to_string()
            },
        });
        added += 1;
    }

    json!({
        "accepted": added,
        "total": out.len(),
        "rejected": rejected,
        "note": "已在本条回复下方生成官方卸载卡片，用户确认点击后将统一走安全卸载接口"
    })
}

fn propose_uninstall_apps(args: &Value, out: &mut Vec<UninstallProposal>) -> Value {
    let installed = win::installed_apps();
    propose_uninstall_with_list(args, &installed, out)
}

fn startup_json(redact_on: bool) -> Value {
    let list: Vec<Value> = organize::list_startup_items()
        .into_iter()
        .take(50)
        .map(|s| {
            json!({
                "name": s.name,
                "scope": s.scope,
                "kind": s.kind,
                "enabled": s.enabled,
                "targetExists": s.target_exists,
                "executable": summarize_startup_exe(&s.command, redact_on)
            })
        })
        .collect();
    json!({ "count": list.len(), "items": list })
}

fn moves_json(redact_on: bool) -> Value {
    let list: Vec<Value> = mover::list_records()
        .into_iter()
        .map(|m| {
            json!({
                "appName": m.app_name,
                "size": fmt_size(m.bytes),
                "status": m.status,
                "backupExists": m.backup_exists,
                "junctionValid": m.junction_valid,
                "sourcePath": if redact_on { redact(&m.source_path) } else { m.source_path },
                "targetPath": if redact_on { redact(&m.target_path) } else { m.target_path }
            })
        })
        .collect();
    json!({ "count": list.len(), "records": list })
}

fn disks_json() -> Value {
    let d: Vec<DiskInfo> = win::disks();
    json!(d)
}

fn run_tool(
    name: &str,
    args: &Value,
    scan_slot: &mut Option<ScanResult>,
    scan_changed: &mut bool,
    st: &Settings,
    proposals: &mut Vec<Proposal>,
    uninstalls: &mut Vec<UninstallProposal>,
) -> String {
    let redact_on = st.redact_paths;
    let v = match name {
        "get_scan_summary" => {
            let force = args.get("rescan").and_then(|b| b.as_bool()).unwrap_or(false);
            if scan_slot.is_none() || force {
                let fresh = scan::run_scan_with_rules(
                    &|_, _, _| {},
                    st.scan_big_files,
                    st.whitelist.clone(),
                    st.custom_rules.clone(),
                );
                *scan_slot = Some(fresh);
                *scan_changed = true;
            }
            scan_summary(scan_slot, redact_on)
        }
        "inspect_directory" => {
            let path = args.get("path").and_then(|s| s.as_str()).unwrap_or("");
            let limit = args.get("limit").and_then(|n| n.as_u64()).unwrap_or(15) as usize;
            let query = args.get("query").and_then(|s| s.as_str());
            inspect_directory_json(path, limit, query, &st.whitelist, redact_on)
        }
        "get_item_detail" => {
            let id = args.get("id").and_then(|s| s.as_str()).unwrap_or("");
            item_detail(scan_slot, id, redact_on)
        }
        "list_installed_apps" => {
            let limit = args.get("limit").and_then(|n| n.as_u64()).unwrap_or(25) as usize;
            let query = args.get("query").and_then(|s| s.as_str());
            apps_json(limit.clamp(1, 80), query, redact_on)
        }
        "disk_usage" => disks_json(),
        "list_startup_items" => startup_json(redact_on),
        "list_move_records" => moves_json(redact_on),
        "propose_cleanup_items" => propose_items(args, &st.whitelist, redact_on, proposals),
        "propose_uninstall_apps" => propose_uninstall_apps(args, uninstalls),
        other => json!({"error": format!("未知工具 {}", other)}),
    };
    let out = v.to_string();
    if redact_on { redact(&out) } else { out }
}

async fn pick_model(base: &str, key: &str) -> Result<String, String> {
    let p = crate::agents::probe(base, key).await;
    if !p.ok {
        return Err(p.error);
    }
    p.models
        .iter()
        .find(|m| m.tools)
        .or_else(|| p.models.first())
        .map(|m| m.id.clone())
        .ok_or_else(|| "该端点没有可用模型".to_string())
}

#[derive(Default)]
struct AccToolCall {
    id: String,
    name: String,
    arguments: String,
}

async fn read_turn_response<F>(
    resp: reqwest::Response,
    on_delta: &mut F,
) -> Result<(String, Vec<Value>), String>
where
    F: FnMut(&str),
{
    let is_sse = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .map(|s| s.to_lowercase().contains("text/event-stream"))
        .unwrap_or(false);

    if !is_sse {
        let mut raw = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| format!("响应读取中断：{}", e))?;
            if raw.len().saturating_add(bytes.len()) > MAX_HTTP_RESPONSE_BYTES {
                return Err("模型响应体积超过 8 MB 上限，已中止读取".into());
            }
            raw.extend_from_slice(&bytes);
        }
        let v: Value = serde_json::from_slice(&raw).map_err(|e| format!("响应解析失败：{}", e))?;
        if let Some(err) = v.get("error") {
            let detail = err
                .get("message")
                .and_then(|m| m.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| err.to_string());
            return Err(format!("模型接口返回错误：{}", detail));
        }
        let Some(choice0) = v.get("choices").and_then(|c| c.get(0)) else {
            return Err("模型响应缺少有效的 choices 内容".into());
        };
        let msg = choice0.get("message").cloned().unwrap_or(json!({}));
        let content = msg
            .get("content")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string();
        if !content.is_empty() {
            on_delta(&content);
        }
        let calls = msg
            .get("tool_calls")
            .and_then(|t| t.as_array())
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .take(MAX_TOOL_CALLS)
            .collect();
        return Ok((content, calls));
    }

    let mut content = String::new();
    let mut tool_acc: Vec<AccToolCall> = Vec::new();
    let mut buf: Vec<u8> = Vec::new();
    let mut stream = resp.bytes_stream();
    let mut stream_done = false;
    let mut saw_finish = false;
    let mut total_bytes: usize = 0;

    while !stream_done {
        let Some(chunk) = stream.next().await else {
            break;
        };
        let bytes = chunk.map_err(|e| format!("流式读取中断：{}", e))?;
        total_bytes = total_bytes.saturating_add(bytes.len());
        if total_bytes > MAX_HTTP_RESPONSE_BYTES {
            return Err("模型流式响应超过 8 MB 上限，已中止读取".into());
        }
        if buf.len().saturating_add(bytes.len()) > MAX_SSE_LINE_BYTES {
            return Err("SSE 单行响应超过 4 MB 上限，已中止读取".into());
        }
        buf.extend_from_slice(&bytes);

        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line_bytes).trim().to_string();
            if line.is_empty() || !line.starts_with("data:") {
                continue;
            }
            let payload = line.trim_start_matches("data:").trim();
            if payload == "[DONE]" {
                stream_done = true;
                saw_finish = true;
                break;
            }
            let Ok(v) = serde_json::from_str::<Value>(payload) else {
                continue;
            };
            if let Some(err) = v.get("error") {
                let detail = err
                    .get("message")
                    .and_then(|m| m.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| err.to_string());
                return Err(format!("模型流式接口返回错误：{}", detail));
            }
            let choice0 = v.get("choices").and_then(|c| c.get(0));
            if let Some(fr) = choice0
                .and_then(|c| c.get("finish_reason"))
                .and_then(|f| f.as_str())
            {
                if !fr.is_empty() {
                    saw_finish = true;
                }
            }
            let Some(delta) = choice0.and_then(|c| c.get("delta")) else {
                continue;
            };

            if let Some(piece) = delta.get("content").and_then(|c| c.as_str()) {
                if !piece.is_empty() {
                    content.push_str(piece);
                    on_delta(piece);
                }
            }

            if let Some(tcs) = delta.get("tool_calls").and_then(|t| t.as_array()) {
                for tc in tcs {
                    let Some(idx_u64) = tc.get("index").and_then(|n| n.as_u64()).or(Some(0)) else {
                        continue;
                    };
                    if idx_u64 as usize >= MAX_TOOL_CALLS {
                        continue;
                    }
                    let idx = idx_u64 as usize;
                    while tool_acc.len() <= idx {
                        tool_acc.push(AccToolCall::default());
                    }
                    let slot = &mut tool_acc[idx];
                    if let Some(id) = tc.get("id").and_then(|s| s.as_str()) {
                        if slot.id.len() + id.len() <= 256 {
                            slot.id.push_str(id);
                        }
                    }
                    if let Some(func) = tc.get("function") {
                        if let Some(name) = func.get("name").and_then(|s| s.as_str()) {
                            if slot.name.len() + name.len() <= 128 {
                                slot.name.push_str(name);
                            }
                        }
                        if let Some(args) = func.get("arguments").and_then(|s| s.as_str()) {
                            if slot.arguments.len() + args.len() <= 512 * 1024 {
                                slot.arguments.push_str(args);
                            }
                        }
                    }
                }
            }
        }
    }

    if !saw_finish {
        return Err("模型流式响应在完成前意外中断，为安全起见未采纳本次不完整回答，请重试".into());
    }

    let calls: Vec<Value> = tool_acc
        .into_iter()
        .filter(|t| !t.name.trim().is_empty())
        .enumerate()
        .map(|(i, t)| {
            json!({
                "id": if t.id.is_empty() { format!("call_{}", i) } else { t.id },
                "type": "function",
                "function": {
                    "name": t.name.trim(),
                    "arguments": if t.arguments.trim().is_empty() { "{}".to_string() } else { t.arguments }
                }
            })
        })
        .collect();

    Ok((content, calls))
}

pub async fn chat(
    msgs: Vec<ChatMsg>,
    st: &Settings,
    scan: Option<ScanResult>,
) -> Result<ChatReply, String> {
    chat_stream(msgs, st, scan, |_, _, _| {}).await
}

struct TempDirGuard(std::path::PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = crate::util::safe_remove_dir_no_follow(&self.0);
    }
}

fn read_capped<R: std::io::Read>(mut r: R, limit: usize) -> Vec<u8> {
    use std::io::Read;
    let mut buf = Vec::new();
    let _ = r.by_ref().take(limit as u64).read_to_end(&mut buf);
    buf
}

#[repr(C)]
struct JobObjectBasicLimitInfo {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[repr(C)]
struct JobObjectExtendedLimitInfo {
    basic_limit_information: JobObjectBasicLimitInfo,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(
        lp_job_attributes: *const std::ffi::c_void,
        lp_name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn SetInformationJobObject(
        h_job: *mut std::ffi::c_void,
        job_object_information_class: u32,
        lp_job_object_information: *const std::ffi::c_void,
        cb_job_object_information_length: u32,
    ) -> i32;
    fn AssignProcessToJobObject(
        h_job: *mut std::ffi::c_void,
        h_process: *mut std::ffi::c_void,
    ) -> i32;
    fn TerminateJobObject(h_job: *mut std::ffi::c_void, u_exit_code: u32) -> i32;
    fn CloseHandle(h_object: *mut std::ffi::c_void) -> i32;
}

struct KillOnCloseJob(*mut std::ffi::c_void);
impl KillOnCloseJob {
    fn create_and_assign(proc_handle: *mut std::ffi::c_void) -> Option<Self> {
        const JOB_OBJECT_EXTENDED_LIMIT_INFO_CLASS: u32 = 9;
        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return None;
        }
        let mut info: JobObjectExtendedLimitInfo = unsafe { std::mem::zeroed() };
        info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok_set = unsafe {
            SetInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFO_CLASS,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JobObjectExtendedLimitInfo>() as u32,
            )
        };
        if ok_set == 0 || unsafe { AssignProcessToJobObject(job, proc_handle) } == 0 {
            unsafe {
                CloseHandle(job);
            }
            return None;
        }
        Some(Self(job))
    }

    fn terminate_all(&self) {
        if !self.0.is_null() {
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }
}
impl Drop for KillOnCloseJob {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn spawn_cli_stdin(
    bin: &Path,
    static_args: &[String],
    work_dir: &Path,
    prompt: &str,
    remove_claudecode: bool,
) -> Result<(i32, String, String), String> {
    use std::io::Write;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const MAX_CLI_OUT: usize = 4 * 1024 * 1024;

    let bin_str = bin.to_string_lossy().to_string();
    let is_cmd = bin_str.to_ascii_lowercase().ends_with(".cmd");
    let mut cmd = if is_cmd {
        let comspec = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into());
        let mut c = Command::new(comspec);
        let mut line = format!("\"{}\"", bin_str);
        for a in static_args {
            if a.chars().any(|ch| "&|<>^%!\"\r\n\0".contains(ch)) {
                return Err("命令行参数包含不受支持的特殊字符，已安全中止调用".into());
            }
            if a.is_empty() {
                line.push_str(" \"\"");
            } else if a.contains(' ') || a.contains('(') || a.contains(')') {
                line.push_str(&format!(" \"{}\"", a));
            } else {
                line.push(' ');
                line.push_str(a);
            }
        }
        c.arg("/D").arg("/S").arg("/C").raw_arg(format!("\"{}\"", line));
        c
    } else {
        let mut c = Command::new(bin);
        c.args(static_args);
        c
    };
    cmd.current_dir(work_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    if remove_claudecode {
        cmd.env_remove("CLAUDECODE");
    }

    let mut child = cmd.spawn().map_err(|e| format!("无法启动本地命令行 AI：{e}"))?;
    let job = KillOnCloseJob::create_and_assign(child.as_raw_handle() as *mut std::ffi::c_void);

    // 先起 stdout/stderr 读取线程，再异步写 stdin，防止大体积 prompt 阻塞管道造成死锁
    let out_handle = child.stdout.take().map(|r| std::thread::spawn(move || read_capped(r, MAX_CLI_OUT)));
    let err_handle = child.stderr.take().map(|r| std::thread::spawn(move || read_capped(r, 256 * 1024)));
    let prompt_bytes = prompt.as_bytes().to_vec();
    let in_handle = child.stdin.take().map(|mut stdin| {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&prompt_bytes);
        })
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(180);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    if let Some(ref j) = job {
                        j.terminate_all();
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("本地命令行 AI 响应超时（超过 180 秒），请稍后重试".into());
                }
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(e) => {
                if let Some(ref j) = job {
                    j.terminate_all();
                }
                return Err(format!("等待本地命令行 AI 退出失败：{e}"));
            }
        }
    };
    // 主进程退出后回收同 Job 内可能仍占着 stdout/stderr 管道的孤儿孙进程，避免 join 永久卡死
    if let Some(ref j) = job {
        j.terminate_all();
    }
    if let Some(h) = in_handle {
        let _ = h.join();
    }
    let stdout = out_handle
        .and_then(|h| h.join().ok())
        .map(|b| String::from_utf8_lossy(&b).to_string())
        .unwrap_or_default();
    let stderr = err_handle
        .and_then(|h| h.join().ok())
        .map(|b| String::from_utf8_lossy(&b).to_string())
        .unwrap_or_default();
    Ok((status.code().unwrap_or(-1), stdout, stderr))
}

const MAX_IMAGES_PER_MSG: usize = 4;
const MAX_IMAGE_DATA_URL_LEN: usize = 6 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024 + 512 * 1024;
const MAX_HISTORY_IMAGE_TURNS: usize = 2;

fn decode_base64_strict(input: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity((input.len() / 4).saturating_mul(3).min(max_bytes));
    let mut quad = [0u8; 4];
    let mut qlen = 0usize;
    let mut pad = 0usize;
    for b in input.bytes() {
        if matches!(b, b' ' | b'\r' | b'\n' | b'\t') {
            continue;
        }
        if pad > 0 && b != b'=' {
            return Err("图片数据编码无效".into());
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pad += 1;
                if pad > 2 || qlen < 2 {
                    return Err("图片数据填充无效".into());
                }
                0
            }
            _ => return Err("图片数据包含非法字符".into()),
        };
        quad[qlen] = val;
        qlen += 1;
        if qlen == 4 {
            let n = (quad[0] as u32) << 18
                | (quad[1] as u32) << 12
                | (quad[2] as u32) << 6
                | (quad[3] as u32);
            let emit_n = 3 - pad;
            if out.len() + emit_n > max_bytes {
                return Err("单张图片体积超过上限（约 4 MB），请压缩后再发".into());
            }
            out.push(((n >> 16) & 0xff) as u8);
            if pad < 2 {
                out.push(((n >> 8) & 0xff) as u8);
            }
            if pad == 0 {
                out.push((n & 0xff) as u8);
            }
            qlen = 0;
        }
    }
    if qlen != 0 || out.is_empty() {
        return Err("图片数据不完整".into());
    }
    Ok(out)
}

fn image_magic_matches(ext: &str, bytes: &[u8]) -> bool {
    match ext {
        "png" => bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "jpg" => bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF,
        "webp" => bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        "gif" => bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a"),
        _ => false,
    }
}

/// 严格校验前端传入的图片 Data URL（仅放行 PNG/JPEG/WEBP/GIF 且校验文件魔数，拒绝任意路径或超大载荷）
fn parse_image_data_url(raw: &str) -> Result<(&'static str, &'static str, Vec<u8>), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_IMAGE_DATA_URL_LEN {
        return Err("单张图片体积超过上限或内容为空".into());
    }
    let Some((header, b64)) = trimmed.split_once(',') else {
        return Err("图片格式无效（仅支持截图或本地图片上传）".into());
    };
    let h_low = header.to_ascii_lowercase();
    let (mime, ext) = match h_low.as_str() {
        "data:image/png;base64" => ("image/png", "png"),
        "data:image/jpeg;base64" | "data:image/jpg;base64" => ("image/jpeg", "jpg"),
        "data:image/webp;base64" => ("image/webp", "webp"),
        "data:image/gif;base64" => ("image/gif", "gif"),
        _ => return Err("仅支持 PNG、JPG、WEBP 或 GIF 图片".into()),
    };
    let bytes = decode_base64_strict(b64, MAX_IMAGE_BYTES)?;
    if !image_magic_matches(ext, &bytes) {
        return Err("文件内容与图片格式不匹配，已拒绝发送".into());
    }
    Ok((mime, ext, bytes))
}

fn validate_msg_images(raw_list: &[String]) -> Result<Vec<(String, &'static str, Vec<u8>)>, String> {
    if raw_list.len() > MAX_IMAGES_PER_MSG {
        return Err(format!("单条消息最多附加 {} 张图片", MAX_IMAGES_PER_MSG));
    }
    let mut out = Vec::with_capacity(raw_list.len());
    for raw in raw_list {
        let (mime, ext, bytes) = parse_image_data_url(raw)?;
        let payload = raw.trim().split_once(',').map(|(_, b)| b).unwrap_or("");
        let normalized_url = format!("data:{};base64,{}", mime, payload);
        out.push((normalized_url, ext, bytes));
    }
    Ok(out)
}

fn build_http_user_content(text: &str, data_urls: &[String]) -> Value {
    if data_urls.is_empty() {
        return json!(text);
    }
    let label = if text.trim().is_empty() {
        "请分析附图内容，如涉及可安全清理的真实本地路径请先核实再提交。"
    } else {
        text
    };
    let mut parts = vec![json!({ "type": "text", "text": label })];
    for url in data_urls {
        parts.push(json!({
            "type": "image_url",
            "image_url": { "url": url }
        }));
    }
    Value::Array(parts)
}

async fn run_codex_readonly(
    bin: std::path::PathBuf,
    prompt: String,
    images: Vec<(&'static str, Vec<u8>)>,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let work_dir = std::env::temp_dir().join(format!("cleaner-ai-ro-{}", random_token_hex()));
        std::fs::create_dir(&work_dir).map_err(|e| format!("创建只读工作目录失败：{e}"))?;
        let _guard = TempDirGuard(work_dir.clone());
        let out_file = work_dir.join("last-msg.txt");
        let mut args = vec![
            "exec".into(),
            "--sandbox".into(),
            "read-only".into(),
            "--skip-git-repo-check".into(),
            "--ephemeral".into(),
            "--color".into(),
            "never".into(),
            "-C".into(),
            work_dir.to_string_lossy().to_string(),
            "-o".into(),
            out_file.to_string_lossy().to_string(),
        ];
        for (idx, (ext, bytes)) in images.into_iter().take(MAX_IMAGES_PER_MSG).enumerate() {
            let img_path = work_dir.join(format!("shot_{idx}.{ext}"));
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&img_path)
                .map_err(|e| format!("写入临时截图失败：{e}"))?;
            f.write_all(&bytes).map_err(|e| format!("写入临时截图失败：{e}"))?;
            args.push("-i".into());
            args.push(img_path.to_string_lossy().to_string());
        }
        args.push("-".into());
        let (code, stdout, stderr) = spawn_cli_stdin(&bin, &args, &work_dir, &prompt, false)?;
        let saved = std::fs::read_to_string(&out_file).unwrap_or_default();
        let text = if !saved.trim().is_empty() {
            saved.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        if code != 0 {
            let hint = stderr.trim().chars().take(240).collect::<String>();
            return Err(if hint.is_empty() {
                format!("Codex CLI 执行异常（退出码 {code}），请确认本机已完成登录并重试")
            } else {
                format!("Codex CLI 返回错误（退出码 {code}）：{hint}")
            });
        }
        Ok(text)
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn run_claude_readonly(bin: std::path::PathBuf, prompt: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let work_dir = std::env::temp_dir().join(format!("cleaner-ai-ro-{}", random_token_hex()));
        std::fs::create_dir(&work_dir).map_err(|e| format!("创建只读工作目录失败：{e}"))?;
        let _guard = TempDirGuard(work_dir.clone());
        let args = vec![
            "-p".into(),
            "--output-format".into(),
            "text".into(),
            "--tools".into(),
            String::new(),
            "--permission-mode".into(),
            "plan".into(),
            "--no-session-persistence".into(),
        ];
        let (code, stdout, stderr) = spawn_cli_stdin(&bin, &args, &work_dir, &prompt, true)?;
        let text = stdout.trim().to_string();
        if code != 0 {
            let hint = stderr.trim().chars().take(240).collect::<String>();
            return Err(if hint.is_empty() {
                format!("Claude Code 执行异常（退出码 {code}），请确认本机已完成登录并重试")
            } else {
                format!("Claude Code 返回错误（退出码 {code}）：{hint}")
            });
        }
        Ok(text)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn build_cli_prompt(
    msgs: &[ChatMsg],
    scan_slot: &mut Option<ScanResult>,
    scan_changed: &mut bool,
    st: &Settings,
) -> String {
    let redact_on = st.redact_paths;
    if scan_slot.is_none() {
        let fresh = scan::run_scan_with_rules(
            &|_, _, _| {},
            st.scan_big_files,
            st.whitelist.clone(),
            st.custom_rules.clone(),
        );
        *scan_slot = Some(fresh);
        *scan_changed = true;
    }
    let snapshot = json!({
        "disks": disks_json(),
        "scan": scan_summary(scan_slot, redact_on),
        "diskHotspots": quick_disk_hotspots(&st.whitelist, redact_on),
        "installedApps": apps_json(40, None, redact_on),
        "startupItems": startup_json(redact_on),
        "moveRecords": moves_json(redact_on),
    });
    let mut out = String::new();
    out.push_str(SYSTEM);
    out.push_str("\n重要：本轮你处于纯文本只读分析模式，请直接基于下方已采集的本机快照与 diskHotspots（各目录占用前 10 项，含 canPropose 标记）回答，不要执行系统命令、不要修改任何文件。");
    out.push_str(CLI_PROPOSAL_GUIDE);
    out.push_str("\n\n=== 本机只读快照 ===\n");
    out.push_str(&snapshot.to_string());
    out.push_str("\n\n=== 对话记录 ===\n");
    let start = msgs.len().saturating_sub(10);
    for m in &msgs[start..] {
        let who = if m.role == "assistant" { "助手" } else { "用户" };
        let body = if redact_on { redact(&m.content) } else { m.content.clone() };
        out.push_str(who);
        out.push_str("：");
        out.push_str(&body);
        if !m.images.is_empty() {
            out.push_str(&format!("\n[附带 {} 张截图]", m.images.len().min(MAX_IMAGES_PER_MSG)));
        }
        out.push_str("\n\n");
    }
    out.push_str("助手：");
    out
}

fn parse_proposal_json_array(raw: &str) -> Vec<Value> {
    let try_parse = |s: &str| -> Option<Vec<Value>> {
        let v = serde_json::from_str::<Value>(s.trim()).ok()?;
        if let Some(arr) = v.as_array() {
            return Some(arr.clone());
        }
        v.get("items").and_then(|a| a.as_array()).cloned()
    };
    if let Some(arr) = try_parse(raw) {
        return arr;
    }
    // 尝试提取任意 fenced 代码块中的 JSON
    let mut rest = raw;
    while let Some(open) = rest.find("```") {
        let after = &rest[open + 3..];
        let Some(nl) = after.find('\n') else { break };
        let body = &after[nl + 1..];
        let Some(close) = body.find("```") else { break };
        if let Some(arr) = try_parse(&body[..close]) {
            return arr;
        }
        rest = &body[close + 3..];
    }
    // 最后回退匹配最外层 JSON 数组
    if let (Some(l), Some(r)) = (raw.find('['), raw.rfind(']')) {
        if r > l {
            if let Some(arr) = try_parse(&raw[l..=r]) {
                return arr;
            }
        }
    }
    vec![]
}

fn strip_fenced_block(raw: &str, marker: &str) -> (String, Vec<Value>) {
    let Some(start) = raw.find(marker) else {
        return (raw.to_string(), vec![]);
    };
    let after = &raw[start + marker.len()..];
    let Some(nl) = after.find('\n') else {
        return (raw.to_string(), vec![]);
    };
    let body = &after[nl + 1..];
    let Some(close) = body.find("```") else {
        return (raw.to_string(), vec![]);
    };
    let items = parse_proposal_json_array(&body[..close]);
    let mut cleaned = String::new();
    cleaned.push_str(raw[..start].trim_end());
    let tail = body[close + 3..].trim();
    if !tail.is_empty() {
        if !cleaned.is_empty() {
            cleaned.push_str("\n\n");
        }
        cleaned.push_str(tail);
    }
    (cleaned, items)
}

fn strip_fenced_proposals(raw: &str) -> (String, Vec<Value>) {
    strip_fenced_block(raw, "```cleaner-proposals")
}

fn strip_fenced_uninstalls(raw: &str) -> (String, Vec<Value>) {
    strip_fenced_block(raw, "```cleaner-uninstall")
}

async fn http_single_completion(
    base_url: &str,
    api_key: &str,
    preferred_model: &str,
    system: &str,
    user: &str,
    low_effort: bool,
) -> Result<String, String> {
    let base = base_url.trim_end_matches('/');
    validate_endpoint_url(base)?;
    let model = if preferred_model.trim().is_empty() {
        pick_model(base, api_key).await?
    } else {
        preferred_model.trim().to_string()
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(90))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let send_once = |with_effort: bool| {
        let mut body = json!({
            "model": model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user}
            ],
            "stream": false
        });
        if with_effort {
            body["reasoning_effort"] = json!("low");
        }
        let mut req = client.post(format!("{}/chat/completions", base));
        if !api_key.trim().is_empty() {
            req = req.bearer_auth(api_key.trim());
        }
        req.json(&body).send()
    };
    let mut resp = send_once(low_effort).await.map_err(|e| format!("请求失败：{e}"))?;
    if low_effort && resp.status().as_u16() == 400 {
        resp = send_once(false).await.map_err(|e| format!("请求失败：{e}"))?;
    }
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let txt = resp.text().await.unwrap_or_default();
        return Err(format!("HTTP {code} · {}", txt.chars().take(180).collect::<String>()));
    }
    let v = resp.json::<Value>().await.map_err(|e| format!("解析模型响应失败：{e}"))?;
    Ok(v.get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string())
}

fn short_path_label(p: &str) -> String {
    let trimmed = p.trim_end_matches('\\');
    let parts: Vec<&str> = trimmed.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 2 {
        format!("{}\\{}", parts[parts.len() - 2], parts[parts.len() - 1])
    } else {
        trimmed.to_string()
    }
}

/// 从已有 AI 分析气泡中提取可安全直接删除的路径，并走全套后端守卫与体积实测
pub async fn extract_proposals_from_text(
    reply_text: &str,
    st: &Settings,
) -> Result<ExtractProposalsResult, String> {
    let trimmed = reply_text.trim();
    if trimmed.is_empty() {
        return Ok(ExtractProposalsResult {
            proposals: vec![],
            rejected_count: 0,
            rejected_reasons: vec![],
            has_app_root: false,
            message: "这条消息没有可供提取的内容".into(),
        });
    }
    let (_, mut raw_items) = strip_fenced_proposals(trimmed);
    if raw_items.is_empty() {
        let payload = if st.redact_paths { redact(trimmed) } else { trimmed.to_string() };
        let user_prompt = format!("待提取的分析文本：\n\n{payload}");
        let raw_out = match agents::resolve_provider(st).await? {
            ResolvedProvider::Offline { reason } => return Err(reason),
            ResolvedProvider::Http { id, base_url, api_key } => {
                let model = if id == "custom" || id == "ollama" {
                    st.model.as_str()
                } else {
                    ""
                };
                http_single_completion(&base_url, &api_key, model, EXTRACT_SYSTEM, &user_prompt, false)
                    .await?
            }
            ResolvedProvider::CodexCli { bin, .. } => {
                let full = format!("{EXTRACT_SYSTEM}\n\n{user_prompt}");
                run_codex_readonly(bin, full, Vec::new()).await?
            }
            ResolvedProvider::ClaudeCli { bin } => {
                let full = format!("{EXTRACT_SYSTEM}\n\n{user_prompt}");
                run_claude_readonly(bin, full).await?
            }
        };
        raw_items = parse_proposal_json_array(&raw_out);
    }

    let whitelist = st.whitelist.clone();
    let redact_on = st.redact_paths;
    let mentions_program_files = trimmed.to_ascii_lowercase().contains("program files");
    let (proposals, rejected_count, rejected_reasons, mut has_app_root) =
        tokio::task::spawn_blocking(move || {
            let mut accepted = Vec::new();
            let summary =
                propose_items(&json!({ "items": raw_items }), &whitelist, redact_on, &mut accepted);
            let rej = summary
                .get("rejected")
                .and_then(|r| r.as_array())
                .cloned()
                .unwrap_or_default();
            let app_root = rej.iter().any(|x| {
                x.get("why")
                    .and_then(|w| w.as_str())
                    .map(|w| w.contains("卸载与搬家"))
                    .unwrap_or(false)
            });
            let reasons: Vec<String> = rej
                .iter()
                .take(3)
                .map(|x| {
                    let p = x.get("path").and_then(|v| v.as_str()).unwrap_or("");
                    let w = x.get("why").and_then(|v| v.as_str()).unwrap_or("未通过安全校验");
                    if p.is_empty() {
                        w.to_string()
                    } else {
                        format!("{}：{}", short_path_label(p), w)
                    }
                })
                .collect();
            (accepted, rej.len(), reasons, app_root)
        })
        .await
        .map_err(|e| e.to_string())?;
    if proposals.is_empty() && mentions_program_files {
        has_app_root = true;
    }

    let message = if !proposals.is_empty() {
        format!("已加入左侧「AI 推荐」（{} 项，默认未勾选）", proposals.len())
    } else if rejected_count > 0 {
        format!("有 {} 条路径未通过安全核验，未加入直接清理列表：", rejected_count)
    } else if has_app_root {
        "这条回复里的路径主要是已安装软件本体，不能直接删文件夹；可前往左侧「卸载与搬家」卸载或搬家。".into()
    } else {
        "这条回复里没有可直接安全删除的缓存路径；可以点下方「深挖 C 盘能删的」让 AI 深入扫描目录。".into()
    };
    Ok(ExtractProposalsResult {
        proposals,
        rejected_count,
        rejected_reasons,
        has_app_root,
        message,
    })
}

pub async fn chat_stream<F>(
    msgs: Vec<ChatMsg>,
    st: &Settings,
    scan: Option<ScanResult>,
    mut emit: F,
) -> Result<ChatReply, String>
where
    F: FnMut(&str, &str, &str),
{
    let mut scan_slot = scan;
    let mut scan_changed = false;
    let (provider_id, base, api_key) = match agents::resolve_provider(st).await? {
        ResolvedProvider::Offline { reason } => {
            emit("delta", &reason, "");
            emit("done", "", "");
            return Ok(ChatReply {
                content: reason,
                tools: vec![],
                offline: true,
                model: String::new(),
                provider: "offline".into(),
                proposals: vec![],
                uninstall_proposals: vec![],
                updated_scan: None,
            });
        }
        ResolvedProvider::CodexCli { bin, default_model } => {
            // 仅附带当前最新一条用户消息的图片，避免历史旧截图在后续纯文本对话里反复发送
            let cli_images: Vec<(&'static str, Vec<u8>)> = match msgs
                .iter()
                .rev()
                .find(|m| m.role == "user")
                .filter(|m| !m.images.is_empty())
            {
                Some(m) => validate_msg_images(&m.images)?
                    .into_iter()
                    .map(|(_, ext, bytes)| (ext, bytes))
                    .collect(),
                None => Vec::new(),
            };
            let label = if default_model.is_empty() {
                "Codex CLI".to_string()
            } else {
                default_model
            };
            emit("tool", "cli_snapshot", &label);
            let st_clone = st.clone();
            let msgs_clone = msgs.clone();
            let (prompt, next_scan, changed) = tokio::task::spawn_blocking(move || {
                let mut sc = scan_slot;
                let mut ch = false;
                let p = build_cli_prompt(&msgs_clone, &mut sc, &mut ch, &st_clone);
                (p, sc, ch)
            })
            .await
            .map_err(|e| e.to_string())?;
            emit("tool", "codex_cli", &label);
            let raw = run_codex_readonly(bin, prompt, cli_images).await?;
            let (content0, raw_items) = strip_fenced_proposals(&raw);
            let (content, raw_uninst) = strip_fenced_uninstalls(&content0);
            let mut proposals = Vec::new();
            let mut uninstall_proposals = Vec::new();
            if !raw_items.is_empty() || !raw_uninst.is_empty() {
                let wl = st.whitelist.clone();
                let redact_on = st.redact_paths;
                let pair = tokio::task::spawn_blocking(move || {
                    let mut out = Vec::new();
                    let mut u_out = Vec::new();
                    if !raw_items.is_empty() {
                        propose_items(&json!({ "items": raw_items }), &wl, redact_on, &mut out);
                    }
                    if !raw_uninst.is_empty() {
                        propose_uninstall_apps(&json!({ "items": raw_uninst }), &mut u_out);
                    }
                    (out, u_out)
                })
                .await
                .map_err(|e| e.to_string())?;
                proposals = pair.0;
                uninstall_proposals = pair.1;
            }
            let final_text = if content.trim().is_empty() {
                "（Codex 没有返回内容）".into()
            } else {
                content
            };
            emit("delta", &final_text, &label);
            emit("done", "", &label);
            return Ok(ChatReply {
                content: final_text,
                tools: vec!["cli_snapshot".into()],
                offline: false,
                model: label,
                provider: "codex".into(),
                proposals,
                uninstall_proposals,
                updated_scan: if changed { next_scan } else { None },
            });
        }
        ResolvedProvider::ClaudeCli { bin } => {
            let latest_has_img = msgs
                .last()
                .map(|m| m.role == "user" && !m.images.is_empty())
                .unwrap_or(false);
            if latest_has_img {
                let msg = "当前连接的 Claude Code 只读命令行模式暂不支持直接接收图片附件。你可以在「设置 → AI 助手」切换到 Codex CLI 或支持识图的接口模型，或者直接把截图里的文件夹路径/网站域名粘贴发给我。".to_string();
                emit("delta", &msg, "Claude Code");
                emit("done", "", "Claude Code");
                return Ok(ChatReply {
                    content: msg,
                    tools: vec![],
                    offline: false,
                    model: "Claude Code".into(),
                    provider: "claude".into(),
                    proposals: vec![],
                    uninstall_proposals: vec![],
                    updated_scan: None,
                });
            }
            let label = "Claude Code".to_string();
            emit("tool", "cli_snapshot", &label);
            let st_clone = st.clone();
            let msgs_clone = msgs.clone();
            let (prompt, next_scan, changed) = tokio::task::spawn_blocking(move || {
                let mut sc = scan_slot;
                let mut ch = false;
                let p = build_cli_prompt(&msgs_clone, &mut sc, &mut ch, &st_clone);
                (p, sc, ch)
            })
            .await
            .map_err(|e| e.to_string())?;
            emit("tool", "claude_cli", &label);
            let raw = run_claude_readonly(bin, prompt).await?;
            let (content0, raw_items) = strip_fenced_proposals(&raw);
            let (content, raw_uninst) = strip_fenced_uninstalls(&content0);
            let mut proposals = Vec::new();
            let mut uninstall_proposals = Vec::new();
            if !raw_items.is_empty() || !raw_uninst.is_empty() {
                let wl = st.whitelist.clone();
                let redact_on = st.redact_paths;
                let pair = tokio::task::spawn_blocking(move || {
                    let mut out = Vec::new();
                    let mut u_out = Vec::new();
                    if !raw_items.is_empty() {
                        propose_items(&json!({ "items": raw_items }), &wl, redact_on, &mut out);
                    }
                    if !raw_uninst.is_empty() {
                        propose_uninstall_apps(&json!({ "items": raw_uninst }), &mut u_out);
                    }
                    (out, u_out)
                })
                .await
                .map_err(|e| e.to_string())?;
                proposals = pair.0;
                uninstall_proposals = pair.1;
            }
            let final_text = if content.trim().is_empty() {
                "（Claude 没有返回内容）".into()
            } else {
                content
            };
            emit("delta", &final_text, &label);
            emit("done", "", &label);
            return Ok(ChatReply {
                content: final_text,
                tools: vec!["cli_snapshot".into()],
                offline: false,
                model: label,
                provider: "claude".into(),
                proposals,
                uninstall_proposals,
                updated_scan: if changed { next_scan } else { None },
            });
        }
        ResolvedProvider::Http { id, base_url, api_key } => {
            (id, base_url.trim_end_matches('/').to_string(), api_key)
        }
    };
    if base.is_empty() {
        return Err("未配置接口地址".into());
    }
    validate_endpoint_url(&base)?;

    let model = if st.model.trim().is_empty() {
        pick_model(&base, &api_key).await?
    } else {
        st.model.trim().to_string()
    };

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;

    let mut keep_img_indices = std::collections::HashSet::new();
    for (idx, m) in msgs.iter().enumerate().rev() {
        if m.role == "user" && !m.images.is_empty() {
            keep_img_indices.insert(idx);
            if keep_img_indices.len() >= MAX_HISTORY_IMAGE_TURNS {
                break;
            }
        }
    }
    let request_has_images = !keep_img_indices.is_empty();

    let mut messages: Vec<Value> = vec![json!({"role":"system","content": SYSTEM})];
    for (idx, m) in msgs.iter().enumerate() {
        let role = match m.role.as_str() {
            "user" | "assistant" => m.role.as_str(),
            _ => "user",
        };
        let text = if st.redact_paths {
            redact(&m.content)
        } else {
            m.content.clone()
        };
        if role == "user" && keep_img_indices.contains(&idx) {
            let urls: Vec<String> = validate_msg_images(&m.images)?
                .into_iter()
                .map(|(url, _, _)| url)
                .collect();
            messages.push(json!({"role": "user", "content": build_http_user_content(&text, &urls)}));
        } else {
            messages.push(json!({"role": role, "content": text}));
        }
    }

    let mut used: Vec<String> = Vec::new();
    let mut proposals: Vec<Proposal> = Vec::new();
    let mut uninstall_proposals: Vec<UninstallProposal> = Vec::new();
    let mut full_content = String::new();

    for _ in 0..8 {
        let mut body = json!({
            "model": model,
            "messages": messages,
            "tools": tools_schema(),
            "tool_choice": "auto",
            "stream": true
        });
        let effort = st.reasoning_effort.trim();
        let sent_effort = !effort.is_empty() && effort != "off";
        if sent_effort {
            body["reasoning_effort"] = json!(effort);
        }
        let mut req = client.post(format!("{}/chat/completions", base));
        if !api_key.trim().is_empty() {
            req = req.bearer_auth(api_key.trim());
        }
        let mut resp = req
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("请求失败：{}", e))?;
        if resp.status().as_u16() == 400 && sent_effort {
            // 部分非推理模型拒绝 reasoning_effort 字段时自动去掉重试一次
            body.as_object_mut().map(|o| o.remove("reasoning_effort"));
            let mut retry = client.post(format!("{}/chat/completions", base));
            if !api_key.trim().is_empty() {
                retry = retry.bearer_auth(api_key.trim());
            }
            resp = retry
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("请求失败：{}", e))?;
        }
        if !resp.status().is_success() {
            let code = resp.status().as_u16();
            let txt = resp.text().await.unwrap_or_default();
            let low = txt.to_ascii_lowercase();
            let vision_hint = if request_has_images
                && (code == 400 || code == 415 || code == 422)
                && (low.contains("image")
                    || low.contains("vision")
                    || low.contains("multimodal")
                    || low.contains("content")
                    || low.contains("unsupported"))
            {
                "（当前所选模型可能不支持识图，请在对话框顶部切换支持图片的视觉模型后再试）"
            } else {
                ""
            };
            return Err(format!(
                "HTTP {} · {}{}",
                code,
                txt.chars().take(240).collect::<String>(),
                vision_hint
            ));
        }

        let mut on_delta = |piece: &str| {
            full_content.push_str(piece);
            emit("delta", piece, &model);
        };
        let (turn_text, calls) = read_turn_response(resp, &mut on_delta).await?;

        if calls.is_empty() {
            let (cleaned0, raw_items) = strip_fenced_proposals(&full_content);
            let (cleaned, raw_uninst) = strip_fenced_uninstalls(&cleaned0);
            if !raw_items.is_empty() || !raw_uninst.is_empty() {
                let wl = st.whitelist.clone();
                let redact_on = st.redact_paths;
                let mut moved_props = std::mem::take(&mut proposals);
                let mut moved_uninst = std::mem::take(&mut uninstall_proposals);
                let pair = tokio::task::spawn_blocking(move || {
                    if !raw_items.is_empty() {
                        propose_items(&json!({ "items": raw_items }), &wl, redact_on, &mut moved_props);
                    }
                    if !raw_uninst.is_empty() {
                        propose_uninstall_apps(&json!({ "items": raw_uninst }), &mut moved_uninst);
                    }
                    (moved_props, moved_uninst)
                })
                .await
                .map_err(|e| e.to_string())?;
                proposals = pair.0;
                uninstall_proposals = pair.1;
            }
            let final_text = if cleaned.trim().is_empty() {
                "（模型没有返回内容）".to_string()
            } else {
                cleaned
            };
            emit("done", "", &model);
            return Ok(ChatReply {
                content: final_text,
                tools: used,
                offline: false,
                model,
                provider: provider_id.into(),
                proposals,
                uninstall_proposals,
                updated_scan: if scan_changed { scan_slot } else { None },
            });
        }

        messages.push(json!({
            "role": "assistant",
            "content": if turn_text.is_empty() { Value::Null } else { json!(turn_text) },
            "tool_calls": calls
        }));

        for call in &calls {
            let call_id = call.get("id").and_then(|s| s.as_str()).unwrap_or("");
            let name = call
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .trim();
            let raw = call
                .get("function")
                .and_then(|f| f.get("arguments"))
                .and_then(|s| s.as_str())
                .unwrap_or("");
            if name.is_empty() {
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": json!({"error": "工具名称为空，已拒绝执行"}).to_string()
                }));
                continue;
            }
            let args: Value = match serde_json::from_str::<Value>(if raw.trim().is_empty() { "{}" } else { raw }) {
                Ok(v) if v.is_object() => v,
                _ => {
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call_id,
                        "content": json!({"error": "工具参数不是合法 JSON 对象，已拒绝执行"}).to_string()
                    }));
                    continue;
                }
            };
            used.push(name.to_string());
            emit("tool", name, &model);
            let tool_name = name.to_string();
            let tool_args = args;
            let st_clone = st.clone();
            let mut moved_scan = scan_slot.take();
            let mut moved_changed = scan_changed;
            let mut moved_props = std::mem::take(&mut proposals);
            let mut moved_uninst = std::mem::take(&mut uninstall_proposals);
            let (out, next_scan, next_changed, next_props, next_uninst) = tokio::task::spawn_blocking(move || {
                let res = run_tool(
                    &tool_name,
                    &tool_args,
                    &mut moved_scan,
                    &mut moved_changed,
                    &st_clone,
                    &mut moved_props,
                    &mut moved_uninst,
                );
                (res, moved_scan, moved_changed, moved_props, moved_uninst)
            })
            .await
            .map_err(|e| e.to_string())?;
            scan_slot = next_scan;
            scan_changed = next_changed;
            proposals = next_props;
            uninstall_proposals = next_uninst;
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call_id,
                "content": out
            }));
        }
    }

    emit("done", "", &model);
    Ok(ChatReply {
        content: if full_content.is_empty() {
            "工具调用轮次过多，已中止。".into()
        } else {
            full_content
        },
        tools: used,
        offline: false,
        model,
        provider: provider_id.into(),
        proposals,
        uninstall_proposals,
        updated_scan: if scan_changed { scan_slot } else { None },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(parts: &[&str]) -> String {
        parts.join(&std::path::MAIN_SEPARATOR.to_string())
    }

    #[test]
    fn agent_path_guard() {
        assert!(!agent_path_allowed(&win(&["C:", "Users", "me", "Documents"])));
        assert!(!agent_path_allowed(&win(&["C:", "Users", "me", "Documents", "sub", "file.docx"])));
        assert!(!agent_path_allowed(&win(&["C:", "Users", "me", "Desktop", "work"])));
        assert!(!agent_path_allowed(&win(&["C:", "Users", "me", "AppData", "Local"])));
        assert!(!agent_path_allowed(&win(&["C:", "Users"])));
        assert!(!agent_path_allowed(&win(&["C:", "Program Files"])));
        assert!(agent_path_allowed(&win(&["C:", "Users", "me", "AppData", "Local", "Temp"])));
        assert!(agent_path_allowed(&win(&["D:", "Games", "Steam", "steamapps", "downloading"])));
    }

    #[test]
    fn propose_rejects_bad_paths() {
        let mut out = vec![];
        let _ = propose_items(
            &json!({"items":[
                {"name":"不存在","path":win(&["C:","nope","nope"]),"risk":"safe","reason":"x"},
                {"name":"系统","path":win(&["C:","Windows","System32","x"]),"risk":"safe","reason":"x"},
                {"name":"文档子目录","path":win(&["C:","Users","me","Documents","secret"]),"risk":"safe","reason":"x"}
            ]}),
            &[],
            true,
            &mut out,
        );
        assert!(out.is_empty());
    }

    #[test]
    fn propose_accepts_real_dir_and_caps_risk() {
        let dir = std::env::temp_dir().join(format!("cleaner-propose-test-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();

        let mut out = vec![];
        let _ = propose_items(
            &json!({"items":[{"name":"测试目录","path":dir.to_string_lossy(),"risk":"safe","reason":"测试"}]}),
            &[],
            true,
            &mut out,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].risk, "suggest");
        assert_eq!(out[0].files, 1);
        assert!(out[0].id.starts_with("agent_"));

        let _ = crate::util::safe_remove_dir_no_follow(&dir);
    }

    #[test]
    fn propose_respects_whitelist() {
        let dir = std::env::temp_dir().join(format!("cleaner-propose-wl-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();

        let mut out = vec![];
        let wl = vec![dir.to_string_lossy().to_string()];
        propose_items(
            &json!({"items":[{"name":"白名单目录","path":dir.to_string_lossy(),"risk":"caution","reason":"x"}]}),
            &wl,
            true,
            &mut out,
        );
        assert!(out.is_empty());

        let _ = crate::util::safe_remove_dir_no_follow(&dir);
    }

    #[test]
    fn strip_and_parse_fenced_proposals_works() {
        let sample = "可以清理以下缓存。\n\n```cleaner-proposals\n[{\"name\":\"示例缓存\",\"path\":\"C:\\\\Temp\\\\a\\\\b\",\"risk\":\"suggest\",\"reason\":\"可重建\"}]\n```";
        let (clean, items) = strip_fenced_proposals(sample);
        assert_eq!(clean, "可以清理以下缓存。");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["name"], "示例缓存");

        let wrapped = "```json\n{\"items\":[{\"name\":\"x\",\"path\":\"C:\\\\Temp\\\\a\\\\b\"}]}\n```";
        assert_eq!(parse_proposal_json_array(wrapped).len(), 1);
    }

    #[test]
    fn propose_blocks_installed_app_root() {
        let dir = std::env::temp_dir().join(format!("cleaner-approot-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("app.exe"), b"bin").unwrap();
        let mut roots = std::collections::HashSet::new();
        roots.insert(dir.to_string_lossy().to_ascii_lowercase());
        let mut out = vec![];
        propose_items_with_roots(
            &json!({"items":[{"name":"软件本体","path":dir.to_string_lossy(),"risk":"suggest","reason":"x"}]}),
            &[],
            true,
            &roots,
            &mut out,
        );
        assert!(out.is_empty(), "已安装软件根目录不允许直接注入清理建议");
        let _ = crate::util::safe_remove_dir_no_follow(&dir);
    }

    #[test]
    fn restore_expands_env_and_strips_quotes() {
        let up = std::env::var("USERPROFILE").unwrap_or_default();
        if up.len() > 3 {
            let expanded = restore_redacted_placeholders("`<用户目录>\\AppData\\Local\\Temp`。");
            assert!(expanded.starts_with(up.trim_end_matches('\\')));
            assert!(expanded.ends_with(r"\AppData\Local\Temp"));
        }
        assert_eq!(restore_redacted_placeholders("C:"), "C:\\");
    }

    #[test]
    fn parse_image_data_url_validates_magic_and_rejects_bad_input() {
        let png_1x1 = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let (mime, ext, bytes) = parse_image_data_url(png_1x1).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(ext, "png");
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));

        assert!(parse_image_data_url("data:image/png;base64,aGVsbG8gd29ybGQ=").is_err());
        assert!(parse_image_data_url("data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=").is_err());
        assert!(parse_image_data_url("C:\\Users\\test\\a.png").is_err());
        assert!(parse_image_data_url("data:image/png;base64,***not-base64***").is_err());

        assert_eq!(build_http_user_content("你好", &[]), json!("你好"));
        let multi = build_http_user_content("看图", &[png_1x1.to_string()]);
        assert!(multi.is_array());
        assert_eq!(multi.as_array().unwrap().len(), 2);
        assert_eq!(multi[1]["type"], "image_url");
    }

    #[test]
    fn inspect_directory_supports_query_filter_and_last_modified() {
        let dir = std::env::temp_dir().join(format!("cleaner-inspect-q-{}", random_token_hex()));
        let sub_a = dir.join("https_example-old.com_0.indexeddb.leveldb");
        let sub_b = dir.join("https_keep-me.org_0.indexeddb.leveldb");
        std::fs::create_dir_all(&sub_a).unwrap();
        std::fs::create_dir_all(&sub_b).unwrap();
        std::fs::write(sub_a.join("0001.ldb"), vec![7u8; 2048]).unwrap();
        std::fs::write(sub_b.join("0001.ldb"), vec![9u8; 2048]).unwrap();

        let res = inspect_directory_json(&dir.to_string_lossy(), 20, Some("EXAMPLE-OLD"), &[], false);
        let items = res["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["name"], "https_example-old.com_0.indexeddb.leveldb");
        assert!(items[0]["lastModified"].as_str().map(|s| !s.is_empty()).unwrap_or(false));
        let _ = crate::util::safe_remove_dir_no_follow(&dir);
    }

    #[test]
    fn propose_uninstall_matches_only_real_installed_apps() {
        let installed = vec![AppInfo {
            id: "reg:hklm:HP_Doc".into(),
            name: "HP Documentation".into(),
            publisher: "HP Inc.".into(),
            version: "1.0".into(),
            location: String::new(),
            size_mb: 0.0,
            size_text: "未知".into(),
            drive: String::new(),
            can_move: false,
            can_uninstall: true,
            uninstall_hint: "官方卸载".into(),
            reason: "仅支持官方卸载".into(),
            source: "registry".into(),
            is_junction: false,
            estimated: true,
        }];
        let mut out = Vec::new();
        let res = propose_uninstall_with_list(
            &json!({"items":[
                {"appId":"reg:hklm:HP_Doc","name":"HP Documentation","reason":"电子说明书，不用可卸"},
                {"appId":"reg:hklm:Fake","name":"Nonexistent","reason":"假条目"}
            ]}),
            &installed,
            &mut out,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].app_id, "reg:hklm:HP_Doc");
        assert_eq!(res["rejected"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn agent_blocks_program_files_and_installed_app_subpaths() {
        assert!(!agent_path_allowed(r"C:\Program Files\DemoApp\bin"));
        assert!(!agent_path_allowed(r"C:\Program Files (x86)\DemoApp\cache"));
        // 浏览器个人资料与聊天数据库硬拦截
        assert!(!agent_path_allowed(r"C:\Users\Demo\AppData\Local\Google\Chrome\User Data\Default"));
        assert!(!agent_path_allowed(r"C:\Users\Demo\AppData\Local\Microsoft\Edge\User Data\Default\Bookmarks"));
        assert!(!agent_path_allowed(r"C:\Users\Demo\AppData\Local\Microsoft\Edge\User Data\Default\Network\Cookies"));
        assert!(!agent_path_allowed(r"D:\WeChat Files\wxid_abc\Msg"));
        assert!(agent_path_allowed(r"C:\Users\Demo\AppData\Local\Microsoft\Edge\User Data\Default\Cache\Cache_Data"));
        assert!(agent_path_allowed(r"C:\Users\Demo\AppData\Local\Microsoft\Edge\User Data\Default\IndexedDB\https_old.example.com_0.indexeddb.leveldb"));

        let mut roots = std::collections::HashSet::new();
        roots.insert(r"d:\library\tools\vendor\demoapp".to_string());
        // 双向覆盖拦截：安装目录自身、子目录以及父目录都不可直接作为 AI 清理路径
        assert!(is_installed_app_root(r"D:\Library\Tools\Vendor\DemoApp", &roots));
        assert!(is_installed_app_root(r"D:\Library\Tools\Vendor\DemoApp\Binaries\Win64", &roots));
        assert!(is_installed_app_root(r"D:\Library\Tools\Vendor", &roots));
        assert!(!is_installed_app_root(r"D:\Library\Tools\DemoAppBackup\Temp", &roots));
    }

    #[test]
    fn propose_uninstall_rejects_mismatched_id_and_name() {
        let installed = vec![
            AppInfo {
                id: "reg:hklm:AppA".into(),
                name: "Alpha Tool".into(),
                publisher: "Vendor".into(),
                version: "1.0".into(),
                location: String::new(),
                size_mb: 0.0,
                size_text: "未知".into(),
                drive: String::new(),
                can_move: false,
                can_uninstall: true,
                uninstall_hint: "官方卸载".into(),
                reason: String::new(),
                source: "registry".into(),
                is_junction: false,
                estimated: true,
            },
            AppInfo {
                id: "reg:hklm:AppB".into(),
                name: "Beta Tool".into(),
                publisher: "Vendor".into(),
                version: "1.0".into(),
                location: String::new(),
                size_mb: 0.0,
                size_text: "未知".into(),
                drive: String::new(),
                can_move: false,
                can_uninstall: true,
                uninstall_hint: "官方卸载".into(),
                reason: String::new(),
                source: "registry".into(),
                is_junction: false,
                estimated: true,
            },
        ];
        let mut out = Vec::new();
        let res = propose_uninstall_with_list(
            &json!({"items":[{"appId":"reg:hklm:AppA","name":"Beta Tool","reason":"冲突测试"}]}),
            &installed,
            &mut out,
        );
        assert!(out.is_empty(), "ID 与软件名不一致时必须拒绝");
        assert_eq!(res["rejected"].as_array().unwrap().len(), 1);
    }
}
