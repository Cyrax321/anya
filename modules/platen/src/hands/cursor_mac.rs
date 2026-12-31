use std::sync::Arc;

use anyhow::Result;
use parking_lot::Mutex;
use plate::SteeringHub;

use crate::bridge;

#[derive(Debug, Clone)]
pub struct CursorState {
    pub x: i32,
    pub y: i32,
    pub label: String,
    pub visible: bool,
}

#[derive(Clone)]
pub struct CursorAnimator {
    hub: SteeringHub,
    last: Arc<Mutex<Option<CursorState>>>,
}

impl CursorAnimator {
    pub fn start(hub: SteeringHub, _: bool) -> Result<Self> {
        Ok(Self {
            hub,
            last: Arc::default(),
        })
    }

    pub fn glide_to(
        &self,
        x: i32,
        y: i32,
        duration: u64,
        label: impl Into<String>,
        ripple: bool,
    ) -> bool {
        if self.hub.is_cancelled() || self.hub.is_paused() {
            return false;
        }
        let label = label.into();
        bridge::cursor_motion(&label, x, y, duration, ripple);
        *self.last.lock() = Some(CursorState {
            x,
            y,
            label,
            visible: true,
        });
        true
    }

    pub fn follow(&self, x: i32, y: i32) {
        if let Some(last) = &mut *self.last.lock() {
            last.x = x;
            last.y = y;
            bridge::cursor(Some(&last.label), x, y);
        }
    }

    pub fn set_label(&self, label: impl Into<String>) {
        if let Some(last) = self.last.lock().as_mut() {
            last.label = label.into();
            bridge::cursor(Some(&last.label), last.x, last.y);
        }
    }

    pub fn hide(&self) {
        *self.last.lock() = None;
        bridge::cursor(None, 0, 0);
    }

    pub fn shutdown(&self) {
        self.hide();
    }
}
