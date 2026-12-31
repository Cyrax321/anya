use fountain::{
    AgentDecision, ChatImage, TurnRequest, byok::WarmByokClient,
    compatible::compatible_models, extract_decision,
};
use plate::{ByokConfig, ProviderKind, ReasoningEffort};

/// Requires an already-running Ollama and an already-installed local model.
#[tokio::test]
#[ignore = "uses the local model server; never downloads a model"]
async fn installed_ollama_text_model_returns_a_desktop_decision_without_a_key() {
    let model = std::env::var("ANYA_LOCAL_MODEL").unwrap_or_else(|_| "qwen3:4b".into());
    let config = ByokConfig {
        openai_base_url: "http://127.0.0.1:11434/v1".into(),
        openai_preset: "ollama".into(),
        openai_vision: false,
        ..Default::default()
    };
    let models = compatible_models(&config).await.unwrap();
    assert!(
        models.iter().any(|item| item.id == model),
        "Install the selected model before running this test"
    );
    let started = std::time::Instant::now();
    let result=WarmByokClient::new().send_turn(&ProviderKind::OpenAiByok,&config,&TurnRequest {
        system_prompt:"Return exactly one JSON object with a done string. Do not use tools. /no_think".into(),
        prompt:"Return {\"done\":\"READY\"}.".into(),
        images:vec![ChatImage {mime_type:"image/png".into(),base64_data:"This image must be omitted".into()}],
        model,effort:ReasoningEffort::Low,new_session:true,
    },None).await.unwrap();
    assert!(
        matches!(extract_decision(&result.raw_text).unwrap(),AgentDecision::Done{summary,..} if summary=="READY")
    );
    println!(
        "Local text inference succeeded in {:.1}s; {} models discovered",
        started.elapsed().as_secs_f64(),
        models.len()
    );
}
