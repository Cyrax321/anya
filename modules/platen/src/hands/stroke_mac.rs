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
