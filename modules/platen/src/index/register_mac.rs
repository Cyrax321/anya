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
    ) -> Result<Option<BrowserTab>> {
        let snapshot = self.snapshot_window(window, 240).await?;
        let Some(tab) = snapshot
            .browser_tabs
            .into_iter()
            .filter(|tab| score_browser_tab_match(&tab.title, &queries) > 0)
            .max_by_key(|tab| score_browser_tab_match(&tab.title, &queries))
        else {
            return Ok(None);
        };
        let Some(node) = snapshot
            .nodes
            .iter()
            .find(|node| node.role == "tab" && node.name == tab.title)
        else {
            return Ok(None);
        };
        if !tab.is_selected && !self.invoke(&node.id).await?.used_pattern {
            return Ok(None);
        }
        Ok(Some(tab))
    }

    async fn act(
        &self,
        id: &str,
        operation: &'static str,
        payload: &str,
    ) -> Result<UiaActionResult> {
        let id = id.to_owned();
        let payload = payload.to_owned();
        let latest = self.latest.clone();
        tokio::task::spawn_blocking(move || {
            let _gate = AX_GATE.lock();
            let center = latest.lock().as_ref().and_then(|snap| {
                snap.nodes
                    .iter()
                    .find(|node| node.id == id)
                    .map(|node| node.center())
            });
            let used = center.is_some()
                && operation != "scroll"
                && bridge::action(&id, operation, &payload)?;
            Ok(UiaActionResult {
                used_pattern: used,
                center,
                message: if used {
                    "Accessibility action completed"
                } else {
                    "Accessibility action unavailable"
                }
                .into(),
            })
        })
        .await?
    }

    pub async fn invoke(&self, id: &str) -> Result<UiaActionResult> {
        self.act(id, "press", "").await
    }
    pub async fn set_value(&self, id: &str, value: &str) -> Result<UiaActionResult> {
        self.act(id, "set", value).await
    }
    pub async fn toggle(&self, id: &str) -> Result<UiaActionResult> {
        self.invoke(id).await
    }
    pub async fn select(&self, id: &str) -> Result<UiaActionResult> {
        self.invoke(id).await
    }
    pub async fn expand(&self, id: &str, expand: bool) -> Result<UiaActionResult> {
        self.act(id, if expand { "expand" } else { "collapse" }, "")
            .await
    }
    pub async fn focus(&self, id: &str) -> Result<UiaActionResult> {
        self.act(id, "focus", "").await
    }
    pub async fn scroll(&self, id: &str, _: &str) -> Result<UiaActionResult> {
        self.act(id, "scroll", "").await
    }
}

pub fn enumerate_visible_windows() -> Vec<WindowInfo> {
    bridge::windows().unwrap_or_default()
}

pub fn is_self_window(window: &WindowInfo) -> bool {
    matches!(
        window.process_name.to_ascii_lowercase().as_str(),
        "anya" | "anya.exe" | "desktop preview"
    )
}

pub fn is_zero_uia_gpu_process(process: &str) -> bool {
    let process = process.to_ascii_lowercase();
    ["blender", "minecraft", "krita"]
        .iter()
        .any(|name| process.contains(name))
}

pub fn is_browser_process(process: &str) -> bool {
    let process = process.to_ascii_lowercase();
    ["safari", "chrome", "edge", "firefox", "brave", "dia", "arc"]
        .iter()
        .any(|name| process == *name || process.ends_with(&format!(" {name}")))
}
