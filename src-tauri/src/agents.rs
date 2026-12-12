use crate::model::{AgentInfo, ModelInfo, ProbeResult, Settings};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const OLLAMA_URL: &str = "http://127.0.0.1:11434/v1";

#[derive(Clone, Debug)]
pub enum ResolvedProvider {
    Http {
        id: &'static str,
        base_url: String,
        api_key: String,
    },
    CodexCli {
        bin: PathBuf,
        default_model: String,
    },
    ClaudeCli {
        bin: PathBuf,
    },
    Offline {
        reason: String,
    },
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default()
}

fn is_safe_cli_path(p: &Path) -> bool {
    if !p.is_file() {
        return false;
    }
    let Some(s) = p.to_str() else {
        return false;
    };
    !s.is_empty() && !s.chars().any(|c| "&|<>^%!\"\r\n\0".contains(c))
}

/// 在 PATH 及常见 Windows 安装目录查找真正可执行的 CLI（.exe 优先于 .cmd）
pub fn find_cli_binary(name: &str) -> Option<PathBuf> {
    let mut dirs_to_check: Vec<PathBuf> = Vec::new();
    if let Some(path_os) = std::env::var_os("PATH") {
        dirs_to_check.extend(std::env::split_paths(&path_os));
    }
    if let Some(roaming) = dirs::config_dir() {
        dirs_to_check.push(roaming.join("npm"));
    }
    if let Some(home) = dirs::home_dir() {
        dirs_to_check.push(home.join(".local").join("bin"));
        dirs_to_check.push(home.join(format!(".{name}")).join("local"));
        dirs_to_check.push(home.join(".volta").join("bin"));
        dirs_to_check.push(home.join("scoop").join("shims"));
    }
    if let Some(local) = dirs::data_local_dir() {
        dirs_to_check.push(local.join("Programs").join(name));
        dirs_to_check.push(local.join("pnpm"));
    }

    let exts = if cfg!(windows) {
        [".exe", ".cmd"]
    } else {
        ["", ""]
    };
    for ext in exts {
        let fname = format!("{name}{ext}");
        for dir in &dirs_to_check {
            let cand = dir.join(&fname);
            if is_safe_cli_path(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

fn parse_models(v: &serde_json::Value) -> Vec<ModelInfo> {
    let mut out = Vec::new();
    let Some(arr) = v.get("data").and_then(|d| d.as_array()) else {
        return out;
    };
    for m in arr {
        let Some(id) = m.get("id").and_then(|s| s.as_str()) else {
            continue;
        };
        let label = m
            .get("display_name")
            .and_then(|s| s.as_str())
            .unwrap_or(id)
            .to_string();
        let tools = m
            .get("supported_parameters")
            .and_then(|p| p.as_array())
            .map(|a| a.iter().any(|x| x.as_str() == Some("tools")))
            .unwrap_or_else(|| m.get("tool_call").and_then(|b| b.as_bool()).unwrap_or(false));
        let context = m
            .get("context_length")
            .or_else(|| m.get("context_window"))
            .and_then(|n| n.as_u64())
            .unwrap_or(0);

        let reasoning = m
            .get("reasoning")
            .and_then(|b| b.as_bool())
            .unwrap_or(false);

        let mut levels: Vec<String> = m
            .get("reasoning_levels")
            .and_then(|a| a.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if levels.is_empty() {
            levels = m
                .get("supported_reasoning_levels")
                .and_then(|a| a.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| {
                            x.get("effort")
                                .and_then(|e| e.as_str())
                                .map(|s| s.to_string())
                        })
                        .collect()
                })
                .unwrap_or_default();
        }

        out.push(ModelInfo {
            id: id.to_string(),
            label,
            tools,
            context,
            reasoning: reasoning || !levels.is_empty(),
            reasoning_levels: levels,
        });
    }
    out
}

/// 探测一个 OpenAI 兼容端点，返回模型列表（非本机回环强制 HTTPS）
pub async fn probe(base_url: &str, api_key: &str) -> ProbeResult {
    if let Err(err) = crate::util::validate_endpoint_url(base_url) {
        return ProbeResult {
            ok: false,
            status: 0,
            models: vec![],
            error: err,
        };
    }
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let mut req = client().get(&url);
    if !api_key.trim().is_empty() {
        req = req.bearer_auth(api_key.trim());
    }
    match req.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            if !resp.status().is_success() {
                let txt = resp.text().await.unwrap_or_default();
                return ProbeResult {
                    ok: false,
                    status,
                    models: vec![],
                    error: format!("HTTP {} · {}", status, txt.chars().take(160).collect::<String>()),
                };
            }
            match resp.json::<serde_json::Value>().await {
                Ok(v) => ProbeResult {
                    ok: true,
                    status,
                    models: parse_models(&v),
                    error: String::new(),
                },
                Err(e) => ProbeResult {
                    ok: false,
                    status,
                    models: vec![],
                    error: format!("响应不是合法的模型列表：{}", e),
                },
            }
        }
        Err(e) => ProbeResult {
            ok: false,
            status: 0,
            models: vec![],
            error: format!("连接失败：{}", e),
        },
    }
}

fn read_kv(path: &Path, keys: &[&str]) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    let Ok(s) = std::fs::read_to_string(path) else {
        return map;
    };
    for line in s.lines() {
        let l = line.trim();
        for k in keys {
            if l.starts_with(k) && l.contains('=') {
                let v = l.split_once('=').map(|x| x.1).unwrap_or("").trim();
                let v = v.trim_matches('"').to_string();
                if !v.is_empty() && !map.contains_key(*k) {
                    map.insert((*k).to_string(), v);
                }
            }
        }
    }
    map
}

