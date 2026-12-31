use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use plate::ProviderKind;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

use crate::types::{ModelInfo, ProviderStatus};

/// Returns a clean environment for spawning vendor CLIs so we NEVER touch T3 Code's live userdata
/// or inherit stale Antigravity/SSH env vars.
pub fn clean_provider_env() -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars()
        .filter(|(k, _)| {
            let u = k.to_ascii_uppercase();
            !(u == "GEMINI_HOME"
                || u.starts_with("AGY_ACP_")
                || u.starts_with("AGY_CLI_FORCE")
                || u.starts_with("ANTIGRAVITY_")
                || u == "SSH_CONNECTION"
                || u == "BROWSER"
                || u == "ELECTRON_RUN_AS_NODE")
        })
        .collect();
    env.insert("NO_COLOR".into(), "1".into());
    env.insert("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into());
    env.insert(
        "OPENCODE_CONFIG_CONTENT".into(),
        r#"{"permission":{"*":"deny"}}"#.into(),
    );
    env
}

/// Profile names are display-only. A generated UUID selects the same private
/// CLI directory for sign-in, model discovery, account status, and inference.
pub fn account_env(
    kind: &ProviderKind,
    id: Option<uuid::Uuid>,
) -> anyhow::Result<HashMap<String, String>> {
    let mut env = clean_provider_env();
    let Some(id) = id else { return Ok(env) };
    let var = match kind {
        ProviderKind::Codex => "CODEX_HOME",
        ProviderKind::Claude => "CLAUDE_CONFIG_DIR",
        ProviderKind::Antigravity => "GEMINI_HOME",
        _ => anyhow::bail!("This CLI does not support separate account directories"),
    };
    let dir = plate::AppConfig::config_path()
        .with_file_name("accounts")
        .join(kind.id())
        .join(id.to_string());
    std::fs::create_dir_all(&dir)?;
    env.retain(|name, _| {
        ![
            var,
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "GOOGLE_API_KEY",
            "GEMINI_API_KEY",
        ]
        .iter()
        .any(|key| name.eq_ignore_ascii_case(key))
    });
    env.insert(var.into(), dir.to_string_lossy().into_owned());
    if matches!(kind, ProviderKind::Antigravity) {
        env.insert("AGY_ACP_FORCE_FILE_STORAGE".into(), "1".into());
        env.insert("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "1".into());
    }
    Ok(env)
}

pub fn command_for_provider(kind: &ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Antigravity => "agy",
        ProviderKind::Codex => "codex",
        ProviderKind::Claude => "claude",
        ProviderKind::Cursor => "cursor-agent",
        ProviderKind::OpenCode => "opencode",
        ProviderKind::Grok => "grok",
        ProviderKind::Kiro => "kiro-cli",
        ProviderKind::Pi => "pi",
        ProviderKind::OpenAiByok => "http",
        ProviderKind::AnthropicByok => "http",
        ProviderKind::GeminiByok => "http",
    }
}

pub fn login_command_for_provider(kind: &ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Antigravity => "agy login",
        ProviderKind::Codex => "codex login",
        ProviderKind::Claude => "claude auth login",
        ProviderKind::Cursor => "cursor-agent login",
        ProviderKind::OpenCode => "opencode auth login",
        ProviderKind::Grok => "grok login",
        ProviderKind::Kiro => "kiro-cli login",
        ProviderKind::Pi => "pi login",
        ProviderKind::OpenAiByok => "Set OpenAI API key in Settings",
        ProviderKind::AnthropicByok => "Set Anthropic API key in Settings",
        ProviderKind::GeminiByok => "Set Gemini API key in Settings",
    }
}

pub fn protocol_for_provider(kind: &ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Antigravity
        | ProviderKind::Cursor
        | ProviderKind::Kiro
        | ProviderKind::OpenCode => "acp",
        ProviderKind::Codex => "codex app-server",
        ProviderKind::Claude => "claude stream-json",
        ProviderKind::Grok => "grok-session",
        ProviderKind::Pi => "pi-cli",
        ProviderKind::OpenAiByok
        | ProviderKind::AnthropicByok
        | ProviderKind::GeminiByok => "byok-http-sse",
    }
}

