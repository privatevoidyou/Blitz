use crate::exec;
use crate::model::{Category, CustomRule, ScanItem, ScanResult};
use crate::util::{
    canonical_key, dir_stats, expand, expand_env_strict, fmt_size, has_reparse_ancestor_or_self,
    is_cloud_placeholder, is_in_sync_root, is_protected_root_or_library, is_reparse_point,
    rel_time, strict_path_string, to_mb, validate_local_abs_path, DirStat, Filter,
};
use crate::win;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Rule {
    pub id: String,
    pub cat: String,
    pub name: String,
    pub risk: String,
    pub why: String,
    pub patterns: Vec<String>,
    pub filter: Filter,
    pub depth: usize,
    /// 仅对 100% 可无损自动重建的纯缓存允许默认勾选
    pub default_on: bool,
}

const LOCK_LAZY: &str = "展开后实时检测";

/// 严格校验用户自定义规则路径模式（保存与扫描双端调用）
pub fn validate_custom_pattern(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("路径模式不能为空".into());
    }
    let expanded = expand_env_strict(trimmed)
        .ok_or_else(|| format!("路径「{}」包含未定义或未闭合的环境变量", trimmed))?;
    if expanded.starts_with(r"\\") || expanded.starts_with("//") {
        return Err("自定义规则不支持 UNC 或设备命名空间路径".into());
    }
    let norm = expanded.replace('/', "\\");
    let parts: Vec<&str> = norm.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() < 4 || parts[0].len() != 2 || !parts[0].ends_with(':') {
        return Err(format!("路径「{}」层级过浅（至少需要 4 级绝对路径）", trimmed));
    }
    let star_count = parts.iter().filter(|&&p| p == "*").count();
    if star_count > 1 {
        return Err(format!("路径「{}」最多允许包含 1 个 * 通配段", trimmed));
    }
    for (i, part) in parts.iter().enumerate() {
        if *part == "." || *part == ".." || part.ends_with(' ') || part.ends_with('.') {
            return Err(format!("路径「{}」包含不安全路径段「{}」", trimmed, part));
        }
        if *part == "*" && i < 3 {
            return Err(format!("路径「{}」中的通配符 * 位置过浅", trimmed));
        }
        if part.contains('*') && *part != "*" {
            return Err(format!("路径「{}」仅支持整段目录通配符 *", trimmed));
        }
    }
    let probe = norm.replace('*', "placeholder");
    let clean = validate_local_abs_path(&probe)?;
    if let Some(reason) = exec::forbidden_reason(&clean) {
        return Err(format!("路径「{}」命中禁止区：{}", trimmed, reason));
    }
    if is_protected_root_or_library(&clean, false) {
        return Err(format!("路径「{}」为受保护根目录，已拒绝", trimmed));
    }
    Ok(trimmed.to_string())
}

#[allow(clippy::too_many_arguments)]
fn r_builtin(
    id: &str,
    cat: &str,
    name: &str,
    risk: &str,
    why: &str,
    patterns: Vec<String>,
    filter: Filter,
    depth: usize,
    default_on: bool,
) -> Rule {
    Rule {
        id: id.into(),
        cat: cat.into(),
        name: name.into(),
        risk: risk.into(),
        why: why.into(),
        patterns,
        filter,
        depth,
        default_on,
    }
}

