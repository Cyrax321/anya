use fountain::{AgentDecision, TurnRequest, byok::WarmByokClient, extract_decision};
use plate::{ByokConfig, ProviderKind, ReasoningEffort};

#[tokio::test]
#[ignore = "uses the already-installed Ollama model; executes no desktop actions"]
async fn local_text_model_plans_from_accessibility_text() {
    let cfg = ByokConfig {
        openai_base_url: "http://127.0.0.1:11434/v1".into(),
        openai_preset: "ollama".into(),
        openai_vision: false,
        ..Default::default()
    };
    let result=WarmByokClient::new().send_turn(&ProviderKind::OpenAiByok,&cfg,&TurnRequest {
        system_prompt:press::prompt::TEXT_DESKTOP.into(),
