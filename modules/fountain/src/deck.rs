#[path = "connections/stream.rs"]
pub mod acp;
#[path = "connections/reservoir.rs"]
pub mod byok;
#[path = "connections/claude_flow.rs"]
pub mod claude_stream;
#[path = "connections/conduits.rs"]
pub mod cli_runners;
#[path = "connections/codex_flow.rs"]
pub mod codex_app;
#[path = "connections/compatible.rs"]
pub mod compatible;
#[path = "protocol/layout.rs"]
pub mod decision;
#[path = "protocol/catalog.rs"]
pub mod discovery;
#[path = "protocol/fountainhead.rs"]
pub mod engine;
#[path = "connections/local_decision.rs"]
pub mod local_decision;
#[path = "protocol/proof.rs"]
pub mod types;

pub use cli_runners::test_byok_connection;
pub use decision::{AgentDecision, PlannedStep, extract_decision};
pub use discovery::{
    clean_provider_env, discover_provider, probe_all_providers, resolve_executable,
};
pub use engine::ProviderEngine;
pub use types::{
    ChatImage, ModelInfo, ProviderStatus, TurnDelta, TurnRequest, TurnResponse,
};
