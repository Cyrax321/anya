#[cfg(target_os = "macos")]
#[path = "feed_mac.rs"]
mod mac;
#[cfg(windows)]
#[path = "feed_win.rs"]
mod win;

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(windows)]
pub use win::*;
