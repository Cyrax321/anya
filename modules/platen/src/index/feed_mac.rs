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
                interval.tick().await;
                if !state.load(Ordering::Acquire) {
                    previous = None;
                    continue;
                }
                let Ok(current) = engine.capture_foreground(100, true).await else {
                    continue;
                };
                if let Some(old) = previous.replace(current.clone()) {
                    let a = old.to_compact_prompt(70);
                    let b = current.to_compact_prompt(70);
                    if a != b {
                        hub.send(SteerEvent::dom_change(b));
                    }
                }
            }
        });
        Ok(Self { active, task })
    }

    pub fn set_task_active(&self, active: bool) {
        self.active.store(active, Ordering::Release);
    }

    pub fn active_flag(&self) -> Arc<AtomicBool> {
        self.active.clone()
    }
}

impl Drop for UiaEventWatcher {
    fn drop(&mut self) {
        self.task.abort();
    }
}
