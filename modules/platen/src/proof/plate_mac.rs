use super::ScreenshotScope;
use crate::{bridge, index::enumerate_visible_windows};

pub(super) fn resolve_scope_bounds(
    scope: ScreenshotScope,
) -> (Option<isize>, i32, i32, i32, i32) {
    match scope {
        ScreenshotScope::Region {
            left,
            top,
            width,
            height,
        } => (None, left, top, width, height),
        ScreenshotScope::Window => {
            if let Some(window) = enumerate_visible_windows()
                .into_iter()
                .find(|window| window.is_foreground)
            {
                let r = window.rect;
                return (Some(window.hwnd), r.left, r.top, r.width(), r.height());
            }
            let (left, top, width, height) = bridge::display_bounds();
            (None, left, top, width, height)
        }
        ScreenshotScope::Screen => {
            let (left, top, width, height) = bridge::display_bounds();
            (None, left, top, width, height)
        }
    }
}

pub(crate) fn capture_scaled_bgra(
    window: Option<isize>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    width: i32,
    height: i32,
) -> anyhow::Result<Vec<u8>> {
    bridge::grab(window, (x, y, w, h), (width, height))
}