pub fn rules_with_custom(custom: &[CustomRule]) -> Vec<Rule> {
    let (wx_v3, wx_v4) = win::wechat_roots();

    // 仅清理微信纯运行缓存与日志；严禁触碰聊天记录、原图、视频、附件及账户配置（all_users / db_storage）
    let mut wx_cache: Vec<String> = vec![
        r"%APPDATA%\Tencent\WeChat\log".into(),
        r"%APPDATA%\Tencent\xwechat\log".into(),
    ];
    for r in &wx_v3 {
        let base = r.to_string_lossy();
        wx_cache.push(format!(r"{}\*\FileStorage\Cache", base));
    }
    for r in &wx_v4 {
        let base = r.to_string_lossy();
        wx_cache.push(format!(r"{}\*\cache", base));
    }

    wx_cache.push(r"%APPDATA%\Tencent\xwechat\update\download".into());
    wx_cache.push(r"%APPDATA%\Tencent\xwechat\update\patch".into());
    let steam_libs = win::steam_libraries();
    let mut steam_cache_pats: Vec<String> = vec![r"%LOCALAPPDATA%\Steam\htmlcache".into()];
    let mut steam_dl_pats: Vec<String> = Vec::new();
    for lib in &steam_libs {
        let base = lib.to_string_lossy();
        steam_cache_pats.push(format!(r"{}\logs", base));
        steam_dl_pats.push(format!(r"{}\steamapps\downloading", base));
    }

    let mut list = vec![
        // ---- 系统垃圾（安全可自动重建，默认推荐勾选） ----
        r_builtin(
            "sys_temp",
            "sys",
            "系统与软件临时文件",
            "safe",
            "软件安装和运行留下的临时文件（自动跳过最近 2 小时内修改项与正在使用的文件）",
            vec![
                r"%TEMP%".into(),
                r"%TMP%".into(),
                r"%LOCALAPPDATA%\Temp".into(),
                r"C:\Windows\Temp".into(),
            ],
            Filter::OlderThanHours(2),
            10,
            true,
        ),
        r_builtin(
            "sys_thumb",
            "sys",
            "图片缩略图缓存",
            "safe",
            "文件夹预览图缓存，清理后打开文件夹会自动重新生成",
            vec![r"%LOCALAPPDATA%\Microsoft\Windows\Explorer".into()],
            Filter::NameContains("thumbcache".into()),
            4,
            true,
        ),
        r_builtin(
            "sys_shader",
            "sys",
            "显卡着色器缓存",
            "safe",
            "DirectX / NVIDIA / AMD / Intel 显卡渲染缓存，清理后运行游戏时会自动重建",
            vec![
                r"%LOCALAPPDATA%\D3DSCache".into(),
                r"%LOCALAPPDATA%\NVIDIA\DXCache".into(),
                r"%LOCALAPPDATA%\NVIDIA\GLCache".into(),
                r"%APPDATA%\NVIDIA\ComputeCache".into(),
                r"%LOCALAPPDATA%\NVIDIA Corporation\NV_Cache".into(),
                r"%LOCALAPPDATA%\AMD\DxCache".into(),
                r"%LOCALAPPDATA%\AMD\GLCache".into(),
                r"%LOCALAPPDATA%\Intel\ShaderCache".into(),
                r"%LOCALAPPDATA%\Intel\ShaderCache2".into(),
            ],
            Filter::All,
            8,
            true,
        ),
        r_builtin(
            "sys_wu",
            "sys",
            "Windows 更新缓存",
            "suggest",
            "系统已下载的更新安装包缓存，清理后不影响已安装的更新",
            vec![r"C:\Windows\SoftwareDistribution\Download".into()],
            Filter::All,
            10,
            true,
        ),
        r_builtin(
            "sys_delivery",
            "sys",
            "系统更新分发缓存",
            "safe",
            "Windows 更新用于加速下载的临时分发缓存，可放心清理",
            vec![r"C:\Windows\SoftwareDistribution\DeliveryOptimization".into()],
            Filter::All,
            10,
            true,
        ),
        r_builtin(
            "sys_wer",
            "sys",
            "系统错误报告与崩溃日志",
            "safe",
            "程序闪退后生成的诊断报告和转储文件，日常使用无需保留",
            vec![
                r"%LOCALAPPDATA%\CrashDumps".into(),
                r"C:\Windows\Minidump".into(),
                r"C:\Windows\LiveKernelReports".into(),
                r"C:\ProgramData\Microsoft\Windows\WER\ReportArchive".into(),
                r"C:\ProgramData\Microsoft\Windows\WER\ReportQueue".into(),
                r"C:\ProgramData\Microsoft\Windows\WER\Temp".into(),
            ],
            Filter::All,
            10,
            true,
        ),
        r_builtin(
            "sys_inet",
            "sys",
            "系统网页临时缓存",
            "safe",
            "Windows 内置网页控件留下的临时图片与页面缓存",
            vec![r"%LOCALAPPDATA%\Microsoft\Windows\INetCache".into()],
            Filter::All,
            10,
            true,
        ),
        r_builtin(
            "sys_logs",
            "sys",
            "系统运行日志",
            "suggest",
            "Windows 较早期的日常运行记录文件（自动跳过近 2 小时内日志与正在写入的日志）",
            vec![r"C:\Windows\Logs".into(), r"C:\Windows\Debug".into()],
            Filter::OlderThanHours(2),
            10,
            true,
        ),
        // ---- 主流浏览器纯缓存（绝不碰账号密码、Cookie、书签与历史记录） ----
        r_builtin(
            "app_edge",
            "app",
            "Edge 浏览器缓存",
            "safe",
            "仅清理网页图片与脚本缓存，不会退出登录，也不影响书签和历史记录",
            vec![
                r"%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Cache".into(),
                r"%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Code Cache".into(),
                r"%LOCALAPPDATA%\Microsoft\Edge\User Data\*\GPUCache".into(),
                r"%LOCALAPPDATA%\Microsoft\Edge\User Data\*\DawnWebGPUCache".into(),
                r"%LOCALAPPDATA%\Microsoft\Edge\User Data\*\DawnGraphiteCache".into(),
                r"%LOCALAPPDATA%\Microsoft\Edge\User Data\*\Service Worker\CacheStorage".into(),
                r"%LOCALAPPDATA%\Microsoft\Edge\User Data\component_crx_cache".into(),
                r"%LOCALAPPDATA%\Microsoft\Edge\User Data\GrShaderCache".into(),
                r"%LOCALAPPDATA%\Microsoft\Edge\User Data\ShaderCache".into(),
            ],
            Filter::All,
            10,
            true,
        ),
        r_builtin(
            "app_chrome",
            "app",
            "Chrome 浏览器缓存",
            "safe",
            "仅清理网页图片与脚本缓存，不会退出登录，也不影响书签和历史记录",
            vec![
                r"%LOCALAPPDATA%\Google\Chrome\User Data\*\Cache".into(),
                r"%LOCALAPPDATA%\Google\Chrome\User Data\*\Code Cache".into(),
                r"%LOCALAPPDATA%\Google\Chrome\User Data\*\GPUCache".into(),
                r"%LOCALAPPDATA%\Google\Chrome\User Data\*\DawnWebGPUCache".into(),
                r"%LOCALAPPDATA%\Google\Chrome\User Data\*\DawnGraphiteCache".into(),
                r"%LOCALAPPDATA%\Google\Chrome\User Data\*\Service Worker\CacheStorage".into(),
                r"%LOCALAPPDATA%\Google\Chrome\User Data\component_crx_cache".into(),
                r"%LOCALAPPDATA%\Google\Chrome\User Data\GrShaderCache".into(),
                r"%LOCALAPPDATA%\Google\Chrome\User Data\ShaderCache".into(),
            ],
            Filter::All,
            10,
            true,
        ),
        r_builtin(
            "app_firefox",
            "app",
            "Firefox 浏览器缓存",
            "safe",
            "仅清理网页离线缓存，不影响登录状态与书签",
            vec![r"%LOCALAPPDATA%\Mozilla\Firefox\Profiles\*\cache2".into()],
            Filter::All,
            10,
            true,
        ),
        r_builtin(
            "app_other_browsers",
            "app",
            "其他浏览器缓存（360 / QQ / Brave）",
            "safe",
            "仅清理网页与脚本缓存，不影响登录状态、密码与收藏夹",
            vec![
                r"%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Cache".into(),
                r"%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\Code Cache".into(),
                r"%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\*\GPUCache".into(),
                r"%LOCALAPPDATA%\360Chrome\Chrome\User Data\*\Cache".into(),
                r"%LOCALAPPDATA%\360ChromeX\Chrome\User Data\*\Cache".into(),
                r"%APPDATA%\360se6\User Data\*\Cache".into(),
                r"%LOCALAPPDATA%\Tencent\QQBrowser\User Data\*\Cache".into(),
                r"%LOCALAPPDATA%\Tencent\QQBrowser\User Data\*\Code Cache".into(),
                r"%LOCALAPPDATA%\Opera Software\Opera Stable\Cache".into(),
            ],
            Filter::All,
            10,
            true,
        ),
        // ---- 常见社交与办公软件纯运行缓存（绝不碰聊天记录、照片、视频与文档） ----
        r_builtin(
            "app_qq_cache",
            "app",
            "QQ / 企业微信临时缓存",
            "suggest",
            "仅清理运行日志与临时缓存，绝不删除聊天记录、图片和接收文件",
            vec![
                r"%APPDATA%\Tencent\QQ\Temp".into(),
                r"%APPDATA%\Tencent\Logs".into(),
                r"%LOCALAPPDATA%\Tencent\QQ\Temp".into(),
                r"%APPDATA%\Tencent\WXWork\Log".into(),
                r"%APPDATA%\Tencent\WXWork\Temp".into(),
            ],
            Filter::All,
            8,
            true,
        ),
        r_builtin(
            "app_office_chat",
            "app",
            "钉钉 / 飞书运行缓存",
            "suggest",
            "仅清理界面缓存与运行日志，不影响聊天记录与登录状态",
            vec![
                r"%APPDATA%\DingTalk\log".into(),
                r"%LOCALAPPDATA%\DingTalk\Cache".into(),
                r"%APPDATA%\LarkShell\Cache".into(),
                r"%APPDATA%\LarkShell\Code Cache".into(),
                r"%APPDATA%\LarkShell\GPUCache".into(),
                r"%APPDATA%\LarkShell\logs".into(),
            ],
            Filter::All,
            8,
            true,
        ),
        r_builtin(
            "app_wps_cache",
            "app",
            "WPS 运行缓存与日志",
            "suggest",
            "仅清理临时缓存与日志，绝不触碰文档、云文件及自动备份",
            vec![
                r"%APPDATA%\kingsoft\office6\cachedata".into(),
                r"%APPDATA%\kingsoft\wps\log".into(),
                r"%LOCALAPPDATA%\kingsoft\log".into(),
            ],
            Filter::All,
            8,
            true,
        ),
        // ---- 影音、剪辑与网盘纯缓存 ----
        r_builtin(
            "app_music_cache",
            "app",
            "音乐软件播放缓存",
            "suggest",
            "网易云音乐 / QQ 音乐 / Spotify 的在线试听缓存，清理后联网播放可重新缓冲",
            vec![
                r"%LOCALAPPDATA%\NetEase\CloudMusic\Cache".into(),
                r"%APPDATA%\Tencent\QQMusic\Cache".into(),
                r"%APPDATA%\Tencent\QQMusic\Log".into(),
                r"%LOCALAPPDATA%\Spotify\Storage".into(),
                r"%LOCALAPPDATA%\Spotify\Data".into(),
            ],
            Filter::All,
            8,
            true,
        ),
        r_builtin(
            "app_media_cache",
            "app",
            "视频与剪辑软件缓存",
            "suggest",
            "哔哩哔哩 / 抖音 / 剪映的界面与特效缓存（绝不碰剪映草稿工程与已下载视频）",
            vec![
                r"%APPDATA%\bilibili\Cache".into(),
                r"%APPDATA%\bilibili\Code Cache".into(),
                r"%APPDATA%\bilibili\GPUCache".into(),
                r"%APPDATA%\bilibili\logs".into(),
                r"%APPDATA%\douyin\Cache".into(),
                r"%APPDATA%\douyin\Code Cache".into(),
                r"%APPDATA%\douyin\GPUCache".into(),
                r"%LOCALAPPDATA%\JianyingPro\User Data\Cache\effect".into(),
                r"%LOCALAPPDATA%\JianyingPro\User Data\Cache\material_cache".into(),
                r"%LOCALAPPDATA%\JianyingPro\User Data\Log".into(),
            ],
            Filter::All,
            8,
            true,
        ),
        r_builtin(
            "app_netdisk_cache",
            "app",
            "网盘客户端界面缓存",
            "suggest",
            "百度网盘 / 夸克网盘的日志与网页缓存，不影响云端与本地已下载文件",
            vec![
                r"%APPDATA%\baidu\BaiduNetdisk\logs".into(),
                r"%LOCALAPPDATA%\QuarkCloudDrive\Cache".into(),
                r"%LOCALAPPDATA%\QuarkCloudDrive\Code Cache".into(),
                r"%LOCALAPPDATA%\QuarkCloudDrive\GPUCache".into(),
            ],
            Filter::All,
            8,
            true,
        ),
        r_builtin(
            "app_social_global",
            "app",
            "Discord / Notion 界面缓存",
            "suggest",
            "仅清理客户端网页缓存与日志，不影响账号登录与内容",
            vec![
                r"%APPDATA%\discord\Cache".into(),
                r"%APPDATA%\discord\Code Cache".into(),
                r"%APPDATA%\discord\GPUCache".into(),
                r"%APPDATA%\Notion\Cache".into(),
                r"%APPDATA%\Notion\Code Cache".into(),
                r"%APPDATA%\Notion\GPUCache".into(),
            ],
            Filter::All,
            8,
            true,
        ),
        r_builtin(
            "app_epic_cache",
            "app",
            "Epic 启动器缓存",
            "suggest",
            "商店页面缓存与启动日志，不影响已安装游戏与存档",
            vec![
                r"%LOCALAPPDATA%\EpicGamesLauncher\Saved\webcache".into(),
                r"%LOCALAPPDATA%\EpicGamesLauncher\Saved\webcache_4430".into(),
                r"%LOCALAPPDATA%\EpicGamesLauncher\Saved\Logs".into(),
            ],
            Filter::All,
            8,
            true,
        ),
        // ---- 常见桌面工具与组件下载缓存（未安装时自动隐藏） ----
        r_builtin(
            "app_desktop_tools",
            "app",
            "常用软件内置缓存",
            "suggest",
            "VS Code / Cursor / Windsurf / Obsidian 的过期扩展安装包与页面缓存，不影响配置、插件与文件",
            vec![
                r"%APPDATA%\Code\Cache".into(),
                r"%APPDATA%\Code\CachedData".into(),
                r"%APPDATA%\Code\CachedExtensionVSIXs".into(),
                r"%APPDATA%\Code\Code Cache".into(),
                r"%APPDATA%\Code\GPUCache".into(),
                r"%APPDATA%\Code\logs".into(),
                r"%APPDATA%\Cursor\Cache".into(),
                r"%APPDATA%\Cursor\CachedData".into(),
                r"%APPDATA%\Cursor\CachedExtensionVSIXs".into(),
                r"%APPDATA%\Cursor\Code Cache".into(),
                r"%APPDATA%\Cursor\GPUCache".into(),
                r"%APPDATA%\Cursor\logs".into(),
                r"%APPDATA%\Windsurf\Cache".into(),
                r"%APPDATA%\Windsurf\CachedData".into(),
                r"%APPDATA%\Windsurf\Code Cache".into(),
                r"%APPDATA%\Windsurf\GPUCache".into(),
                r"%APPDATA%\obsidian\Cache".into(),
                r"%APPDATA%\obsidian\Code Cache".into(),
                r"%APPDATA%\obsidian\GPUCache".into(),
            ],
            Filter::All,
            10,
            true,
        ),
        r_builtin(
            "app_npm",
            "app",
            "npm / Yarn 下载缓存",
            "suggest",
            "已下载的组件缓存包（已排除 pnpm 硬链接仓），需要时会自动重新下载",
            vec![r"%LOCALAPPDATA%\npm-cache".into(), r"%LOCALAPPDATA%\Yarn\Cache".into()],
            Filter::All,
            10,
            true,
        ),
        r_builtin(
            "app_pip_uv",
            "app",
            "Python pip / uv 下载缓存",
            "suggest",
            "已下载的安装包缓存，不影响当前环境，需要时会自动重新下载",
            vec![r"%LOCALAPPDATA%\pip\cache".into(), r"%LOCALAPPDATA%\uv\cache".into()],
            Filter::All,
            10,
            true,
        ),
    ];

    list.push(r_builtin(
        "app_wechat_cache",
        "app",
        "微信运行缓存与日志",
        "suggest",
        "仅清理微信纯运行缓存与日志，绝不触碰聊天记录、原图、视频与接收文件",
        wx_cache,
        Filter::All,
        8,
        true,
    ));
    list.push(r_builtin(
        "app_steam_cache",
        "app",
        "Steam 网页缓存与日志",
        "suggest",
        "Steam 内置商店浏览器缓存与日志，不影响游戏本体与存档",
        steam_cache_pats,
        Filter::All,
        8,
        true,
    ));
    if !steam_dl_pats.is_empty() {
        list.push(r_builtin(
            "app_steam",
            "app",
            "Steam 未完成下载缓存",
            "caution",
            "请确认当前没有游戏正在下载或更新后再勾选清理",
            steam_dl_pats,
            Filter::All,
            8,
            false,
        ));
    }

    let mut seen_ids: HashSet<String> = list.iter().map(|r| r.id.clone()).collect();
    for (idx, cr) in custom.iter().enumerate() {
        if !cr.enabled || cr.name.trim().is_empty() || cr.patterns.is_empty() {
            continue;
        }
        let safe_pats: Vec<String> = cr
            .patterns
            .iter()
            .filter_map(|p| validate_custom_pattern(p).ok())
            .collect();
        if safe_pats.is_empty() {
            continue;
        }
        let needle = cr.name_contains.trim().to_lowercase();
        let filter = match (cr.older_than_days > 0, !needle.is_empty()) {
            (true, true) => Filter::OlderAndContains(cr.older_than_days, needle),
            (true, false) => Filter::OlderThan(cr.older_than_days),
            (false, true) => Filter::NameContains(needle),
            (false, false) => Filter::All,
        };
        let cat = if cr.cat == "sys" { "sys" } else { "app" };
        let risk = match cr.risk.as_str() {
            "safe" => "safe",
            "suggest" => "suggest",
            _ => "caution",
        };
        let raw_id = if cr.id.trim().is_empty() {
            format!("custom_{}", idx)
        } else if cr.id.starts_with("custom_") {
            cr.id.clone()
        } else {
            format!("custom_{}", cr.id)
        };
        let mut id = raw_id.clone();
        let mut suffix = 1usize;
        while !seen_ids.insert(id.clone()) {
            id = format!("{}_{}", raw_id, suffix);
            suffix += 1;
        }
        list.push(Rule {
            id,
            cat: cat.into(),
            name: cr.name.trim().into(),
            risk: risk.into(),
            why: if cr.why.trim().is_empty() {
                "自定义规则 · 由用户在设置中维护（默认不勾选）".into()
            } else {
                format!("自定义规则 · {}", cr.why.trim())
            },
            patterns: safe_pats,
            filter,
            depth: 8,
            default_on: false, // 自定义规则永不默认勾选
        });
    }

    list
}

