use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::Result;
use plate::{SteerEvent, SteeringHub};
use tokio::task::JoinHandle;

use crate::index::{UiSnapshot, UiaEngine};

pub struct UiaEventWatcher {
    active: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl UiaEventWatcher {
    pub fn start(
        engine: UiaEngine,
        hub: SteeringHub,
        debounce_ms: u64,
        runtime: tokio::runtime::Handle,
    ) -> Result<Self> {
        let active = Arc::new(AtomicBool::new(false));
        let state = active.clone();
        let task = runtime.spawn(async move {
            let mut previous: Option<UiSnapshot> = None;
            let mut interval =
                tokio::time::interval(Duration::from_millis(debounce_ms.max(240)));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
