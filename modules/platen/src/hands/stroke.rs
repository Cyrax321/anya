#[path = "stroke_order.rs"]
mod order;
pub use order::*;

#[cfg(target_os = "macos")]
#[path = "stroke_mac.rs"]
mod mac;
#[cfg(windows)]
#[path = "stroke_win.rs"]
mod win;

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(windows)]
pub use win::*;
