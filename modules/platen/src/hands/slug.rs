#[cfg(target_os = "macos")]
#[path = "cursor_mac.rs"]
mod mac;
#[cfg(windows)]
#[path = "slug_win.rs"]
mod win;

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(windows)]
pub use win::*;