fn codex_configured_model() -> String {
    let cfg = dirs::home_dir()
        .unwrap_or_default()
        .join(".codex")
        .join("config.toml");
    read_kv(&cfg, &["model"]).remove("model").unwrap_or_default()
}

/// 按当前设置解析实际调用的 AI 后端；auto 顺位：Codex CLI → Claude Code → Ollama
pub async fn resolve_provider(st: &Settings) -> Result<ResolvedProvider, String> {
    match st.mode.as_str() {
        "offline" => Ok(ResolvedProvider::Offline {
            reason: "当前已关闭 AI 助手。扫描、清理与卸载搬家仍可正常使用，随时可在「设置 → AI 助手」重新开启。".into(),
        }),
        "ollama" => {
            let url = if st.base_url.trim().is_empty() {
                OLLAMA_URL.to_string()
            } else {
                st.base_url.trim().to_string()
            };
            Ok(ResolvedProvider::Http {
                id: "ollama",
                base_url: url,
                api_key: String::new(),
            })
        }
        "custom" => {
            let url = st.base_url.trim().to_string();
            if url.is_empty() {
                return Err("请先在「设置 → AI 助手」填写自定义接口地址".into());
            }
            Ok(ResolvedProvider::Http {
                id: "custom",
                base_url: url,
                api_key: st.api_key.clone(),
            })
        }
        "codex" => match find_cli_binary("codex") {
            Some(bin) => Ok(ResolvedProvider::CodexCli {
                bin,
                default_model: codex_configured_model(),
            }),
            None => Err("未检测到可执行的 Codex CLI，请先安装并登录后重试，或在设置里切换为自动选择。".into()),
        },
        "claude" => match find_cli_binary("claude") {
            Some(bin) => Ok(ResolvedProvider::ClaudeCli { bin }),
            None => Err("未检测到可执行的 Claude Code，请先安装并登录后重试，或在设置里切换为自动选择。".into()),
        },
        _ => {
            // 兼容未知旧模式若存过自定义网关地址；否则默认 auto 顺位：Codex CLI → Claude Code → Ollama
            if st.mode != "auto" && !st.base_url.trim().is_empty() {
                return Ok(ResolvedProvider::Http {
                    id: "custom",
                    base_url: st.base_url.trim().to_string(),
                    api_key: st.api_key.clone(),
                });
            }
            if let Some(bin) = find_cli_binary("codex") {
                return Ok(ResolvedProvider::CodexCli {
                    bin,
                    default_model: codex_configured_model(),
                });
            }
            if let Some(bin) = find_cli_binary("claude") {
                return Ok(ResolvedProvider::ClaudeCli { bin });
            }
            if probe(OLLAMA_URL, "").await.ok {
                return Ok(ResolvedProvider::Http {
                    id: "ollama",
                    base_url: OLLAMA_URL.to_string(),
                    api_key: String::new(),
                });
            }
            Ok(ResolvedProvider::Offline {
                reason: "暂未检测到本机已安装的 Codex、Claude Code 或 Ollama。你可以安装任意一个后即开即用，或在「设置 → AI 助手」填写 DeepSeek / OpenAI 或本地代理等自定义接口；不连接 AI 也不影响清理与卸载搬家。".into(),
            })
        }
    }
}

/// 探测本机真正可用的 AI 来源（CLI 必须找到可执行文件才标记为 found）
pub async fn detect_agents() -> Vec<AgentInfo> {
    let mut out = Vec::new();
    let home = dirs::home_dir().unwrap_or_default();

    let ol = probe(OLLAMA_URL, "").await;

    let codex_bin = find_cli_binary("codex");
    let codex_cfg = home.join(".codex").join("config.toml");
    let codex_model = codex_configured_model();
    out.push(AgentInfo {
        id: "codex".into(),
        name: "Codex CLI".into(),
        kind: "cli".into(),
        found: codex_bin.is_some(),
        detail: if codex_bin.is_some() {
            if codex_model.is_empty() {
                "已就绪 · 直接复用本机登录（只读模式）".into()
            } else {
                format!("已就绪 · 默认模型 {}（只读模式）", codex_model)
            }
        } else if codex_cfg.exists() {
            "找到配置目录，但未检测到可执行的 codex 命令".into()
        } else {
            "未安装 · 安装并登录后可直接使用".into()
        },
        endpoint: String::new(),
        models: if codex_model.is_empty() {
            vec![]
        } else {
            vec![codex_model]
        },
    });

    let claude_bin = find_cli_binary("claude");
    let claude_dir_exists = home.join(".claude.json").exists() || home.join(".claude").exists();
    out.push(AgentInfo {
        id: "claude".into(),
        name: "Claude Code".into(),
        kind: "cli".into(),
        found: claude_bin.is_some(),
        detail: if claude_bin.is_some() {
            "已就绪 · 直接复用本机登录（只读模式）".into()
        } else if claude_dir_exists {
            "找到配置目录，但未检测到可执行的 claude 命令".into()
        } else {
            "未安装 · 安装并登录后可直接使用".into()
        },
        endpoint: String::new(),
        models: vec![],
    });

    out.push(AgentInfo {
        id: "ollama".into(),
        name: "Ollama".into(),
        kind: "local".into(),
        found: ol.ok,
        detail: if ol.ok {
            format!("运行中 · {} 个本地模型", ol.models.len())
        } else {
            "未运行 · 启动本地 Ollama 后可自动连上".into()
        },
        endpoint: OLLAMA_URL.into(),
        models: ol.models.iter().map(|m| m.id.clone()).collect(),
    });

    out
}
