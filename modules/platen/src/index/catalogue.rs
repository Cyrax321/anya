#[cfg(windows)]
#[path = "chromium_sheet.rs"]
pub mod chromium;
#[path = "register.rs"]
pub mod engine;
#[path = "entry.rs"]
pub mod types;
#[path = "feed.rs"]
pub mod watcher;

pub use engine::{
    UiaActionResult, UiaEngine, enumerate_visible_windows, is_browser_process,
    is_self_window, score_browser_tab_match,
};
pub use types::{BrowserTab, Rect, UiAction, UiNode, UiSnapshot, WindowInfo};
pub use watcher::UiaEventWatcher;