/// 校验 %TEMP% / %TMP% 确实指向专用临时目录，防止用户将其改到普通工作目录后误删个人文档
fn is_safe_temp_dir(p: &Path, clean: &str) -> bool {
    let low = clean.trim_end_matches('\\').to_ascii_lowercase();
    let parts: Vec<&str> = low.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 {
        return false;
    }
    if is_protected_root_or_library(clean, true) {
        // 标准 %LOCALAPPDATA%\Temp 或 C:\Windows\Temp 允许通过，其余受保护个人库一律拒绝
        let is_win_temp = low == r"c:\windows\temp";
        let is_local_temp = std::env::var("LOCALAPPDATA")
            .ok()
            .map(|la| low == format!("{}\\temp", la.trim_end_matches('\\').to_ascii_lowercase()))
            .unwrap_or(false);
        if !is_win_temp && !is_local_temp {
            return false;
        }
    }
    let leaf = p
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(leaf.as_str(), "temp" | "tmp")
}

fn expand_rule_paths(r: &Rule) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for pat in &r.patterns {
        for p in expand(pat) {
            if has_reparse_ancestor_or_self(&p) || is_in_sync_root(&p) {
                continue;
            }
            let Some(s) = strict_path_string(&p) else {
                continue;
            };
            if exec::forbidden_reason(&s).is_some() {
                continue;
            }
            if r.id == "sys_temp" && !is_safe_temp_dir(&p, &s) {
                continue;
            }
            let key = canonical_key(&p);
            if seen.insert(key) {
                paths.push(p);
            }
        }
    }
    paths
}

