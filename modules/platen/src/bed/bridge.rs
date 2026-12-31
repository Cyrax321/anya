use std::ffi::{CStr, CString, c_char, c_void};

use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;

unsafe extern "C" {
    fn press_ocr(bytes: *const u8, length: usize) -> *mut c_char;
    fn press_permissions() -> i32;
    fn press_windows() -> *mut c_char;
    fn press_snapshot(window: isize, limit: usize, keep: bool) -> *mut c_char;
    fn press_ax_action(
        id: *const c_char,
        action: *const c_char,
        value: *const c_char,
    ) -> bool;
    fn press_window_action(window: isize, action: i32) -> bool;
    fn press_display_bounds(rect: *mut i32);
    fn press_grab(
        window: isize,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        width: i32,
        height: i32,
        pixels: *mut u8,
    ) -> bool;
    fn press_mouse(
        kind: i32,
        button: i32,
        x: i32,
        y: i32,
        clicks: i32,
        flags: u64,
    ) -> bool;
    fn press_scroll(dx: i32, dy: i32) -> bool;
    fn press_key(
        code: u16,
        down: bool,
        flags: u64,
        text: *const u16,
        len: usize,
    ) -> bool;
    fn press_mark_fixture() -> bool;
    fn press_clip_files(json: *const c_char) -> bool;
    fn free(ptr: *mut c_void);
}

pub fn permissions() -> (bool, bool) {
    let flags = unsafe { press_permissions() };
    (flags & 1 != 0, flags & 2 != 0)
}

fn receive_json<T: DeserializeOwned>(raw: *mut c_char) -> Result<T> {
    ensure!(
        !raw.is_null(),
        "The selected window is unavailable. Check Accessibility access."
    );
    let result = serde_json::from_slice(unsafe { CStr::from_ptr(raw) }.to_bytes());
    unsafe { free(raw.cast()) };
    Ok(result?)
}

pub(crate) fn windows<T: DeserializeOwned>() -> Result<T> {
    receive_json(unsafe { press_windows() })
}

pub(crate) fn snapshot<T: DeserializeOwned>(
    window: isize,
    limit: usize,
    keep: bool,
) -> Result<T> {
    receive_json(unsafe { press_snapshot(window, limit, keep) })
}

pub(crate) fn action(id: &str, action: &str, value: &str) -> Result<bool> {
    let id = CString::new(id)?;
    let action = CString::new(action)?;
    let value = CString::new(value)?;
    Ok(unsafe { press_ax_action(id.as_ptr(), action.as_ptr(), value.as_ptr()) })
}

pub(crate) fn window_action(window: isize, action: i32) -> Result<()> {
    ensure!(
        unsafe { press_window_action(window, action) },
        "Window action unavailable"
    );
    Ok(())
}

pub(crate) fn display_bounds() -> (i32, i32, i32, i32) {
    let mut bounds = [0; 4];
    unsafe { press_display_bounds(bounds.as_mut_ptr()) };
    (bounds[0], bounds[1], bounds[2], bounds[3])
}

pub(crate) fn grab(
    window: Option<isize>,
    bounds: (i32, i32, i32, i32),
    size: (i32, i32),
) -> Result<Vec<u8>> {
    let (x, y, width, height) = bounds;
    let (out_w, out_h) = size;
    ensure!(
        width > 0 && height > 0 && out_w > 0 && out_h > 0,
        "Invalid capture size"
    );
    let len = (usize::try_from(out_w)?)
        .checked_mul(usize::try_from(out_h)?)
        .and_then(|count| count.checked_mul(4))
        .context("Capture is too large")?;
    let mut pixels = vec![0; len];
    let ok = unsafe {
        press_grab(
            window.unwrap_or(0),
            x,
            y,
            width,
            height,
            out_w,
            out_h,
            pixels.as_mut_ptr(),
        )
    };
    ensure!(
        ok,
        "Screen capture failed. Check Screen Recording access and the selected window."
    );
    Ok(pixels)
}

pub(crate) fn mouse(
    kind: i32,
    button: i32,
    point: (i32, i32),
    clicks: i32,
    flags: u64,
) -> Result<()> {
    ensure!(
        unsafe { press_mouse(kind, button, point.0, point.1, clicks, flags) },
        "Mouse input unavailable"
    );
    Ok(())
}

pub(crate) fn scroll(dx: i32, dy: i32) -> Result<()> {
    ensure!(unsafe { press_scroll(dx, dy) }, "Scrolling unavailable");
    Ok(())
}

pub(crate) fn key(code: u16, down: bool, flags: u64, text: &[u16]) -> Result<()> {
    ensure!(
        unsafe { press_key(code, down, flags, text.as_ptr(), text.len()) },
        "Keyboard input unavailable"
    );
    Ok(())
}

pub(crate) fn clip_files(paths: &[std::path::PathBuf]) -> Result<()> {
    let json = CString::new(serde_json::to_string(paths)?)?;
    ensure!(
        unsafe { press_clip_files(json.as_ptr()) },
        "Could not write files to the pasteboard"
    );
    Ok(())
}

pub fn event_mark_fixture() -> bool {
    unsafe { press_mark_fixture() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn quartz_retains_injected_event_watermark() {
        assert!(super::event_mark_fixture());
    }
}

unsafe extern "C" {
    fn press_overlay(
        bytes: *const u8,
        length: usize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    );
    fn press_cursor(label: *const c_char, x: i32, y: i32);
}

pub(crate) fn overlay(png: &[u8], bounds: (i32, i32, i32, i32)) {
    unsafe {
        press_overlay(
            png.as_ptr(),
            png.len(),
            bounds.0,
            bounds.1,
            bounds.2,
            bounds.3,
        )
    }
}

pub(crate) fn cursor(text: Option<&str>, x: i32, y: i32) {
    let label = text.and_then(|label| CString::new(label).ok());
    unsafe {
        press_cursor(
            label.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
            x,
            y,
        )
    }
}

unsafe extern "C" {
    fn press_observe_hand(callback: extern "C" fn(i32)) -> bool;
    fn press_end_hand();
}
pub fn observe_hand(callback: extern "C" fn(i32)) -> bool {
    unsafe { press_observe_hand(callback) }
}
pub fn end_hand() {
    unsafe { press_end_hand() };
}

unsafe extern "C" {
    fn press_cursor_motion(
        label: *const c_char,
        x: i32,
        y: i32,
        duration: u64,
        ripple: bool,
    );
}
pub(crate) fn cursor_motion(text: &str, x: i32, y: i32, duration: u64, ripple: bool) {
    let text = CString::new(text.replace('\0', "")).expect("NUL bytes removed");
    unsafe { press_cursor_motion(text.as_ptr(), x, y, duration, ripple) };
}

/// Read screen-image text locally, without sending pixels to a text model.
pub fn image_text(bytes: &[u8]) -> Result<serde_json::Value> {
    receive_json(unsafe { press_ocr(bytes.as_ptr(), bytes.len()) })
}
