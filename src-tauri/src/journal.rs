//! 事务日志：每次清理写一条 JSONL，记录删了什么、跳过什么、是否提权

use crate::model::JournalEntry;
use crate::util::{has_reparse_ancestor_or_self, is_reparse_point};
use std::path::PathBuf;

fn path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("cleaner")
        .join("journal.jsonl")
}

pub fn append(entries: &[JournalEntry]) -> Result<(), String> {
    if entries.is_empty() {
        return Ok(());
    }
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        if has_reparse_ancestor_or_self(dir) {
            return Err("日志父目录包含重解析点，已拒绝写入".into());
        }
    }
    if std::fs::symlink_metadata(&p).is_ok() && is_reparse_point(&p) {
        return Err("事务日志文件为重解析点，已拒绝写入".into());
    }
    let mut buf = String::new();
    for e in entries {
        let line = serde_json::to_string(e).map_err(|e| e.to_string())?;
        buf.push_str(&line);
        buf.push('\n');
    }
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
        .map_err(|e| e.to_string())?;
    f.write_all(buf.as_bytes()).map_err(|e| e.to_string())
}

pub fn list() -> Vec<JournalEntry> {
    let p = path();
    if !p.exists() || has_reparse_ancestor_or_self(&p) {
        return vec![];
    }
    let Ok(s) = std::fs::read_to_string(p) else {
        return vec![];
    };
    s.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<JournalEntry>(l).ok())
        .collect()
}

pub fn clear() -> Result<(), String> {
    let p = path();
    if let Some(dir) = p.parent() {
        if dir.exists() && has_reparse_ancestor_or_self(dir) {
            return Err("日志父目录包含重解析点，已拒绝清空".into());
        }
    }
    if std::fs::symlink_metadata(&p).is_ok() {
        if is_reparse_point(&p) {
            return Err("事务日志文件为重解析点，已拒绝删除".into());
        }
        std::fs::remove_file(&p).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn file_path() -> String {
    path().to_string_lossy().to_string()
}