fn run_rule(r: &Rule, whitelist: &[String]) -> Option<(ScanItem, usize)> {
    let paths = expand_rule_paths(r);
    if paths.is_empty() {
        return None;
    }
    let mut st = DirStat::default();
    for p in &paths {
        st.merge(dir_stats(p, &r.filter, r.depth, whitelist));
    }
    if st.files == 0 {
        return None;
    }
    let samples = if paths.len() > 1 {
        paths
            .iter()
            .take(8)
            .map(|p| p.to_string_lossy().to_string())
            .collect()
    } else {
        vec![]
    };
    let item = ScanItem {
        id: r.id.clone(),
        cat: r.cat.clone(),
        name: r.name.clone(),
        tot: fmt_size(st.bytes),
        mb: to_mb(st.bytes),
        files: st.files,
        risk: r.risk.clone(),
        path: paths[0].to_string_lossy().to_string(),
        acc: rel_time(st.last),
        lock: LOCK_LAZY.to_string(),
        why: r.why.clone(),
        default_on: r.default_on,
        pending: false,
        samples,
    };
    Some((item, paths.len()))
}

struct BigHit {
    path: PathBuf,
    bytes: u64,
    last: Option<std::time::SystemTime>,
}

fn scan_big_files(
    min_mb: u64,
    limit: usize,
    budget: Duration,
    whitelist: &[String],
) -> (Vec<BigHit>, bool) {
    let start = Instant::now();
    let mut hits: Vec<BigHit> = Vec::new();
    let mut truncated = false;
    let Ok(home) = std::env::var("USERPROFILE") else {
        return (hits, false);
    };
    let hp = PathBuf::from(&home);
    if has_reparse_ancestor_or_self(&hp) {
        return (hits, false);
    }
    let min_bytes = min_mb * 1024 * 1024;
    let walker = walkdir::WalkDir::new(&hp)
        .max_depth(8)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|e| {
            if is_reparse_point(e.path()) {
                return false;
            }
            if e.depth() > 0 && e.file_type().is_dir() {
                let nm = e.file_name().to_string_lossy().to_ascii_lowercase();
                if matches!(
                    nm.as_str(),
                    "node_modules" | ".git" | ".cargo" | ".rustup" | "packages" | "cachestorage"
                ) {
                    return false;
                }
            }
            true
        });
    for entry in walker.filter_map(|e| e.ok()) {
        if start.elapsed() > budget {
            truncated = true;
            break;
        }
        if !entry.file_type().is_file() || entry.path_is_symlink() {
            continue;
        }
        let ep = entry.path();
        if strict_path_string(ep).is_none()
            || is_in_sync_root(ep)
            || is_cloud_placeholder(ep)
            || crate::util::is_whitelisted(ep, whitelist)
        {
            continue;
        }
        let Ok(md) = std::fs::symlink_metadata(ep) else {
            continue;
        };
        if md.len() < min_bytes {
            continue;
        }
        hits.push(BigHit {
            path: ep.to_path_buf(),
            bytes: md.len(),
            last: md.modified().ok(),
        });
    }
    hits.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    hits.truncate(limit);
    (hits, truncated)
}

