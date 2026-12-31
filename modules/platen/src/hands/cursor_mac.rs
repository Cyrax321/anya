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
