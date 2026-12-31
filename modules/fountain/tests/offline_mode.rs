use fountain::{AgentDecision, ProviderEngine, TurnRequest, extract_decision};
use plate::{ByokConfig, ProviderKind, ReasoningEffort};
#[tokio::test]
#[ignore = "requires the installed anya-local alias; uses loopback inference only"]
async fn offline_mode_plans_and_answers_without_cloud() {
    let cfg = ByokConfig {
        local_only: true,
        openai_base_url: "http://127.0.0.1:11434/v1".into(),
        openai_vision: false,
        ..Default::default()
    };
    let engine = ProviderEngine::new();
    let mut request = TurnRequest {
        system_prompt: String::new(),
        prompt: "User: What is 7 times 6?".into(),
        images: vec![],
        model: "anya-local".into(),
        effort: ReasoningEffort::Low,
        new_session: true,
    };
    let result = engine
        .send_turn(&ProviderKind::OpenAiByok, &cfg, &request, None)
        .await
        .unwrap();
    assert!(
        matches!(extract_decision(&result.raw_text).unwrap(),AgentDecision::Done{summary,..} if summary.contains("42"))
    );
    request.prompt =
        "User: Type hello. Current screen: TextEdit editable id=e42, value empty."
            .into();
    request.new_session = false;
    let result = engine
        .send_turn(&ProviderKind::OpenAiByok, &cfg, &request, None)
        .await
        .unwrap();
    let AgentDecision::Steps { steps, .. } =
        extract_decision(&result.raw_text).unwrap()
    else {
        panic!("Expected typing action")
    };
    assert!(steps.iter().any(|step| step.tool == "type_text"
        && step.args["id"] == "e42"
        && step.args["text"] == "hello"));
    assert!(
        engine
            .send_turn(&ProviderKind::Codex, &cfg, &request, None)
            .await
            .is_err()
    );
    println!(
        "Offline answer, accessibility action and rejection of online provider passed."
    );
}
