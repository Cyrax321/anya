use std::sync::Arc;

use anyhow::{Context, Result};
use parking_lot::Mutex;

use super::{UiaActionResult, score_browser_tab_match};
use crate::{
    bridge,
    index::{BrowserTab, UiSnapshot, WindowInfo},
};

#[derive(Clone, Default)]
pub struct UiaEngine {
    latest: Arc<Mutex<Option<UiSnapshot>>>,
}

static AX_GATE: Mutex<()> = Mutex::new(());

impl UiaEngine {
    pub fn start() -> Result<Self> {
        Ok(Self::default())
    }

    async fn capture(
        &self,
        window: isize,
        max_nodes: usize,
        keep: bool,
    ) -> Result<UiSnapshot> {
        let latest = self.latest.clone();
        tokio::task::spawn_blocking(move || {
            let _gate = AX_GATE.lock();
            let start = std::time::Instant::now();
            let mut snapshot: UiSnapshot =
                bridge::snapshot(window, max_nodes.clamp(1, 650), keep)?;
            snapshot.captured_ms =
                u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            if is_browser_process(&snapshot.window.process_name) {
                snapshot.browser_tabs = snapshot
                    .nodes
                    .iter()
                    .filter(|node| node.role == "tab")
                    .map(|node| BrowserTab {
                        title: node.name.clone(),
                        is_selected: node.has_focus,
                        hwnd: snapshot.window.hwnd,
                        process_name: snapshot.window.process_name.clone(),
                    })
                    .collect();
            }
            if keep {
                *latest.lock() = Some(snapshot.clone());
            }
            Ok(snapshot)
        })
        .await?
    }

    pub async fn read_text_rows(&self, element_id: String) -> Result<Vec<String>> {
        let guard = self.latest.lock();
        let node = guard
            .as_ref()
            .and_then(|snap| snap.nodes.iter().find(|node| node.id == element_id))
            .context("Element no longer available")?;
        Ok(node
            .value
            .as_deref()
            .unwrap_or(&node.name)
            .lines()
            .map(str::to_owned)
            .collect())
    }

    pub async fn snapshot_foreground(&self, max_nodes: usize) -> Result<UiSnapshot> {
        self.capture_foreground(max_nodes, false).await
    }

    pub(crate) async fn capture_foreground(
        &self,
        max_nodes: usize,
        observe_only: bool,
    ) -> Result<UiSnapshot> {
        self.capture(0, max_nodes, !observe_only).await
    }

    pub async fn snapshot_window(
        &self,
        window: isize,
        max_nodes: usize,
    ) -> Result<UiSnapshot> {
        self.capture(window, max_nodes, true).await
    }

    pub async fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        tokio::task::spawn_blocking(bridge::windows).await?
    }

    pub async fn list_browser_tabs(&self, window: isize) -> Result<Vec<BrowserTab>> {
        Ok(self.capture(window, 240, false).await?.browser_tabs)
    }

    pub async fn activate_browser_tab(
        &self,
        window: isize,
        queries: Vec<String>,
