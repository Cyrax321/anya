use anyhow::{Context, Result, ensure};
use plate::{AppConfig, ProviderKind};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Draft {
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub request: u64,
}

pub fn configuration(
    current: &AppConfig,
    draft: &Draft,
    require_model: bool,
) -> Result<AppConfig> {
    let mut config = current.clone();
    let kind =
        ProviderKind::from_id(&draft.provider).unwrap_or(ProviderKind::OpenAiByok);
    ensure!(
        ProviderKind::from_id(&draft.provider).is_some()
            || [
                "offline",
                "ollama",
                "lmstudio",
                "llamacpp",
                "mlx",
                "jan",
                "openrouter",
                "groq",
                "deepseek",
                "mistral",
                "together",
                "xai"
            ]
            .contains(&draft.provider.as_str()),
        "Unknown connection"
    );
    if require_model {
        ensure!(
            !draft.model.trim().is_empty(),
            "Choose an installed model, or enter its exact model ID"
        );
    }
    config.provider = kind.clone();
    config.model = draft.model.trim().into();
    config.byok.local_only = draft.provider == "offline";
    match kind {
        ProviderKind::OpenAiByok => {
            config.byok.openai_base_url =
                fountain::compatible::compatible_base(&draft.endpoint)?
                    .to_string()
                    .trim_end_matches('/')
                    .into();
            config.byok.openai_api_key = draft.key.trim().into();
            config.byok.openai_preset = draft.provider.clone();
            config.byok.openai_vision = draft.vision;
            if draft.provider == "offline" {
                config.model = "anya-local".into();
                config.byok.openai_base_url = "http://127.0.0.1:11434/v1".into();
                config.byok.openai_api_key.clear();
                config.byok.openai_vision = false;
            }
        }
        ProviderKind::AnthropicByok => {
            config.byok.anthropic_api_key = draft.key.trim().into();
        }
        ProviderKind::GeminiByok => {
            config.byok.gemini_api_key = draft.key.trim().into();
        }
        _ => {}
    }
    // This Mac interface edits the main connection rather than a hidden Windows account.
    for account in &mut config.accounts {
        if account.kind == kind {
            account.selected = false;
        }
    }
    Ok(config)
}

pub fn profile(config: &AppConfig) -> serde_json::Value {
    let api = config.api();
    let (provider, endpoint, key, vision) = match config.provider {
        ProviderKind::OpenAiByok => {
            let provider = if !api.openai_preset.is_empty() {
                api.openai_preset.clone()
            } else if api.openai_base_url.contains(":11434") {
                "ollama".into()
            } else if api.openai_base_url.contains(":1234") {
                "lmstudio".into()
            } else {
                "openai-byok".into()
            };
            (
                provider,
                api.openai_base_url.as_str(),
                api.openai_api_key.as_str(),
                api.openai_vision,
            )
        }
        ProviderKind::AnthropicByok => (
            config.provider.id().into(),
            api.anthropic_base_url.as_str(),
            api.anthropic_api_key.as_str(),
            true,
        ),
        ProviderKind::GeminiByok => (
            config.provider.id().into(),
            api.gemini_base_url.as_str(),
            api.gemini_api_key.as_str(),
            true,
        ),
        _ => (
            config.provider.id().into(),
            api.openai_base_url.as_str(),
            "",
            false,
        ),
    };
    serde_json::json!({"provider":provider,"model":config.model,"endpoint":endpoint,"key":key,"vision":vision,"glide":config.cursor_glide_ms})
}

pub fn parse(text: Option<&str>) -> Result<Draft> {
    serde_json::from_str(text.context("Missing connection details")?)
        .context("Invalid connection details")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modes_switch_without_losing_local_mode_guards() {
        let original = AppConfig::default();
        let draft=parse(Some(r#"{"provider":"offline","model":"cloud-placeholder","endpoint":"https://wrong.example/v1","vision":true}"#)).unwrap();
        let local = configuration(&original, &draft, true).unwrap();
        assert!(local.api().local_only);
        assert_eq!(local.model, "anya-local");
        assert_eq!(local.api().openai_base_url, "http://127.0.0.1:11434/v1");
        assert!(!local.api().openai_vision);
        let draft =
            parse(Some(r#"{"provider":"codex","model":"gpt-6.1-sol"}"#)).unwrap();
        let online = configuration(&local, &draft, true).unwrap();
        assert_eq!(online.provider, ProviderKind::Codex);
        assert!(!online.api().local_only);
    }
}
