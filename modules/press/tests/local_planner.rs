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
        prompt:"User: Type hello into the visible text field. CURRENT SCREEN: TextEdit on macOS. Enabled editable field id=e42, name=Document, value=empty. Return the next action only.".into(),
        images:vec![],model:"qwen3:4b".into(),effort:ReasoningEffort::Low,new_session:true,
    },None).await.unwrap();
    let AgentDecision::Steps { steps, .. } =
        extract_decision(&result.raw_text).unwrap()
    else {
        panic!("Expected an action plan")
    };
    assert!(steps.iter().any(|step| step.tool == "type_text"
        && step.args["id"] == "e42"
        && step.args["text"] == "hello"));
    println!(
        "Local planner selected the supplied accessibility target without image input"
    );
}
