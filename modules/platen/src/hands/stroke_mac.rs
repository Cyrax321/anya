use std::{thread, time::Duration};

use anyhow::{Context, Result, bail, ensure};

use super::{
    DragOptions, MouseButton, WindowAction, catmull_rom_resample, subdivide_polyline,
};
use crate::{CursorAnimator, bridge, index::enumerate_visible_windows};

pub struct BatchCursorScope;
impl BatchCursorScope {
    pub fn enter() -> Self {
        Self
    }
}

pub fn is_synthetic_escape_active() -> bool {
    false
}
pub fn is_synthetic_pointer_active() -> bool {
    false
}

fn mouse(
    kind: i32,
    button: MouseButton,
    point: (i32, i32),
    clicks: i32,
    flags: u64,
) -> Result<()> {
    let button = match button {
        MouseButton::Left => 0,
        MouseButton::Right => 1,
        MouseButton::Middle => 2,
    };
    bridge::mouse(kind, button, point, clicks, flags)
}

fn target(window: isize, p: (i32, i32)) -> Result<()> {
    if window == 0 {
        return Ok(());
    }
    let windows = enumerate_visible_windows();
    let hit = windows.iter().find(|info| {
        p.0 >= info.rect.left
            && p.0 < info.rect.right
            && p.1 >= info.rect.top
            && p.1 < info.rect.bottom
    });
    ensure!(
        hit.is_some_and(|info| info.hwnd == window),
        "The target window is covered or moved"
    );
    Ok(())
}

pub fn hover_point(window: isize, x: i32, y: i32) -> Result<()> {
    target(window, (x, y))?;
    mouse(0, MouseButton::Left, (x, y), 0, 0)
}

pub fn window_tap(window: isize, x: i32, y: i32) -> Result<()> {
    mouse_click(window, x, y, false, false)
}

pub fn mouse_click(
    window: isize,
    x: i32,
    y: i32,
    right: bool,
    double: bool,
) -> Result<()> {
    let point = (x, y);
    target(window, point)?;
    let button = if right {
        MouseButton::Right
    } else {
        MouseButton::Left
    };
    for clicks in 1..=if double { 2 } else { 1 } {
        mouse(1, button, point, clicks, 0)?;
        mouse(2, button, point, clicks, 0)?;
    }
    Ok(())
}

fn gesture(
    path: &[(i32, i32)],
    button: MouseButton,
    flags: u64,
    hold: u64,
    step: u64,
    cursor: Option<&CursorAnimator>,
    cancelled: impl Fn() -> bool,
) -> Result<()> {
    let Some(&start) = path.first() else {
        return Ok(());
    };
    mouse(0, button, start, 0, flags)?;
    mouse(1, button, start, 1, flags)?;
    let mut last = start;
    let run = (|| {
        thread::sleep(Duration::from_millis(hold));
        for point in path.iter().copied().skip(1) {
            ensure!(!cancelled(), "Gesture cancelled");
            mouse(3, button, point, 1, flags)?;
            last = point;
            if let Some(cursor) = cursor {
                cursor.follow(point.0, point.1);
            }
            thread::sleep(Duration::from_millis(step));
        }
        Ok(())
    })();
    let release = mouse(2, button, last, 1, flags);
    run.and(release)
}

pub fn mouse_drag(window: isize, fx: i32, fy: i32, tx: i32, ty: i32) -> Result<()> {
    mouse_drag_ext(window, fx, fy, tx, ty, &DragOptions::default())
}

pub fn mouse_drag_ext(
    window: isize,
    fx: i32,
    fy: i32,
    tx: i32,
    ty: i32,
    options: &DragOptions<'_>,
) -> Result<()> {
    mouse_drag_ext_tracked(window, fx, fy, tx, ty, options, None)
}

pub fn mouse_drag_ext_tracked(
    window: isize,
    fx: i32,
    fy: i32,
    tx: i32,
    ty: i32,
    options: &DragOptions<'_>,
    cursor: Option<&CursorAnimator>,
) -> Result<()> {
    target(window, (fx, fy))?;
    ensure!(
        !options.relative,
        "Relative mouse drags require a supported Windows input target"
    );
    let steps = options.steps.unwrap_or(18).clamp(1, 160);
    let points: Vec<_> = (0..=steps)
        .map(|idx| {
            let t = f64::from(idx) / f64::from(steps);
            (fx.saturating_add((f64::from(tx.saturating_sub(fx))*t).round() as i32),
         fy.saturating_add((f64::from(ty.saturating_sub(fy))*t).round() as i32))
        })
        .collect();
    gesture(
        &points,
        options.button.unwrap_or(MouseButton::Left),
        options
            .modifiers
            .unwrap_or("")
            .split('+')
            .fold(0, |bits, item| bits | modifier(item)),
        options.hold_ms.unwrap_or(34).min(1500),
        options.step_ms.unwrap_or(12).min(80),
        cursor,
        || false,
    )
}

pub fn mouse_drag_drop(
    window: isize,
    fx: i32,
    fy: i32,
    destination: Option<isize>,
    tx: i32,
    ty: i32,
) -> Result<()> {
    mouse_drag_drop_tracked(window, fx, fy, destination, tx, ty, None)
}