fn report(
    emit: &(dyn Fn(&str, usize, usize) + Sync),
    name: &str,
    done: &AtomicUsize,
    total: usize,
) {
    let d = done.fetch_add(1, Ordering::Relaxed) + 1;
    emit(name, d, total);
}

pub fn run_scan_with_rules(
    emit: &(dyn Fn(&str, usize, usize) + Sync),
    with_big: bool,
    whitelist: Vec<String>,
    custom_rules: Vec<CustomRule>,
) -> ScanResult {
    let t0 = Instant::now();
    let rs = rules_with_custom(&custom_rules);
    let total = rs.len() + 5;
    let done = AtomicUsize::new(0);
    let paths = AtomicUsize::new(0);
    let items: Mutex<Vec<ScanItem>> = Mutex::new(Vec::new());
    let truncated = Mutex::new(false);
    let wl: &[String] = &whitelist;

    std::thread::scope(|s| {
        {
            let (items, done) = (&items, &done);
            s.spawn(move || {
                let (rb_bytes, rb_items) = win::query_recycle_bin();
                if rb_bytes > 0 || rb_items > 0 {
                    items.lock().unwrap_or_else(|e| e.into_inner()).push(ScanItem {
                        id: "sys_recycle".into(),
                        cat: "sys".into(),
                        name: "回收站垃圾".into(),
                        tot: fmt_size(rb_bytes),
                        mb: to_mb(rb_bytes),
                        files: rb_items,
                        risk: "caution".into(),
                        path: "系统回收站（全部磁盘）".into(),
                        acc: "—".into(),
                        lock: "—".into(),
                        why: "你之前删进回收站的文件；清空后不可撤销，请确认不再需要恢复后再手动勾选".into(),
                        default_on: false,
                        pending: false,
                        samples: vec![],
                    });
                }
                report(emit, "回收站", done, total);
            });
        }

        for r in &rs {
            let (items, done, paths) = (&items, &done, &paths);
            s.spawn(move || {
                if let Some((it, np)) = run_rule(r, wl) {
                    items.lock().unwrap_or_else(|e| e.into_inner()).push(it);
                    paths.fetch_add(np, Ordering::Relaxed);
                }
                report(emit, &r.name, done, total);
            });
        }

        {
            let (items, done) = (&items, &done);
            s.spawn(move || {
                let (n, samples) = win::uninstall_leftovers();
                if n > 0 {
                    items.lock().unwrap_or_else(|e| e.into_inner()).push(ScanItem {
                        id: "reg_leftover".into(),
                        cat: "reg".into(),
                        name: "卸载残留项".into(),
                        tot: format!("{} 项", n),
                        mb: 0.0,
                        files: n as u64,
                        risk: "caution".into(),
                        path: samples
                            .first()
                            .cloned()
                            .unwrap_or_else(|| r"HKLM\SOFTWARE\...\Uninstall".into()),
                        acc: "—".into(),
                        lock: "—".into(),
                        why: "软件卸载后残留的失效记录（为防误伤系统，当前仅作展示）".into(),
                        default_on: false,
                        pending: false,
                        samples,
                    });
                }
                report(emit, "注册表残留", done, total);
            });
        }

        {
            let (items, done) = (&items, &done);
            s.spawn(move || {
                let list = win::broken_shortcut_paths();
                if !list.is_empty() {
                    let broken = list.len();
                    let bytes: u64 = list.iter().map(|(_, sz, _)| *sz).sum();
                    let samples: Vec<String> = list
                        .iter()
                        .take(12)
                        .map(|(p, _, target)| format!("{} → {}", p.to_string_lossy(), target))
                        .collect();
                    items.lock().unwrap_or_else(|e| e.into_inner()).push(ScanItem {
                        id: "lnk_broken".into(),
                        cat: "lnk".into(),
                        name: "无效快捷方式".into(),
                        tot: format!("{} 项", broken),
                        mb: to_mb(bytes),
                        files: broken as u64,
                        risk: "suggest".into(),
                        path: list[0].0.to_string_lossy().to_string(),
                        acc: "—".into(),
                        lock: "无".into(),
                        why: "桌面和开始菜单中指向已删除程序的空快捷方式，建议核对后再手动勾选清理".into(),
                        default_on: false,
                        pending: false,
                        samples,
                    });
                }
                report(emit, "无效快捷方式", done, total);
            });
        }

        {
            let (items, done) = (&items, &done);
            s.spawn(move || {
                let apps = win::installed_apps();
                for (i, a) in apps.iter().filter(|a| a.can_move).take(40).enumerate() {
                    items.lock().unwrap_or_else(|e| e.into_inner()).push(ScanItem {
                        id: format!("move_{}", i),
                        cat: "move".into(),
                        name: a.name.clone(),
                        tot: a.size_text.clone(),
                        mb: a.size_mb,
                        files: 0,
                        risk: "suggest".into(),
                        path: a.location.clone(),
                        acc: "—".into(),
                        lock: "—".into(),
                        why: a.reason.clone(),
                        default_on: false,
                        pending: false,
                        samples: vec![],
                    });
                }
                report(emit, "已安装软件", done, total);
            });
        }

        {
            let (items, done, truncated) = (&items, &done, &truncated);
            s.spawn(move || {
                if with_big {
                    let (hits, tr) = scan_big_files(500, 40, Duration::from_secs(25), wl);
                    *truncated.lock().unwrap_or_else(|e| e.into_inner()) = tr;
                    for (i, h) in hits.iter().enumerate() {
                        items.lock().unwrap_or_else(|e| e.into_inner()).push(ScanItem {
                            id: format!("big_{}", i),
                            cat: "big".into(),
                            name: h
                                .path
                                .file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_else(|| h.path.to_string_lossy().to_string()),
                            tot: fmt_size(h.bytes),
                            mb: to_mb(h.bytes),
                            files: 1,
                            risk: "caution".into(),
                            path: h.path.to_string_lossy().to_string(),
                            acc: rel_time(h.last),
                            lock: LOCK_LAZY.to_string(),
                            why: "超过 500 MB 的本地大文件，确认不再需要后再手动勾选".into(),
                            default_on: false,
                            pending: false,
                            samples: vec![],
                        });
                    }
                }
                report(emit, "大文件", done, total);
            });
        }
    });

    let mut all = items.into_inner().unwrap_or_else(|e| e.into_inner());
    let meta = [
        ("sys", "系统垃圾", "sys", 1u32),
        ("app", "软件缓存", "app", 1),
        ("reg", "注册表残留", "reg", 1),
        ("lnk", "无效快捷方式", "lnk", 1),
        ("move", "卸载与搬家", "move", 2),
        ("big", "大文件", "big", 2),
    ];
    let order: Vec<&str> = meta.iter().map(|m| m.0).collect();
    all.sort_by(|a, b| {
        let oa = order.iter().position(|c| *c == a.cat).unwrap_or(99);
        let ob = order.iter().position(|c| *c == b.cat).unwrap_or(99);
        oa.cmp(&ob)
            .then_with(|| b.mb.partial_cmp(&a.mb).unwrap_or(std::cmp::Ordering::Equal))
    });

    let mut categories = Vec::new();
    for (id, name, icon, group) in meta {
        let list: Vec<ScanItem> = all.iter().filter(|i| i.cat == id).cloned().collect();
        categories.push(Category {
            id: id.to_string(),
            name: name.to_string(),
            icon: icon.to_string(),
            group,
            items: list,
        });
    }

    let is_clean = |c: &str| matches!(c, "sys" | "app" | "reg" | "lnk");
    let total_mb: f64 = all.iter().filter(|i| is_clean(&i.cat)).map(|i| i.mb).sum();
    let default_mb: f64 = all
        .iter()
        .filter(|i| is_clean(&i.cat) && i.default_on)
        .map(|i| i.mb)
        .sum();

    let is_truncated = *truncated.lock().unwrap_or_else(|e| e.into_inner());
    ScanResult {
        categories,
        total_mb,
        default_mb,
        elapsed_ms: t0.elapsed().as_millis(),
        scanned_paths: paths.load(Ordering::Relaxed),
        truncated: is_truncated,
    }
}

