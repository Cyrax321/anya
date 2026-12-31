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
