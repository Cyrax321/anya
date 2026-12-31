#[path = "edition/stack.rs"]
mod agenda;
#[path = "edition/board.rs"]
mod bot;
#[path = "operation/transfer.rs"]
pub mod executor;
#[path = "operation/impression.rs"]
pub mod harness;
#[path = "edition/shortcut.rs"]
mod local;
#[path = "edition/lookup.rs"]
mod search;
#[path = "edition/outline.rs"]
mod shapes;
pub use forme as prompt;
#[cfg(windows)]
#[path = "operation/sample.rs"]
pub mod sandbox;

pub use executor::{ExecutedAction, ToolExecutor};
pub use harness::{AgentHarness, AgentRunOutcome, LiveStatus, SessionTurn};
pub use prompt::SYSTEM_PROMPT;
#[cfg(windows)]
pub use sandbox::{
    SandboxHandle, TestCaseResult, TestMode, run_sandbox_deterministic_tests,
    run_sandbox_window_process, run_test_case,
};

/// App launches use the OS launcher and do not require screen inspection.
pub fn local_app_launch(goal: &str) -> bool {
    let apps = platen::AppCatalog::new_indexed();
    local::launch_with_catalog(goal, Some(&apps))
        .is_some_and(|(tool, _)| tool == "open_app")
}
