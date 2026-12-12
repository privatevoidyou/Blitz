use crate::model::Settings;
use crate::util::atomic_write_bytes;
use std::path::PathBuf;

fn path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("cleaner")
        .join("settings.json")
}

/// 界面读取用：文件不存在时返回默认值；损坏时也返回默认值以便页面可打开修复
pub fn load() -> Settings {
    load_strict().unwrap_or_default()
}

/// 变更操作用（fail-closed）：若配置文件存在但无法读取、是重解析点或 JSON 损坏，绝不静默丢弃白名单
pub fn load_strict() -> Result<Settings, String> {
    let p = path();
    if std::fs::symlink_metadata(&p).is_ok() && crate::util::has_reparse_ancestor_or_self(&p) {
        return Err("配置文件路径包含重解析点，为防止配置被劫持已中止操作".into());
    }
    match std::fs::read_to_string(&p) {
        Ok(s) => serde_json::from_str::<Settings>(s.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("配置文件损坏（为防止丢失白名单保护已中止操作）：{e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(format!("无法读取配置文件（已保守中止操作）：{e}")),
    }
}

pub fn save(s: &Settings) -> Result<(), String> {
    let p = path();
    let txt = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    atomic_write_bytes(&p, txt.as_bytes())
}

pub fn config_path() -> String {
    path().to_string_lossy().to_string()
}
