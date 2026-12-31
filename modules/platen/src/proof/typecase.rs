//! Inter is shipped with the app so native overlays and the Rune UI share metrics.
use std::sync::OnceLock;

use fontdue::{Font, FontSettings};
use tiny_skia::Pixmap;

pub const TRACKING: f32 = -0.06;

pub fn inter(semibold: bool) -> Option<&'static Font> {
    static REGULAR: OnceLock<Option<Font>> = OnceLock::new();
    static SEMIBOLD: OnceLock<Option<Font>> = OnceLock::new();
    let (slot, bytes): (_, &[u8]) = if semibold {
        (
            &SEMIBOLD,
            include_bytes!("../../../../artwork/type/Atkinson-Bold.ttf"),
        )
    } else {
        (
            &REGULAR,
            include_bytes!("../../../../artwork/type/Atkinson-Regular.ttf"),
        )
    };
    slot.get_or_init(|| Font::from_bytes(bytes, FontSettings::default()).ok())
        .as_ref()
}

pub fn advance(width: f32, size: f32) -> f32 {
    (width + size * TRACKING).max(0.)
}

pub fn measure_text(text: &str, px: f32, font: Option<&Font>) -> f32 {
    let Some(f) = font else {
        return text.chars().count() as f32 * px * 0.55;
    };
    text.chars()
        .map(|c| advance(f.metrics(c, px).advance_width, px))
        .sum()
}

pub fn fit(text: &str, px: f32, font: Option<&Font>, limit: f32) -> String {
    let text = text.trim();
    if measure_text(text, px, font) <= limit {
        return text.into();
    }
    let mut width = measure_text("…", px, font);
    for (i, c) in text.char_indices() {
        width +=
            font.map_or(px * 0.55, |f| advance(f.metrics(c, px).advance_width, px));
        if width > limit {
            return format!("{}…", text[..i].trim_end());
        }
    }
    text.into()
}

#[test]
fn bundled_faces_and_tracked_truncation() {