pub fn fallback_models(kind: &ProviderKind) -> Vec<ModelInfo> {
    let effort_4 =
        || vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()];
    let effort_3 = || vec!["low".into(), "medium".into(), "high".into()];
    let effort_none = || Vec::<String>::new();

    match kind {
        ProviderKind::Antigravity => vec![
            ModelInfo {
                id: "gemini-helium".into(),
                name: "Gemini Helium".into(),
                description: "Fast default".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "gemini-4-neon".into(),
                name: "Gemini Neon".into(),
                description: "Balanced reasoning".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "gemini-4-carbon".into(),
                name: "Gemini Carbon".into(),
                description: "Deep reasoning".into(),
                supported_efforts: effort_3(),
            },
            ModelInfo {
                id: "gemini-4-hydrogen".into(),
                name: "Gemini Hydrogen".into(),
                description: "Lightweight".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "gemini-pro-orchestrator-neon".into(),
                name: "Orchestrator (Neon)".into(),
                description: "Multi-step orchestrator".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "gemini-pro-orchestrator".into(),
                name: "Orchestrator (Carbon)".into(),
                description: "Multi-step orchestrator".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "claude-sonnet-5-6".into(),
                name: "Claude Sonnet 5.6".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "claude-opus-5-6".into(),
                name: "Claude Opus 5.6".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "claude-sonnet-5-5".into(),
                name: "Claude Sonnet 5.5".into(),
                description: "".into(),
                supported_efforts: effort_3(),
            },
            ModelInfo {
                id: "claude-opus-5-5".into(),
                name: "Claude Opus 5.5".into(),
                description: "".into(),
                supported_efforts: effort_3(),
            },
        ],
        ProviderKind::Codex => vec![
            ModelInfo {
                id: "gpt-6.3-astra".into(),
                name: "GPT-6.3-Astra".into(),
                description: "Latest Codex flagship".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "gpt-6.2-astra".into(),
                name: "GPT-6.2-Astra".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "gpt-6.2-sol".into(),
                name: "GPT-6.2-Sol".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "gpt-6.1-terra".into(),
                name: "GPT-6.1 Terra".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "gpt-6.1-sol".into(),
                name: "GPT-6.1-Sol".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "gpt-6-astra".into(),
                name: "GPT-6-Astra".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "gpt-6-sol".into(),
                name: "GPT-6-Sol".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "gpt-6-luna".into(),
                name: "GPT-6-Luna".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "gpt-5.6-luna".into(),
                name: "GPT-5.6-Luna".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
        ],
        ProviderKind::Claude => vec![
            ModelInfo {
                id: "claude-opus-5-6".into(),
                name: "Claude Opus 5.6".into(),
                description: "Flagship reasoning".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "claude-sonnet-5-6".into(),
                name: "Claude Sonnet 5.6".into(),
                description: "Fast balanced flagship".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "claude-fable-5-2".into(),
                name: "Claude Fable 5.2".into(),
                description: "Deep synthesis & agents".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "claude-haiku-5-5".into(),
                name: "Claude Haiku 5.5".into(),
                description: "Ultra-fast low latency".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "claude-opus-5-5".into(),
                name: "Claude Opus 5.5".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "claude-sonnet-5-5".into(),
                name: "Claude Sonnet 5.5".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "claude-fable-5-1".into(),
                name: "Claude Fable 5.1".into(),
                description: "".into(),
                supported_efforts: effort_4(),
            },
            ModelInfo {
                id: "claude-sonnet-4-6".into(),
                name: "Claude Sonnet 4.6".into(),
                description: "".into(),
                supported_efforts: effort_3(),
            },
        ],
        ProviderKind::Cursor => vec![
            ModelInfo {
                id: "auto".into(),
                name: "Auto".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "sonnet-4.5".into(),
                name: "Sonnet 4.5".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
        ],
        ProviderKind::OpenCode => vec![
            ModelInfo {
                id: "opencode/glm-5.3-flash-free".into(),
                name: "GLM 5.3 Flash".into(),
                description: "".into(),
                supported_efforts: effort_3(),
            },
            ModelInfo {
                id: "opencode/big-pickle".into(),
                name: "Big Pickle".into(),
                description: "".into(),
                supported_efforts: effort_3(),
            },
        ],
        ProviderKind::Grok => vec![
            ModelInfo {
                id: "grok-4.7".into(),
                name: "Grok 4.7".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "grok-4.6".into(),
                name: "Grok 4.6".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
        ],
        ProviderKind::Kiro => vec![
            ModelInfo {
                id: "auto".into(),
                name: "Auto".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "claude-haiku-4.5".into(),
                name: "Claude Haiku 4.5".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
        ],
        ProviderKind::Pi => vec![ModelInfo {
            id: "default".into(),
            name: "Default".into(),
            description: "".into(),
            supported_efforts: effort_3(),
        }],
        ProviderKind::OpenAiByok => vec![
            ModelInfo {
                id: "gpt-5.4-mini".into(),
                name: "GPT-5.4 Mini".into(),
                description: "Fast multimodal".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "gpt-5.4".into(),
                name: "GPT-5.4".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "gpt-4.1-mini".into(),
                name: "GPT-4.1 Mini".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "gpt-4.1".into(),
                name: "GPT-4.1".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "gpt-4o-mini".into(),
                name: "GPT-4o Mini".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
        ],
        ProviderKind::AnthropicByok => vec![
            ModelInfo {
                id: "claude-opus-5-6".into(),
                name: "Claude Opus 5.6".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "claude-sonnet-5-6".into(),
                name: "Claude Sonnet 5.6".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "claude-fable-5-2".into(),
                name: "Claude Fable 5.2".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "claude-haiku-5-5".into(),
                name: "Claude Haiku 5.5".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "claude-opus-5-5".into(),
                name: "Claude Opus 5.5".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "claude-sonnet-5-5".into(),
                name: "Claude Sonnet 5.5".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "claude-sonnet-4-6".into(),
                name: "Claude Sonnet 4.6".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
        ],
        ProviderKind::GeminiByok => vec![
            ModelInfo {
                id: "gemini-2.5-flash".into(),
                name: "Gemini 2.5 Flash".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
            ModelInfo {
                id: "gemini-2.5-pro".into(),
                name: "Gemini 2.5 Pro".into(),
                description: "".into(),
                supported_efforts: effort_none(),
            },
        ],
    }
}

/// npm can leave a shell error message named opencode.exe when postinstall is blocked.
/// Check the actual target before starting even a background model-discovery probe.
fn windows_image(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut dos = [0u8; 64];
    if file.read_exact(&mut dos).is_err() || &dos[..2] != b"MZ" {
        return false;
    }
    let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    let mut signature = [0u8; 4];
    offset >= 64
        && file.seek(SeekFrom::Start(offset.into())).is_ok()
        && file.read_exact(&mut signature).is_ok()
        && signature == *b"PE\0\0"
}

fn usable_candidate(command: &str, path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if !command.eq_ignore_ascii_case("opencode") {
        return true;
    }
    let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("");
    if ext.eq_ignore_ascii_case("exe") {
        return windows_image(path);
    }
    #[cfg(unix)]
    if ext.is_empty() {
        use std::os::unix::fs::PermissionsExt;
        return path
            .metadata()
            .is_ok_and(|info| info.permissions().mode() & 0o111 != 0);
    }
    #[cfg(windows)]
    if ext.is_empty() {
        return windows_image(path);
    }
    let Ok(script) = std::fs::read_to_string(path) else {
        return false;
    };
    let script = script.to_ascii_lowercase().replace('/', "\\");
    let target = r"node_modules\@opencode\cli\bin\opencode.exe";
    !script.contains(target)
        || path
            .parent()
            .is_some_and(|dir| windows_image(&dir.join(target)))
}

pub fn resolve_executable(command: &str) -> Option<PathBuf> {
    if command == "http" {
        return None;
    }
    let exts = [".exe", ".EXE", ".cmd", ".CMD", ".bat", ".BAT", ""];

    // 1. Scan PATH
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            for ext in exts {
                let candidate = dir.join(format!("{}{}", command, ext));
                if usable_candidate(command, &candidate) {
                    return Some(candidate);
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut directories = vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from(
                "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS",
            ),
        ];
        if let Some(home) = home {
            directories.push(home.join(".local/bin"));
            directories.push(home.join(".opencode/bin"));
            directories.push(home.join(".cargo/bin"));
        }
        for directory in directories {
            let candidate = directory.join(command);
            if usable_candidate(command, &candidate) {
                return Some(candidate);
            }
        }
    }