pub fn files_for_item_with_rules(
    id: &str,
    cat: &str,
    path: &str,
    whitelist: &[String],
    custom_rules: &[CustomRule],
) -> Vec<(PathBuf, u64)> {
    if cat == "lnk" && id == "lnk_broken" {
        return win::broken_shortcut_paths()
            .into_iter()
            .filter(|(p, _, _)| !crate::util::is_whitelisted(p, whitelist))
            .map(|(p, sz, _)| (p, sz))
            .collect();
    }
    if cat == "big" || cat == "agent" || cat == "dup" {
        let Ok(clean) = validate_local_abs_path(path) else {
            return vec![];
        };
        if exec::forbidden_reason(&clean).is_some() {
            return vec![];
        }
        let p = PathBuf::from(&clean);
        if has_reparse_ancestor_or_self(&p)
            || is_in_sync_root(&p)
            || crate::util::is_whitelisted(&p, whitelist)
        {
            return vec![];
        }
        let Ok(md) = std::fs::symlink_metadata(&p) else {
            return vec![];
        };
        if cat == "agent" {
            let roots = crate::chat::installed_app_roots_pub();
            if !crate::chat::agent_path_allowed(&clean)
                || crate::chat::is_installed_app_root(&clean, &roots)
            {
                return vec![];
            }
        }
        if md.file_type().is_file() {
            return vec![(p, md.len())];
        }
        if cat == "agent" && md.file_type().is_dir() {
            let mut out = Vec::new();
            crate::util::walk_files(&p, &Filter::All, 8, whitelist, &mut out);
            return out;
        }
        return vec![];
    }
    let Some(r) = rules_with_custom(custom_rules).into_iter().find(|r| r.id == id) else {
        return vec![];
    };
    let mut out: Vec<(PathBuf, u64)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for root in expand_rule_paths(&r) {
        let mut tmp = Vec::new();
        crate::util::walk_files(&root, &r.filter, r.depth, whitelist, &mut tmp);
        for (p, len) in tmp {
            let key = canonical_key(&p);
            if seen.insert(key) {
                out.push((p, len));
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
    fn custom_pattern_guard_rejects_broad_or_unsafe() {
        assert!(validate_custom_pattern(r"C:\").is_err());
        assert!(validate_custom_pattern(r"C:\*").is_err());
        assert!(validate_custom_pattern(r"C:\Users\*").is_err());
        assert!(validate_custom_pattern(r"C:\Users\me\Documents").is_err());
        assert!(validate_custom_pattern(r"C:\Users\me\AppData\Local\Temp\..\..\Documents").is_err());
        assert!(validate_custom_pattern(r"\\server\share\a\b").is_err());
        assert!(validate_custom_pattern(r"%NO_SUCH_CLEANER_VAR%\a\b\c").is_err());
        assert!(validate_custom_pattern(r"D:\Build\Unity\Cache").is_ok());
    }

    #[test]
    fn canonical_dedup_prevents_double_count() {
        let dir = std::env::temp_dir().join(format!("cleaner-dedup-{}", random_token_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("x.tmp"), vec![1u8; 2048]).unwrap();
        let s = dir.to_string_lossy().to_string();
        let rule = Rule {
            id: "test_dup".into(),
            cat: "sys".into(),
            name: "测试去重".into(),
            risk: "safe".into(),
            why: "test".into(),
            patterns: vec![s.clone(), format!("{}\\", s.to_uppercase())],
            filter: Filter::All,
            depth: 2,
            default_on: false,
        };
        let (item, count) = run_rule(&rule, &[]).expect("应扫描到测试文件");
        assert_eq!(count, 1);
        assert_eq!(item.files, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn safety_rules_never_touch_chat_media_account_or_system_state() {
        let rs = rules_with_custom(&[]);
        assert!(rs.iter().any(|r| r.id == "sys_temp" && r.default_on));
        assert!(rs.iter().any(|r| r.id == "app_steam_cache" && r.default_on));
        assert!(
            !is_safe_temp_dir(Path::new(r"D:\Work"), r"D:\Work"),
            "普通工作目录不应被当作专用 TEMP 自动清理"
        );
        assert!(
            !is_safe_temp_dir(Path::new(r"C:\Users\Demo\Documents"), r"C:\Users\Demo\Documents"),
            "个人文档目录不应被当作专用 TEMP"
        );
        assert!(is_safe_temp_dir(Path::new(r"C:\Windows\Temp"), r"C:\Windows\Temp"));
        assert!(is_safe_temp_dir(
            Path::new(r"C:\Users\Demo\AppData\Local\Temp"),
            r"C:\Users\Demo\AppData\Local\Temp"
        ));
        for r in rs {
            if r.id == "app_steam" {
                assert!(!r.default_on, "Steam 未完成下载不应默认勾选");
            }
            for pat in &r.patterns {
                let low = pat.to_lowercase();
                for forbidden in [
                    "all_users",
                    "db_storage",
                    r"filestorage\image",
                    r"filestorage\video",
                    r"filestorage\file",
                    r"msg\attach",
                    r"msg\video",
                    r"\panther",
                    r"windows\installer",
                    r"pnpm\store",
                    "cookies",
                    "bookmarks",
                    "login data",
                    r"jianyingpro\user data\projects",
                    r"office6\backup",
                ] {
                    assert!(!low.contains(forbidden), "规则 {} 禁止包含敏感路径 {}", r.id, forbidden);
                }
            }
        }
    }

    #[test]
    fn dump_scan() {
        let res = run_scan_with_rules(&|_, _, _| {}, false, vec![], vec![]);
        println!(
            "total {:.2} GB / default {:.2} GB / paths {} / {} ms",
            res.total_mb / 1024.0,
            res.default_mb / 1024.0,
            res.scanned_paths,
            res.elapsed_ms
        );
    }
}