pub fn mouse_drag_drop_tracked(
    window: isize,
    fx: i32,
    fy: i32,
    destination: Option<isize>,
    tx: i32,
    ty: i32,
    cursor: Option<&CursorAnimator>,
) -> Result<()> {
    if let Some(destination) = destination {
        target(destination, (tx, ty))?;
    }
    mouse_drag_ext_tracked(window, fx, fy, tx, ty, &DragOptions::default(), cursor)
}

pub fn mouse_draw_strokes(
    window: isize,
    strokes: &[Vec<(i32, i32)>],
    smooth: bool,
) -> Result<usize> {
    mouse_draw_strokes_tracked(window, strokes, smooth, None)
}

pub fn mouse_draw_strokes_tracked(
    window: isize,
    strokes: &[Vec<(i32, i32)>],
    smooth: bool,
    cursor: Option<&CursorAnimator>,
) -> Result<usize> {
    draw_paced(window, strokes, smooth, cursor, false, || false)
}

pub fn draw_paced(
    window: isize,
    strokes: &[Vec<(i32, i32)>],
    smooth: bool,
    cursor: Option<&CursorAnimator>,
    _: bool,
    cancelled: impl Fn() -> bool,
) -> Result<usize> {
    ensure!(!strokes.is_empty(), "Supply at least one stroke");
    let mut count = 0;
    for path in strokes.iter().filter(|path| path.len() >= 2) {
        ensure!(!cancelled(), "Drawing cancelled");
        target(window, path[0])?;
        let dense = if smooth {
            catmull_rom_resample(path, 8.0)
        } else {
            subdivide_polyline(path, 10.0)
        };
        gesture(&dense, MouseButton::Left, 0, 20, 8, cursor, &cancelled)?;
        count += 1;
    }
    Ok(count)
}

pub fn mouse_scroll(
    window: isize,
    point: (i32, i32),
    direction: &str,
    ticks: i32,
) -> Result<()> {
    hover_point(window, point.0, point.1)?;
    let amount = ticks.clamp(1, 40);
    match direction.to_ascii_lowercase().as_str() {
        "up" => bridge::scroll(0, amount),
        "down" => bridge::scroll(0, -amount),
        "left" => bridge::scroll(amount, 0),
        "right" => bridge::scroll(-amount, 0),
        _ => bail!("Unrecognized scroll direction"),
    }
}

pub fn type_unicode_text(text: &str) -> Result<()> {
    for scalar in text.chars() {
        let mut encoded = [0; 2];
        let units = scalar.encode_utf16(&mut encoded);
        bridge::key(0, true, 0, units)?;
        bridge::key(0, false, 0, units)?;
    }
    Ok(())
}

fn modifier(key: &str) -> u64 {
    match key.trim().to_ascii_lowercase().as_str() {
        "shift" => 1 << 17,
        "control" | "ctrl" | "command" | "cmd" | "super" | "win" => 1 << 20,
        "alt" | "opt" | "option" => 1 << 19,
        _ => 0,
    }
}

fn key_code(key: &str) -> Option<u16> {
    Some(match key {
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "1" => 18,
        "2" => 19,
        "3" => 20,
        "4" => 21,
        "6" => 22,
        "5" => 23,
        "=" => 24,
        "9" => 25,
        "7" => 26,
        "-" => 27,
        "8" => 28,
        "0" => 29,
        "]" => 30,
        "o" => 31,
        "u" => 32,
        "[" => 33,
        "i" => 34,
        "p" => 35,
        "enter" | "return" => 36,
        "l" => 37,
        "j" => 38,
        "'" => 39,
        "k" => 40,
        ";" => 41,
        "\\" => 42,
        "," => 43,
        "/" => 44,
        "n" => 45,
        "m" => 46,
        "." => 47,
        "tab" => 48,
        "space" => 49,
        "`" => 50,
        "backspace" => 51,
        "escape" | "esc" => 53,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f3" => 99,
        "f8" => 100,
        "f9" => 101,
        "f11" => 103,
        "f10" => 109,
        "f12" => 111,
        "home" => 115,
        "pageup" => 116,
        "delete" | "del" => 117,
        "f4" => 118,
        "end" => 119,
        "f2" => 120,
        "pagedown" => 121,
        "f1" => 122,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        _ => return None,
    })
}

pub fn send_hotkey(combo: &str) -> Result<()> {
    let mut flags = 0;
    let mut code = None;
    for part in combo.split('+').map(str::trim) {
        if modifier(part) != 0 {
            flags |= modifier(part);
        } else {
            ensure!(code.is_none(), "A shortcut has one main key");
            code = key_code(&part.to_ascii_lowercase());
        }
    }
    let code = code.context("Unrecognized shortcut")?;
    bridge::key(code, true, flags, &[])?;
    bridge::key(code, false, flags, &[])
}

pub fn foreground_window_rect() -> Option<(isize, i32, i32, i32, i32)> {
    let foreground = enumerate_visible_windows()
        .into_iter()
        .find(|window| window.is_foreground)?;
    let r = foreground.rect;
    Some((foreground.hwnd, r.left, r.top, r.right, r.bottom))
}

pub fn focus_window_by_hwnd(window: isize) -> Result<()> {
    manage_window_hwnd(window, WindowAction::Focus)
}

pub fn manage_window_hwnd(window: isize, action: WindowAction) -> Result<()> {
    let action = match action {
        WindowAction::Focus => 0,
        WindowAction::Minimize => 1,
        WindowAction::Maximize => 2,
        WindowAction::Restore => 3,
        WindowAction::Close => 4,
    };
    bridge::window_action(window, action)
}
