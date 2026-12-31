use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use fountain::ChatImage;
use plate::{AppConfig, MemoryStore, SteeringHub};
use platen::{
    AnnotationItem, AppCatalog, BatchCursorScope, ClipboardContent, CursorAnimator,
    DragOptions, MouseButton, ScreenResolution, ScreenshotScope, WindowAction,
    capture_cv_region, capture_screenshot, capture_snippet, capture_snippet_sized,
    clear_screen_annotations, clipboard_read, clipboard_write_files,
    clipboard_write_image_file, clipboard_write_text, focus_window_by_hwnd,
    foreground_window_rect, generate_arc_points, generate_ellipse_points,
    generate_star_points, hover_point,
    index::{BrowserTab, UiNode, UiSnapshot, UiaEngine, WindowInfo},
    input::{draw_paced, mouse_drag_drop_tracked, mouse_drag_ext_tracked},
    manage_window_hwnd, mouse_click, mouse_scroll, send_hotkey,
    show_screen_annotations, type_unicode_text, wait_for_visual_transition,
    wait_for_visual_transition_cancellable,
};
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct ExecutedAction {
    pub tool: String,
    pub summary: String,
    pub output: String,
    pub duration_ms: u64,
    pub new_snapshot: Option<UiSnapshot>,
    pub attached_image: Option<ChatImage>,
    pub aborted_by_user: bool,
}

#[derive(Clone)]
pub struct ToolExecutor {
    pub uia: UiaEngine,
    pub cursor: Option<CursorAnimator>,
    pub apps: AppCatalog,
    pub memory: MemoryStore,
}

/// Short verbs for the notch and overlay. Never expose clipboard or typed content here.
pub(crate) fn action_label(tool: &str) -> &'static str {
    match tool {
        "open_app" => "Opening app",
        "open_url" => "Opening link",
        "switch_tab" => "Switching tab",
        "open_path" => "Opening file or folder",
        "list_apps" => "Finding apps",
        "list_files" => "Listing files",
        "read_file" => "Reading file",
        "list_windows" => "Finding windows",
        "window_control" => "Managing window",
        "focus_window" => "Switching windows",
        "click" => "Clicking",
        "type_text" => "Typing",
        "toggle" => "Toggling",
        "select" => "Selecting",
        "expand" => "Updating menu",
        "hotkey" => "Sending shortcut",
        "scroll" => "Scrolling",
        "drag" => "Dragging",
        "drag_drop" => "Dragging and dropping",
        "clipboard_copy_files" => "Copying files",
        "clipboard_read" => "Reading clipboard",
        "clipboard_write" => "Copying to clipboard",
        "draw_strokes" => "Drawing",
        "snippet" => "Capturing region",
        "screenshot" => "Capturing screen",
        "annotate_screen" | "highlight" => "Highlighting",
        "clear_annotations" => "Clearing highlights",
        "inspect" => "Reading controls",
        "wait" | "watch_dom" => "Watching for changes",
        "memory_save" => "Saving memory",
        "memory_search" => "Searching memory",
        "memory_read" => "Reading memory",
        _ => "Working",
    }
}

pub(crate) fn action_caption(tool: &str, args: &Value) -> String {
    let arg = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").trim();
    let (verb, target) = match tool {
        "open_url" => (
            "Opening",
            arg("url")
                .split_once("://")
                .map_or(arg("url"), |(_, s)| s)
                .split(['/', '?', '#'])
                .next()
                .unwrap_or("")
                .rsplit('@')
                .next()
                .unwrap_or("")
                .trim_start_matches("www."),
        ),
        "open_app" => ("Opening", arg("app")),
        "switch_tab" => (
            "Switching to",
            args.get("target")
                .or_else(|| args.get("query"))
                .or_else(|| args.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim(),
        ),
        "scroll" => ("Scrolling", arg("direction")),
        "hotkey" => ("Pressing", arg("keys")),
        "click" | "select" | "toggle" => (action_label(tool), arg("name")),
        "clipboard_write" | "clipboard_copy_files" if args["paste"] == true => {
            return "Pasting".into();
        }
        _ => return action_label(tool).into(),
    };
    if target.is_empty() {
        action_label(tool).into()
    } else {
        format!("{verb} {}", short_label(target, 30))
    }
}

impl ToolExecutor {
    pub fn new(
        uia: UiaEngine,
        cursor: Option<CursorAnimator>,
        apps: AppCatalog,
    ) -> Self {
        Self {
            uia,
            cursor,
            apps,
            memory: MemoryStore::new_default(),
        }
    }

    pub async fn execute(
        &self,
        tool: &str,
        args: &Value,
        last_snap: Option<&UiSnapshot>,
        cfg: &AppConfig,
    ) -> Result<ExecutedAction> {
        self.execute_observed(tool, args, last_snap, cfg, true, None)
            .await
    }

    pub(crate) async fn execute_observed(
        &self,
        tool: &str,
        args: &Value,
        last_snap: Option<&UiSnapshot>,
        cfg: &AppConfig,
        observe_after: bool,
        cancel_hub: Option<SteeringHub>,
    ) -> Result<ExecutedAction> {
        if let Some(hub) = &cancel_hub {
            if requires_review(tool, args, last_snap) {
                hub.await_review().await?;
            }
            while hub.is_paused() && !hub.is_cancelled() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            anyhow::ensure!(!hub.is_cancelled(), "Action cancelled");
        }
        let started = Instant::now();
        let mut attached_image: Option<ChatImage> = None;
        let mut need_dom_refresh = false;
        let mut settle_ms: u64 = 24;
        let mut refresh_budget = 0;
        let mut wait_until_change = false;
        let mut dom_watch_spec: Option<DomWatchSpec> = None;
        let mut aborted_by_user = false;
        let summary: String;
        let mut output: String;

        let window = last_snap.map_or(0, |s| s.window.hwnd);
        let has_dom_watch_args = matches!(tool, "wait" | "watch_dom")
            && parse_dom_watch_spec(args, last_snap).is_some();
        let wait_until_change_arg = matches!(tool, "wait" | "watch_dom")
            && args
                .get("until_change")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        // Optional pre-watch delay on `wait(until_change:true, delay_ms:450)` so an immediately
        // preceding click/move animation (e.g. our own chess piece sliding) finishes settling
        // BEFORE capturing `cv_baseline` — preventing false wakeups before the opponent replies!
        if observe_after && matches!(tool, "wait" | "watch_dom") && !has_dom_watch_args
        {
            if let Some(delay) = args.get("delay_ms").and_then(|v| v.as_u64()) {
                let clamped = delay.min(1500);
                if clamped > 0 {
                    tokio::time::sleep(Duration::from_millis(clamped)).await;
                }
            }
        }
        // Optional screen-space CV watch crop: explicit `region:[x,y,w,h]` on `wait`, or automatic
        // 8x8 board crop on Chess.com/Lichess so background YouTube PiP videos or ads in the same
        // browser window NEVER trigger false CV wakeups!
        let cv_region = if matches!(tool, "wait" | "watch_dom") && wait_until_change_arg
        {
            parse_explicit_cv_region(args)
                .or_else(|| last_snap.and_then(chess_board_cv_region))
        } else {
            None
        };
        // Capture a 96x54 luma+edge baseline (~3-5ms) before visual UI actions so the pure-Rust
        // temporal CV watcher can detect exact transition onset & settle immediately after.
        // Skip CV baseline when watching a semantic parsed-DOM predicate (zero false pixel wakeups!)
        // or if GPU readback is slow (>85ms, e.g. 4K OpenGL Blender).
        let cv_baseline = if observe_after
            && !has_dom_watch_args
            && matches!(
                tool,
                "click"
                    | "select"
                    | "toggle"
                    | "expand"
                    | "hotkey"
                    | "scroll"
                    | "open_url"
                    | "switch_tab"
                    | "open_app"
                    | "open_path"
                    | "window_control"
                    | "focus_window"
                    | "wait"
            ) {
            let t0 = Instant::now();
            let frame =
                capture_cv_region((window != 0).then_some(window), cv_region).ok();
            if t0.elapsed() > Duration::from_millis(85) && tool != "wait" {
                None
            } else {
                frame
            }
        } else {
            None
        };
        let cursor = self.cursor.as_ref().filter(|_| cfg.animate_cursor);
        let cue =
            |target: Option<(i32, i32)>, label: &str, ripple: bool| -> Result<()> {
                if let Some(c) = cursor {
                    let (x, y) = target.unwrap_or_else(|| action_anchor(last_snap));
                    anyhow::ensure!(
                        c.glide_to(x, y, cfg.cursor_glide_ms, label, ripple),
                        "Cancelled by user"
                    );
                }
                Ok(())
            };
        let focus = || {
            last_snap.and_then(|s| {
                s.nodes
                    .iter()
                    .find(|n| n.has_focus && !n.rect.is_empty())
                    .map(UiNode::center)
            })
        };
        // Cues for non-spatial tools also run on the zero-model-turn path.
        // Skip cursor glide on `wait` / `watch_dom` so passive waits add 0ms latency and never
        // stall between `cv_baseline` capture and visual-change polling!
        if cursor.is_some() {
            match tool {
                "open_app" | "open_url" | "switch_tab" | "open_path"
                | "list_windows" | "list_apps" | "list_files" | "read_file"
                | "memory_search" | "memory_read" | "memory_save" | "inspect"
                | "clear_annotations" => {
                    cue(None, &action_caption(tool, args), false)?;
                }
                "clipboard_read" | "clipboard_write" | "clipboard_copy_files" => {
                    cue(focus(), &action_caption(tool, args), false)?;
                }
                // Capture before showing a new cue, including full-screen and region snippets.
                "screenshot" | "snippet" => {
                    if let Some(c) = cursor {
                        c.hide();
                    }
                }
                _ => {}
            }
        }
        match tool {
            "open_url" => {
                let url = args
                    .get("url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if url.is_empty() {
                    return Err(anyhow!("open_url requires non-empty 'url'"));
                }
                let incognito = args
                    .get("incognito")
                    .or_else(|| args.get("private"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let prev_title = last_snap
                    .map(|s| s.window.title.clone())
                    .unwrap_or_default();
                let reused_tab = if !incognito {
                    if let Some(site_key) = reusable_tab_query_for_url(url, args) {
                        self.try_activate_existing_tab(&site_key, Some(url)).await
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some((win, tab)) = reused_tab {
                    summary = format!("Switched to {}", short_label(&tab.title, 22));
                    output = format!(
                        "Switched to already-open tab \"{}\" in {} (avoided duplicate tab for {})",
                        tab.title, win.process_name, url
                    );
                    need_dom_refresh = true;
                    settle_ms = 65;
                } else {
                    summary = if incognito {
                        format!("Opening {} (incognito)", short_label(url, 20))
                    } else {
                        format!("Opening {}", short_label(url, 26))
                    };
                    output = if incognito {
                        AppCatalog::open_url_incognito(url)?
                    } else {
                        AppCatalog::open_url(url)?
                    };
                    if observe_after {
                        // Wait briefly until the browser opens/switches to the new window or tab
                        let wait_ms = if incognito { 2200 } else { 1200 };
                        let deadline = Instant::now() + Duration::from_millis(wait_ms);
                        while Instant::now() < deadline {
                            if cancel_hub.as_ref().is_some_and(|h| h.is_cancelled()) {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(160)).await;
                            if let Ok(wins) = self.uia.list_windows().await {
                                if let Some(fg) = wins.iter().find(|w| w.is_foreground)
                                {
                                    if !prev_title.is_empty() && fg.title != prev_title
                                    {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    need_dom_refresh = true;
                    settle_ms = 85;
                }
            }

            "switch_tab" => {
                let raw_target = args
                    .get("target")
                    .or_else(|| args.get("query"))
                    .or_else(|| args.get("title"))
                    .or_else(|| args.get("tab"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if raw_target.is_empty() {
                    return Err(anyhow!("switch_tab requires 'target' (or 'query')"));
                }
                let target_low = raw_target.to_ascii_lowercase();
                if is_self_target_query(&target_low) {
                    return Err(anyhow!(
                        "Never switch to Anya's own window; target the user's browser tab or app instead"
                    ));
                }
                let fallback_url = args
                    .get("fallback_url")
                    .or_else(|| args.get("url"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let fallback_app = args
                    .get("fallback_app")
                    .or_else(|| args.get("app"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());

                // 1. First check ALL open browser windows for an already-open matching tab!
                if let Some((win, tab)) = self
                    .try_activate_existing_tab(raw_target, fallback_url)
                    .await
                {
                    summary = format!("Switched to {}", short_label(&tab.title, 22));
                    output = format!(
                        "Switched to existing browser tab \"{}\" in {}",
                        tab.title, win.process_name
                    );
                    need_dom_refresh = true;
                    settle_ms = 65;
                } else {
                    // 2. Check open non-self desktop windows (e.g. Paint, Blender, File Explorer, T3 Code)
                    let wins = self.uia.list_windows().await.unwrap_or_default();
                    let matched_win = wins.iter().find(|w| {
                        !platen::index::is_self_window(w)
                            && (w.title.to_ascii_lowercase().contains(&target_low)
                                || w.process_name
                                    .to_ascii_lowercase()
                                    .contains(&target_low))
                    });
                    if let Some(win) = matched_win {
                        manage_window_hwnd(win.hwnd, WindowAction::Focus)?;
                        self.memory.record_visit(
                            None,
                            &win.title,
                            &win.title,
                            &win.process_name,
                        );
                        summary = format!("Focused {}", short_label(&win.title, 22));
                        output =
                            format!("Focused already-open window \"{}\"", win.title);
                        need_dom_refresh = true;
                        settle_ms = 45;
                    } else if let Some(url) = fallback_url {
                        // 3. No open tab/window found -> open fallback URL cleanly and wait for
                        // the browser to take foreground so subsequent Ctrl+V/hotkeys never hit the old app!
                        let prev_title = last_snap
                            .map(|s| s.window.title.clone())
                            .unwrap_or_default();
                        summary = format!("Opening {}", short_label(raw_target, 22));
                        output = format!(
                            "No open '{}' tab found; {}",
                            raw_target,
                            AppCatalog::open_url(url)?
                        );
                        if observe_after {
                            let deadline = Instant::now() + Duration::from_millis(1600);
                            while Instant::now() < deadline {
                                if cancel_hub.as_ref().is_some_and(|h| h.is_cancelled())
                                {
                                    break;
                                }
                                tokio::time::sleep(Duration::from_millis(140)).await;
                                if let Ok(wins) = self.uia.list_windows().await {
                                    if let Some(fg) =
                                        wins.iter().find(|w| w.is_foreground)
                                    {
                                        if platen::index::is_browser_process(
                                            &fg.process_name,
                                        ) && (prev_title.is_empty()
                                            || fg.title != prev_title)
                                        {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        need_dom_refresh = true;
                        settle_ms = 100;
                    } else if let Some(app) = fallback_app {
                        // 4. Launch desktop app fallback
                        summary = format!("Opening {}", short_label(app, 22));
                        output = format!(
                            "No open '{}' window found; {}",
                            raw_target,
                            self.apps.launch_app(app, None)?
                        );
                        need_dom_refresh = true;
                        settle_ms = 85;
                    } else {
                        // Return all currently open browser tabs & windows so the LLM can pick immediately!
                        let mut open_tabs = Vec::new();
                        for w in wins.iter().filter(|w| {
                            platen::index::is_browser_process(&w.process_name)
                        }) {
                            if let Ok(tabs) = self.uia.list_browser_tabs(w.hwnd).await {
                                for t in tabs.into_iter().take(12) {
                                    open_tabs.push(format!(
                                        "\"{}\"",
                                        short_label(&t.title, 32)
                                    ));
                                }
                            }
                        }
                        let open_wins: Vec<String> = wins
                            .iter()
                            .take(8)
                            .map(|w| format!("\"{}\"", short_label(&w.title, 32)))
                            .collect();
                        return Err(anyhow!(
                            "No open tab or window matching '{}'. Open browser tabs: [{}]. Open windows: [{}].",
                            raw_target,
                            open_tabs.join(", "),
                            open_wins.join(", ")
                        ));
                    }
                }
            }

            "open_app" => {
                let app = args
                    .get("app")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let extra_args = args.get("args").and_then(|v| v.as_str());
                if app.is_empty() {
                    return Err(anyhow!("open_app requires 'app'"));
                }
                let app_low = app.to_ascii_lowercase();
                if is_self_target_query(&app_low) {
                    return Err(anyhow!(
                        "Anya is already running as the overlay agent — never launch or focus Anya's own window; target the user's app or browser instead"
                    ));
                }
                let reuse_existing =
                    extra_args.is_none() && is_reuse_window_app(&app_low);
                let existing_win = if reuse_existing {
                    self.uia.list_windows().await.ok().and_then(|wins| {
                        wins.into_iter().find(|w| {
                            !w.title.is_empty()
                                && (w.title.to_ascii_lowercase().contains(&app_low)
                                    || w.process_name
                                        .to_ascii_lowercase()
                                        .contains(&app_low))
                        })
                    })
                } else {
                    None
                };
                if let Some(existing) = existing_win {
                    let _ = manage_window_hwnd(existing.hwnd, WindowAction::Focus);
                    summary = format!("Focused {}", short_label(&existing.title, 22));
                    output = format!(
                        "Focused already-open '{}' ({})",
                        existing.title, existing.process_name
                    );
                } else {
                    summary = format!("Opening {}", short_label(app, 22));
                    output = self.apps.launch_app(app, extra_args)?;
                    if observe_after {
                        let wait_budget_ms = if is_slow_launch_app(&app_low) {
                            4500
                        } else {
                            1500
                        };
                        let settle_after_ms = if is_slow_launch_app(&app_low) {
                            500
                        } else {
                            260
                        };
                        let deadline =
                            Instant::now() + Duration::from_millis(wait_budget_ms);
                        while Instant::now() < deadline {
                            if cancel_hub.as_ref().is_some_and(|h| h.is_cancelled()) {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(180)).await;
                            if let Ok(wins) = self.uia.list_windows().await {
                                if let Some(launched) = wins.into_iter().find(|w| {
                                    !w.title.is_empty()
                                        && (w
                                            .title
                                            .to_ascii_lowercase()
                                            .contains(&app_low)
                                            || w.process_name
                                                .to_ascii_lowercase()
                                                .contains(&app_low))
                                }) {
                                    let _ = manage_window_hwnd(
                                        launched.hwnd,
                                        WindowAction::Focus,
                                    );
                                    tokio::time::sleep(Duration::from_millis(
                                        settle_after_ms,
                                    ))
                                    .await;
                                    break;
                                }
                            }
                        }
                    }
                }
                need_dom_refresh = true;
                settle_ms = 85;
            }

            "list_apps" => {
                let query = args.get("query").and_then(|v| v.as_str());
                let list = self.apps.search(query, 24);
                summary = format!("Listed {} installed apps", list.len());
                if list.is_empty() {
                    output = "No matching installed apps found.".into();
                } else {
                    output = list
                        .into_iter()
                        .map(|a| format!("- {} ({})", a.name, a.source))
                        .collect::<Vec<_>>()
                        .join("\n");
                }
            }

            "open_path" => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                summary = format!("Opening {}", short_label(path, 22));
                output = AppCatalog::open_path(path)?;
                need_dom_refresh = true;
                settle_ms = 85;
            }

            "list_files" => {
                let path = args.get("path").and_then(|v| v.as_str());
                let query = args.get("query").and_then(|v| v.as_str());
                let sort_newest = args
                    .get("sort")
                    .and_then(|v| v.as_str())
                    .map(|s| {
                        let l = s.to_ascii_lowercase();
                        l == "newest" || l == "recent" || l == "modified"
                    })
                    .unwrap_or_else(|| {
                        path.is_some_and(|p| p.trim().eq_ignore_ascii_case("downloads"))
                    });
                let (root, entries) =
                    AppCatalog::list_files_sorted(path, query, 30, sort_newest)?;
                summary =
                    format!("Listed {} items in {}", entries.len(), root.display());
                if entries.is_empty() {
                    output = format!("No matching files in {}", root.display());
                } else {
                    let lines: Vec<String> = entries
                        .into_iter()
                        .map(|e| {
                            if e.is_dir {
                                format!("[DIR] {} ({})", e.name, e.path)
                            } else {
                                format!(
                                    "[FILE {}B] {} ({})",
                                    e.size_bytes, e.name, e.path
                                )
                            }
                        })
                        .collect();
                    output = format!(
                        "Dir: {}{}\n{}",
                        root.display(),
                        if sort_newest { " (newest first)" } else { "" },
                        lines.join("\n")
                    );
                }
            }

            "read_file" => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let max_chars = args
                    .get("max_chars")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1500) as usize;
                summary = format!("Reading {}", short_label(path, 22));
                output = AppCatalog::read_file_preview(path, max_chars)?;
            }

            "list_windows" => {
                let wins = self.uia.list_windows().await?;
                summary = format!("Listed {} windows", wins.len());
                output = wins
                    .into_iter()
                    .take(20)
                    .map(|w| {
                        let flag = if w.is_foreground {
                            "*FG* "
                        } else if w.is_minimized {
                            "[min] "
                        } else {
                            ""
                        };
                        format!("{}\"{}\" ({})", flag, w.title, w.process_name)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
            }

            "window_control" | "focus_window" => {
                let action_str = args
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("focus");
                let title_q = args
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let is_minimize_or_close = matches!(
                    action_str.to_ascii_lowercase().as_str(),
                    "minimize" | "close"
                );
                if is_self_target_query(&title_q) && !is_minimize_or_close {
                    return Err(anyhow!(
                        "Cannot focus/open Anya's own window — focus the user's browser or target app instead"
                    ));
                }
                let is_generic_browser = matches!(
                    title_q.as_str(),
                    "browser" | "my browser" | "the browser" | "web browser"
                );
                let wins = self.uia.list_windows().await?;
                let target_opt = if title_q.is_empty() {
                    wins.into_iter().find(|w| w.is_foreground).or_else(|| {
                        // Allow minimizing/closing if Anya's companion window happens to be foreground
                        // and the user explicitly said "minimize this app" with empty title.
                        is_minimize_or_close
                            .then(|| last_snap.map(|s| s.window.clone()))
                            .flatten()
                            .filter(|w| w.hwnd != 0)
                    })
                } else if is_generic_browser {
                    wins.into_iter()
                        .find(|w| is_web_browser_process(&w.process_name))
                } else {
                    wins.into_iter().find(|w| {
                        !platen::index::is_self_window(w)
                            && (w.title.to_ascii_lowercase().contains(&title_q)
                                || w.process_name
                                    .to_ascii_lowercase()
                                    .contains(&title_q))
                    })
                };

                if target_opt.is_none()
                    && is_generic_browser
                    && action_str.eq_ignore_ascii_case("focus")
                {
                    summary = "Opening default browser".into();
                    output = AppCatalog::open_url("https://www.google.com/")?;
                    need_dom_refresh = true;
                    settle_ms = 120;
                } else {
                    let target = target_opt.ok_or_else(|| {
                        anyhow!("no open window matching '{}'", title_q)
                    })?;
                    let action = match action_str.to_ascii_lowercase().as_str() {
                        "minimize" => WindowAction::Minimize,
                        "maximize" => WindowAction::Maximize,
                        "restore" => WindowAction::Restore,
                        "close" => WindowAction::Close,
                        _ => WindowAction::Focus,
                    };
                    cue(
                        (!target.is_minimized && !target.rect.is_empty())
                            .then(|| target.rect.center()),
                        action_label(tool),
                        false,
                    )?;
                    manage_window_hwnd(target.hwnd, action)?;
                    summary = format!(
                        "{} \"{}\"",
                        action_str,
                        short_label(&target.title, 20)
                    );
                    output = format!(
                        "Window action '{}' applied to \"{}\"",
                        action_str, target.title
                    );
                    need_dom_refresh = true;
                    settle_ms = 24;
                }
            }

            "click" => {
                let id = args.get("id").and_then(|v| v.as_str());
                let name = args.get("name").and_then(|v| v.as_str());
                let double = args
                    .get("double")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let right =
                    args.get("right").and_then(|v| v.as_bool()).unwrap_or(false);
                let explicit_xy = match (
                    args.get("x").and_then(|v| v.as_i64()),
                    args.get("y").and_then(|v| v.as_i64()),
                ) {
                    (Some(x), Some(y)) => Some((x.try_into()?, y.try_into()?)),
                    _ => None,
                };

                let matched_node: Option<&UiNode> =
                    last_snap.and_then(|s| s.find_node(id, name));
                let target_label = matched_node
                    .map(|n| {
                        if !n.name.is_empty() {
                            n.name.clone()
                        } else {
                            n.id.clone()
                        }
                    })
                    .or_else(|| name.map(|s| s.to_string()))
                    .or_else(|| id.map(|s| s.to_string()))
                    .unwrap_or_else(|| {
                        explicit_xy
                            .map(|(x, y)| format!("({},{})", x, y))
                            .unwrap_or_else(|| "target".into())
                    });
                summary = format!("Clicking \"{}\"", short_label(&target_label, 20));

                let coords = matched_node.map(|n| n.center()).or(explicit_xy);
                if let Some((cx, cy)) = coords {
                    if cfg.animate_cursor {
                        if let Some(ref animator) = self.cursor {
                            let ok = animator.glide_to(
                                cx,
                                cy,
                                cfg.cursor_glide_ms,
                                &summary,
                                true,
                            );
                            if !ok {
                                aborted_by_user = true;
                            }
                        }
                    }
                }

                if aborted_by_user {
                    output = "Aborted by user override.".into();
                } else if let Some(node) = matched_node {
                    // Chromium/Dia web apps (WhatsApp Web, Slack, Discord, Gmail) expose stub
                    // LegacyIAccessible.DoDefaultAction on `item`/`group`/`text`/`custom` rows
                    // that report S_OK without firing React onClick — use hardware mouse_click!
                    let prefer_hw_click = double
                        || right
                        || last_snap.is_some_and(|s| {
                            is_chromium_or_browser(&s.window.process_name)
                                && !matches!(
                                    node.role.as_str(),
                                    "btn" | "link" | "tab" | "menu" | "chk" | "rad"
                                )
                        });
                    if !prefer_hw_click {
                        // Prefer instant UIA pattern first, fall back cleanly to a targeted window message
                        match self.uia.invoke(&node.id).await {
                            Ok(res) if res.used_pattern => {
                                output = format!("{} (\"{}\")", res.message, node.name);
                            }
                            _ => {
                                let (cx, cy) = node.center();
                                mouse_click(window, cx, cy, false, false)?;
                                output = format!(
                                    "Sent click to \"{}\" at ({},{})",
                                    node.name, cx, cy
                                );
                            }
                        }
                    } else {
                        let (cx, cy) = node.center();
                        mouse_click(window, cx, cy, right, double)?;
                        output = format!(
                            "Sent click to \"{}\" at ({},{})",
                            node.name, cx, cy
                        );
                    }
                } else if let Some((cx, cy)) = explicit_xy {
                    mouse_click(window, cx, cy, right, double)?;
                    output = format!("Sent click to ({},{})", cx, cy);
                } else {
                    return Err(anyhow!(
                        "click target not found (id={:?}, name={:?}); check latest UIA IDs or pass (x,y)",
                        id,
                        name
                    ));
                }
                need_dom_refresh = !aborted_by_user;
                settle_ms = 24;
            }

            "type_text" => {
                let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let id = args.get("id").and_then(|v| v.as_str());
                let name = args.get("name").and_then(|v| v.as_str());
                let clear =
                    args.get("clear").and_then(|v| v.as_bool()).unwrap_or(false);
                let press_enter = args
                    .get("press_enter")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                summary = format!("Typing \"{}\"", short_label(text, 18));
                let matched_node = last_snap.and_then(|s| s.find_node(id, name));

                let mut value_set = false;
                if let Some(node) = matched_node {
                    let (cx, cy) = node.center();
                    if cfg.animate_cursor {
                        if let Some(ref animator) = self.cursor {
                            let ok = animator.glide_to(
                                cx,
                                cy,
                                cfg.cursor_glide_ms,
                                "Typing",
                                false,
                            );
                            if !ok {
                                aborted_by_user = true;
                            }
                        }
                    }
                    if !aborted_by_user {
                        if clear && node.role == "edit" && !press_enter {
                            value_set =
                                self.uia.set_value(&node.id, text).await?.used_pattern;
                        }
                        if !value_set {
                            if window != 0 {
                                let _ = focus_window_by_hwnd(window);
                            }
                            let _ = self.uia.focus(&node.id).await;
                            // Also dispatch an independent (zero-physical-mouse) click so Chromium/WhatsApp
                            // Lexical contenteditable boxes activate their caret cleanly!
                            let _ = mouse_click(window, cx, cy, false, false);
                            tokio::time::sleep(Duration::from_millis(25)).await;
                        }
                    }
                } else if id.is_some() || name.is_some() {
                    return Err(anyhow!(
                        "Typing target missing from the observed window"
                    ));
                } else {
                    if window != 0 {
                        let _ = focus_window_by_hwnd(window);
                    }
                    cue(focus(), "Typing", false)?;
                }

                if aborted_by_user {
                    output = "Aborted by user override.".into();
                } else {
                    if clear && !value_set {
                        send_hotkey("ctrl+a")?;
                        if text.is_empty() {
                            send_hotkey("backspace")?;
                        }
                    }
                    if !value_set && !text.is_empty() {
                        type_unicode_text(text)?;
                    }
                    if press_enter {
                        send_hotkey("enter")?;
                    }
                    output = format!(
                        "Typed {} chars{}",
                        text.chars().count(),
                        if press_enter { " + Enter" } else { "" }
                    );
                }
                need_dom_refresh = !aborted_by_user;
                settle_ms = if press_enter { 50 } else { 16 };
            }

            "toggle" => {
                let id = args.get("id").and_then(|v| v.as_str());
                let name = args.get("name").and_then(|v| v.as_str());
                let node = last_snap
                    .and_then(|s| s.find_node(id, name))
                    .ok_or_else(|| anyhow!("toggle target not found"))?;
                summary = format!("Toggling \"{}\"", short_label(&node.name, 20));
                if cfg.animate_cursor {
                    if let Some(ref animator) = self.cursor {
                        let (cx, cy) = node.center();
                        if !animator.glide_to(
                            cx,
                            cy,
                            cfg.cursor_glide_ms,
                            &summary,
                            true,
                        ) {
                            aborted_by_user = true;
                        }
                    }
                }
                if aborted_by_user {
                    output = "Aborted by user override.".into();
                } else {
                    match self.uia.toggle(&node.id).await {
                        Ok(res) if res.used_pattern => output = res.message,
                        _ => {
                            let (cx, cy) = node.center();
                            mouse_click(window, cx, cy, false, false)?;
                            output = format!("Clicked to toggle \"{}\"", node.name);
                        }
                    }
                }
                need_dom_refresh = !aborted_by_user;
                settle_ms = 24;
            }

            "select" => {
                let id = args.get("id").and_then(|v| v.as_str());
                let name = args.get("name").and_then(|v| v.as_str());
                let node = last_snap
                    .and_then(|s| s.find_node(id, name))
                    .ok_or_else(|| anyhow!("select target not found"))?;
                summary = format!("Selecting \"{}\"", short_label(&node.name, 20));
                cue(Some(node.center()), &summary, true)?;
                match self.uia.select(&node.id).await {
                    Ok(res) if res.used_pattern => output = res.message,
                    _ => {
                        let (cx, cy) = node.center();
                        mouse_click(window, cx, cy, false, false)?;
                        output = format!("Clicked to select \"{}\"", node.name);
                    }
                }
                need_dom_refresh = true;
                settle_ms = 24;
            }

            "expand" => {
                let id = args.get("id").and_then(|v| v.as_str());
                let name = args.get("name").and_then(|v| v.as_str());
                let expand =
                    args.get("expand").and_then(|v| v.as_bool()).unwrap_or(true);
                let node = last_snap
                    .and_then(|s| s.find_node(id, name))
                    .ok_or_else(|| anyhow!("expand target not found"))?;
                summary = format!(
                    "{} \"{}\"",
                    if expand { "Expanding" } else { "Collapsing" },
                    short_label(&node.name, 18)
                );
                cue(Some(node.center()), &summary, true)?;
                match self.uia.expand(&node.id, expand).await {
                    Ok(res) if res.used_pattern => output = res.message,
                    _ => {
                        let (cx, cy) = node.center();
                        mouse_click(window, cx, cy, false, false)?;
                        output = format!("Clicked to toggle expand \"{}\"", node.name);
                    }
                }
                need_dom_refresh = true;
                settle_ms = 24;
            }

            "hotkey" | "escape" => {
                let keys = if tool == "escape" {
                    "escape"
                } else {
                    args.get("keys")
                        .or_else(|| args.get("combo"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                };
                let explicit_hover = match (
                    args.get("x").and_then(|v| v.as_i64()),
                    args.get("y").and_then(|v| v.as_i64()),
                ) {
                    (Some(x), Some(y)) => Some((x.try_into()?, y.try_into()?)),
                    _ => None,
                };
                // Hover-routed apps (Blender GHOST 3D viewport, Krita, Excalidraw, Figma, etc.)
                // route shortcuts to whichever panel the pointer is hovering over — automatically
                // hover the active viewport center inside BatchCursorScope if no explicit (x,y) was given.
                let hover_xy = explicit_hover
                    .or_else(|| last_snap.and_then(|snap| viewport_hover_point(snap)));
                summary = format!("Pressing {}", keys);
                cue(hover_xy.or_else(focus), &summary, false)?;
                if window != 0 {
                    let _ = focus_window_by_hwnd(window);
                }
                if let Some((hx, hy)) = hover_xy {
                    let _scope = BatchCursorScope::enter();
                    let _ = hover_point(window, hx, hy);
                    send_hotkey(keys)?;
                } else {
                    send_hotkey(keys)?;
                }
                if last_snap.is_some_and(is_3d_viewport_app) {
                    let kl = keys.trim().to_ascii_lowercase();
                    let extra_ms = match kl.as_str() {
                        "ctrl+pageup" | "ctrl+pagedown" | "alt+p" => 240,
                        "alt+n" | "z" | "escape" | "esc" => 120,
                        _ => 0,
                    };
                    if extra_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(extra_ms)).await;
                    }
                }
                output = format!("Sent hotkey '{}'", keys);
                need_dom_refresh = true;
                settle_ms = 24;
            }

            "scroll" => {
                let dir = args
                    .get("direction")
                    .and_then(|v| v.as_str())
                    .unwrap_or("down");
                let amount =
                    args.get("amount").and_then(|v| v.as_i64()).unwrap_or(6) as i32;
                let id = args.get("id").and_then(|v| v.as_str());
                summary = format!("Scrolling {}", dir);
                if let Some(snap) = last_snap {
                    let point = if id.is_some() {
                        snap.find_node(id, None)
                            .ok_or_else(|| anyhow!("Scroll target missing"))?
                            .center()
                    } else {
                        snap.window.rect.center()
                    };
                    cue(Some(point), &summary, false)?;
                    // Chromium/Electron UIA ScrollPattern frequently reports success without moving
                    // web scrollers (e.g. LinkedIn/YouTube/Dia). Use hardware SendInput wheel at target
                    // directly for browser/Electron hosts, and UIA ScrollPattern for native Win32 lists.
                    let use_hw_wheel = id.is_none()
                        || is_chromium_or_browser(&snap.window.process_name);
                    if !use_hw_wheel {
                        if let Some(elem_id) = id {
                            match self.uia.scroll(elem_id, dir).await {
                                Ok(res) if res.used_pattern => output = res.message,
                                _ => {
                                    mouse_scroll(window, point, dir, amount)?;
                                    output = format!("Sent scroll {} x{}", dir, amount);
                                }
                            }
                        } else {
                            mouse_scroll(window, point, dir, amount)?;
                            output = format!("Sent scroll {} x{}", dir, amount);
                        }
                    } else {
                        mouse_scroll(window, point, dir, amount)?;
                        output = format!("Sent scroll {} x{}", dir, amount);
                    }
                } else if id.is_none() {
                    let (fg_hwnd, l, t, r, b) =
                        foreground_window_rect().ok_or_else(|| {
                            anyhow!("Scroll requires an active foreground window")
                        })?;
                    let center = ((l + r) / 2, (t + b) / 2);
                    cue(Some(center), &summary, false)?;
                    mouse_scroll(fg_hwnd, center, dir, amount)?;
                    output = format!("Sent scroll {} x{}", dir, amount);
                } else {
                    return Err(anyhow!(
                        "Scroll by element id requires an observed window"
                    ));
                }
                need_dom_refresh = true;
                settle_ms = 24;
            }

            "drag" => {
                let req = parse_drag_request(args, last_snap)?;
                let mod_prefix = req
                    .modifiers
                    .as_deref()
                    .filter(|m| !m.is_empty())
                    .map(|m| format!("{m}+"))
                    .unwrap_or_default();
                summary = if req.button != MouseButton::Left || !mod_prefix.is_empty() {
                    format!(
                        "{}{} drag ({},{})->({},{})",
                        mod_prefix,
                        req.button.label(),
                        req.fx,
                        req.fy,
                        req.tx,
                        req.ty
                    )
                } else {
                    format!("Dragging ({},{})->({},{})", req.fx, req.fy, req.tx, req.ty)
                };
                let opts = DragOptions {
                    button: Some(req.button),
                    modifiers: req.modifiers.as_deref(),
                    hold_ms: req.hold_ms,
                    step_ms: req.step_ms,
                    steps: req.steps,
                    relative: req.relative,
                };
                cue(
                    Some((req.fx, req.fy)),
                    &format!("{} drag", req.button.label()),
                    false,
                )?;
                mouse_drag_ext_tracked(
                    window, req.fx, req.fy, req.tx, req.ty, &opts, cursor,
                )?;
                output = summary.clone();
                need_dom_refresh = true;
                settle_ms = if req.is_3d { 48 } else { 24 };
            }

            "drag_drop" => {
                let from_id = args
                    .get("from_id")
                    .or_else(|| args.get("id"))
                    .and_then(|v| v.as_str());
                let from_name = args
                    .get("from_name")
                    .or_else(|| args.get("name"))
                    .and_then(|v| v.as_str());
                let from_node = last_snap.and_then(|s| s.find_node(from_id, from_name));
                let (fx, fy) = if let Some(n) = from_node {
                    n.center()
                } else {
                    let x = args.get("from_x").and_then(|v| v.as_i64()).ok_or_else(
                        || {
                            anyhow!(
                                "drag_drop requires from_id/from_name or from_x/from_y"
                            )
                        },
                    )? as i32;
                    let y = args.get("from_y").and_then(|v| v.as_i64()).ok_or_else(
                        || {
                            anyhow!(
                                "drag_drop requires from_id/from_name or from_x/from_y"
                            )
                        },
                    )? as i32;
                    (x, y)
                };

                let to_window_q = args
                    .get("to_window")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());

                let (dst_hwnd, default_dst_xy) = if let Some(ref q) = to_window_q {
                    let wins = self.uia.list_windows().await?;
                    let is_generic_browser =
                        matches!(q.as_str(), "browser" | "my browser" | "web browser");
                    let target_win = wins
                        .iter()
                        .find(|w| {
                            w.hwnd != window
                                && (if is_generic_browser {
                                    is_chromium_or_browser(&w.process_name)
                                } else {
                                    w.title.to_ascii_lowercase().contains(q)
                                        || w.process_name.to_ascii_lowercase().contains(q)
                                })
                        })
                        .cloned()
                        .ok_or_else(|| {
                            let open_list: Vec<String> = wins
                                .iter()
                                .filter(|w| w.hwnd != window && !w.title.is_empty())
                                .take(6)
                                .map(|w| format!("\"{}\"", short_label(&w.title, 28)))
                                .collect();
                            anyhow!(
                                "no destination window matching '{}' (open windows: {})",
                                q,
                                open_list.join(", ")
                            )
                        })?;
                    (Some(target_win.hwnd), Some(target_win.rect.center()))
                } else {
                    (None, None)
                };

                let to_id = args.get("to_id").and_then(|v| v.as_str());
                let to_name = args.get("to_name").and_then(|v| v.as_str());
                let to_node = last_snap.and_then(|s| s.find_node(to_id, to_name));
                let (tx, ty) = if let (Some(x), Some(y)) = (
                    args.get("to_x").and_then(|v| v.as_i64()),
                    args.get("to_y").and_then(|v| v.as_i64()),
                ) {
                    (x as i32, y as i32)
                } else if let Some(n) = to_node {
                    n.center()
                } else if let Some(xy) = default_dst_xy {
                    xy
                } else {
                    return Err(anyhow!(
                        "drag_drop requires to_window, to_id/to_name, or to_x/to_y"
                    ));
                };

                let src_label = from_node
                    .map(|n| short_label(&n.name, 16))
                    .unwrap_or_else(|| format!("({fx},{fy})"));
                let dst_label = to_window_q
                    .as_deref()
                    .map(|q| short_label(q, 16))
                    .or_else(|| to_node.map(|n| short_label(&n.name, 16)))
                    .unwrap_or_else(|| format!("({tx},{ty})"));
                summary = format!("Dropping {} -> {}", src_label, dst_label);
                cue(Some((fx, fy)), "Dragging to destination", false)?;
                mouse_drag_drop_tracked(window, fx, fy, dst_hwnd, tx, ty, cursor)?;
                output = format!(
                    "Dragged {} from ({},{}) and dropped onto {} at ({},{}).",
                    src_label, fx, fy, dst_label, tx, ty
                );
                need_dom_refresh = true;
                settle_ms = 60;
            }

            "clipboard_copy_files" => {
                let mut paths: Vec<String> = Vec::new();
                if let Some(arr) = args.get("paths").and_then(|v| v.as_array()) {
                    for p in arr {
                        if let Some(s) = p.as_str().filter(|s| !s.trim().is_empty()) {
                            paths.push(s.to_string());
                        }
                    }
                } else if let Some(single) = args.get("path").and_then(|v| v.as_str()) {
                    if !single.trim().is_empty() {
                        paths.push(single.to_string());
                    }
                }
                let paste =
                    args.get("paste").and_then(|v| v.as_bool()).unwrap_or(false);
                let as_image = args
                    .get("as_image")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let single_img = paths.len() == 1 && {
                    let low = paths[0].to_ascii_lowercase();
                    low.ends_with(".png")
                        || low.ends_with(".jpg")
                        || low.ends_with(".jpeg")
                };
                if as_image && single_img {
                    let (p, w, h) = clipboard_write_image_file(&paths[0])?;
                    summary = if paste {
                        format!("Pasting image ({w}x{h})")
                    } else {
                        format!("Copied image ({w}x{h})")
                    };
                    if paste {
                        if window != 0 {
                            let _ = focus_window_by_hwnd(window);
                        }
                        send_hotkey("ctrl+v")?;
                        need_dom_refresh = true;
                        settle_ms = 50;
                    }
                    output = format!(
                        "Copied image pixels ({w}x{h}) from {} to clipboard{}.",
                        p.display(),
                        if paste { " and pressed Ctrl+V" } else { "" }
                    );
                } else {
                    let resolved = clipboard_write_files(&paths)?;
                    summary = if paste {
                        format!("Pasting {} file(s)", resolved.len())
                    } else {
                        format!("Copied {} file(s)", resolved.len())
                    };
                    if paste {
                        if window != 0 {
                            let _ = focus_window_by_hwnd(window);
                        }
                        send_hotkey("ctrl+v")?;
                        need_dom_refresh = true;
                        settle_ms = 50;
                    }
                    let names: Vec<String> =
                        resolved.iter().map(|p| p.display().to_string()).collect();
                    output = format!(
                        "Placed {} file(s) on Windows clipboard (CF_HDROP){}: {}",
                        resolved.len(),
                        if paste { " and pressed Ctrl+V" } else { "" },
                        names.join(", ")
                    );
                }
            }

            "draw_strokes" => {
                let smooth =
                    args.get("smooth").and_then(|v| v.as_bool()).unwrap_or(true);
                let strokes = parse_draw_strokes_args(args)?;
                summary = format!("Drawing {} stroke(s)", strokes.len());
                cue(strokes.iter().flatten().next().copied(), "Drawing", false)?;
                let browser = last_snap
                    .is_some_and(|s| is_chromium_or_browser(&s.window.process_name));
                let drawn =
                    draw_paced(window, &strokes, smooth, cursor, browser, || {
                        cancel_hub.as_ref().is_some_and(|hub| hub.is_cancelled())
                    })?;
                output = format!("Drew {} smooth stroke(s) on canvas.", drawn);
                need_dom_refresh = true;
                settle_ms = 24;
            }

            "clipboard_read" => {
                let max_chars = args
                    .get("max_chars")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(4000) as usize;
                summary = "Reading clipboard".into();
                output = match clipboard_read(max_chars)? {
                    ClipboardContent::Text(t) => {
                        format!("Clipboard text ({} chars):\n{}", t.chars().count(), t)
                    }
                    ClipboardContent::Image { width, height } => {
                        format!("Clipboard contains an image ({width}x{height} px).")
                    }
                    ClipboardContent::Empty => "Clipboard is empty.".into(),
                };
            }

            "clipboard_write" => {
                let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let paste =
                    args.get("paste").and_then(|v| v.as_bool()).unwrap_or(false);
                let hover_xy = match (
                    args.get("x").and_then(|v| v.as_i64()),
                    args.get("y").and_then(|v| v.as_i64()),
                ) {
                    (Some(x), Some(y)) => Some((x.try_into()?, y.try_into()?)),
                    _ => None,
                };
                summary = if paste {
                    format!("Pasting {} chars", text.chars().count())
                } else {
                    format!("Copied {} chars", text.chars().count())
                };
                clipboard_write_text(text)?;
                if paste {
                    if window != 0 {
                        let _ = focus_window_by_hwnd(window);
                    }
                    if let Some((hx, hy)) = hover_xy {
                        let _scope = BatchCursorScope::enter();
                        let _ = hover_point(window, hx, hy);
                        send_hotkey("ctrl+v")?;
                        tokio::time::sleep(Duration::from_millis(120)).await;
                    } else {
                        send_hotkey("ctrl+v")?;
                    }
                    need_dom_refresh = true;
                    settle_ms = 24;
                    output = format!(
                        "Copied {} chars to clipboard and pressed Ctrl+V.",
                        text.chars().count()
                    );
                } else {
                    output = format!(
                        "Copied {} chars to Windows clipboard.",
                        text.chars().count()
                    );
                }
            }

            "snippet" => {
                let res_str = args
                    .get("resolution")
                    .and_then(|v| v.as_str())
                    .unwrap_or("360p");
                let resolution = ScreenResolution::from_str_loose(res_str);
                let copy_to_clipboard = args
                    .get("copy_to_clipboard")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let save_path = args.get("save_path").and_then(|v| v.as_str());
                let max_width = args
                    .get("max_width")
                    .and_then(|v| v.as_u64())
                    .map(|v| v.clamp(240, 1920) as u32)
                    .unwrap_or(1920);
                let attach =
                    args.get("attach").and_then(|v| v.as_bool()).unwrap_or(true);
                let crop_mode = args
                    .get("crop")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let target_window = args
                    .get("window")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());

                // Optional `window` argument: cleanly focus the target app window or browser tab first!
                let mut focused_snap: Option<UiSnapshot> = None;
                if let Some(win_q) = target_window {
                    let q_low = win_q.to_ascii_lowercase();
                    if !is_self_target_query(&q_low) {
                        let mut switched = false;
                        if let Ok(wins) = self.uia.list_windows().await {
                            if let Some(w) = wins.into_iter().find(|w| {
                                !platen::index::is_self_window(w)
                                    && (w.title.to_ascii_lowercase().contains(&q_low)
                                        || w.process_name
                                            .to_ascii_lowercase()
                                            .contains(&q_low))
                            }) {
                                let _ = manage_window_hwnd(w.hwnd, WindowAction::Focus);
                                switched = true;
                            }
                        }
                        if !switched {
                            let _ = self.try_activate_existing_tab(win_q, None).await;
                        }
                        tokio::time::sleep(Duration::from_millis(160)).await;
                        focused_snap = self.uia.snapshot_foreground(50).await.ok();
                    }
                }
                let active_snap = focused_snap.as_ref().or(last_snap);
                let scope = if let Some(reg) = parse_region_scope(args, active_snap) {
                    reg
                } else if matches!(
                    crop_mode.as_str(),
                    "canvas" | "content" | "viewport"
                ) {
                    smart_content_crop_scope(active_snap)
                        .unwrap_or(ScreenshotScope::Window)
                } else {
                    ScreenshotScope::Window
                };

                let res = capture_snippet_sized(
                    resolution,
                    scope,
                    copy_to_clipboard,
                    save_path,
                    max_width,
                )?;
                let shot = res.screenshot;
                summary = format!(
                    "Snippet {}x{}{}",
                    shot.orig_width,
                    shot.orig_height,
                    if res.copied_to_clipboard {
                        " (copied)"
                    } else {
                        ""
                    }
                );
                let mut extra = Vec::new();
                if res.copied_to_clipboard {
                    extra.push("Copied crisp PNG image to Windows clipboard (ready for Ctrl+V).".to_string());
                }
                if let Some(p) = res.saved_path {
                    extra.push(format!("Saved PNG to {p}."));
                }
                output = format!(
                    "Snippet captured ({}, {}x{}, {} bytes). Screen origin=({},{}), region={}x{}. To click a visual pixel (ix,iy) in this snippet: x = {} + ix*{}/{}, y = {} + iy*{}/{}. {}",
                    shot.resolution,
                    shot.img_width,
                    shot.img_height,
                    shot.size_bytes,
                    shot.orig_left,
                    shot.orig_top,
                    shot.orig_width,
                    shot.orig_height,
                    shot.orig_left,
                    shot.orig_width,
                    shot.img_width.max(1),
                    shot.orig_top,
                    shot.orig_height,
                    shot.img_height.max(1),
                    extra.join(" ")
                );
                cue(
                    Some((
                        shot.orig_left + shot.orig_width as i32 / 2,
                        shot.orig_top + shot.orig_height as i32 / 2,
                    )),
                    action_label(tool),
                    false,
                )?;
                if attach {
                    attached_image = Some(ChatImage {
                        mime_type: shot.mime_type,
                        base64_data: shot.base64_data,
                    });
                }
            }

            "annotate_screen" | "highlight" => {
                let duration_ms = args
                    .get("duration_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(9000);
                let append = args
                    .get("append")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let items = parse_annotation_args(args, last_snap)?;
                let anchor = items.first().and_then(|item| match item {
                    AnnotationItem::Box {
                        x,
                        y,
                        width,
                        height,
                        ..
                    } => Some((x + width, y + height)),
                    AnnotationItem::Label { x, y, .. } => Some((*x, y + 32)),
                    AnnotationItem::Arrow { to_x, to_y, .. } => Some((*to_x, *to_y)),
                    AnnotationItem::Circle { cx, cy, .. } => Some((*cx, *cy)),
                    AnnotationItem::Line { points, .. } => points.first().copied(),
                });
                cue(anchor, "", false)?;
                let count = show_screen_annotations(items, duration_ms, append)?;
                summary = format!("Highlighted {} item(s) on screen", count);
                output = if duration_ms == 0 {
                    format!(
                        "Drew {} persistent click-through annotation(s) on screen.",
                        count
                    )
                } else {
                    format!(
                        "Drew {} click-through annotation(s) on screen (auto-fades in {}s).",
                        count,
                        (duration_ms + 500) / 1000
                    )
                };
            }

            "clear_annotations" => {
                clear_screen_annotations()?;
                summary = "Cleared screen annotations".into();
                output = "Cleared all on-screen highlights and drawings.".into();
            }

            "wait" | "watch_dom" => {
                dom_watch_spec = parse_dom_watch_spec(args, last_snap);
                wait_until_change = args
                    .get("until_change")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let has_watch = dom_watch_spec.is_some();
                let default_ms = if has_watch {
                    12_000
                } else if wait_until_change {
                    15_000
                } else {
                    500
                };
                let max_ms = if has_watch || wait_until_change {
                    30_000
                } else {
                    4_000
                };
                let ms = args
                    .get("ms")
                    .and_then(|v| v.as_u64())
                    .or_else(|| {
                        args.get("seconds")
                            .and_then(|v| v.as_u64())
                            .map(|s| s * 1000)
                    })
                    .unwrap_or(default_ms)
                    .clamp(16, max_ms);
                summary = if let Some(ref spec) = dom_watch_spec {
                    format!("Watching DOM: {}", short_label(&spec.describe(), 24))
                } else if wait_until_change {
                    "Watching for next reply/update".into()
                } else {
                    "Waiting for state settle".into()
                };
                if !observe_after && !has_watch && !wait_until_change {
                    // Mid-batch mechanical settle sleep (e.g. menu open -> submenu hotkey):
                    // sleep exact requested duration without burning 350ms on an unused UIA DOM scan!
                    let sleep_ms = ms.min(2500);
                    if let Some(ref hub) = cancel_hub {
                        tokio::select! {
                            biased;
                            _ = hub.cancelled() => { aborted_by_user = true; }
                            _ = tokio::time::sleep(Duration::from_millis(sleep_ms)) => {}
                        }
                    } else {
                        tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
                    }
                    need_dom_refresh = false;
                    settle_ms = 0;
                    output = format!("Slept {sleep_ms}ms for UI settle");
                } else {
                    need_dom_refresh = true;
                    settle_ms = ms.min(60);
                    output = if let Some(ref spec) = dom_watch_spec {
                        format!(
                            "Watching parsed DOM for {} (timeout {ms}ms)",
                            spec.describe()
                        )
                    } else if wait_until_change {
                        format!(
                            "Monitored screen for new message/change (window {ms}ms)"
                        )
                    } else {
                        format!("Waited for visual settle (budget {ms}ms)")
                    };
                    refresh_budget = ms;
                }
            }

            "inspect" => {
                summary = "Inspecting UIA DOM".into();
                output = "Refreshed foreground UIA DOM.".into();
                need_dom_refresh = true;
                settle_ms = 0;
            }

            "screenshot" => {
                let res_str = args
                    .get("resolution")
                    .and_then(|v| v.as_str())
                    .unwrap_or("240p");
                let scope_str = args
                    .get("scope")
                    .and_then(|v| v.as_str())
                    .unwrap_or("window");
                let annotate = args
                    .get("annotate")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let copy_to_clipboard = args
                    .get("copy_to_clipboard")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let save_path = args.get("save_path").and_then(|v| v.as_str());
                let resolution = ScreenResolution::from_str_loose(res_str);
                let scope = if let Some(reg) = parse_region_scope(args, last_snap) {
                    reg
                } else if scope_str.eq_ignore_ascii_case("screen") {
                    ScreenshotScope::Screen
                } else {
                    ScreenshotScope::Window
                };

                let (shot, extra_note) = if copy_to_clipboard || save_path.is_some() {
                    let snip = capture_snippet(
                        resolution,
                        scope,
                        copy_to_clipboard,
                        save_path,
                    )?;
                    let mut notes = Vec::new();
                    if snip.copied_to_clipboard {
                        notes.push("Copied image to Windows clipboard.".to_string());
                    }
                    if let Some(p) = snip.saved_path {
                        notes.push(format!("Saved PNG to {p}."));
                    }
                    (snip.screenshot, notes.join(" "))
                } else {
                    let boxes: Vec<(i32, i32, i32, i32)> = if annotate {
                        last_snap
                            .map(|s| {
                                s.nodes
                                    .iter()
                                    .filter(|n| n.is_interactive())
                                    .map(|n| {
                                        (
                                            n.rect.left,
                                            n.rect.top,
                                            n.rect.right,
                                            n.rect.bottom,
                                        )
                                    })
                                    .collect()
                            })
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    (
                        capture_screenshot(resolution, scope, &boxes)?,
                        String::new(),
                    )
                };
                summary = format!(
                    "Captured {} {} ({}KB)",
                    shot.resolution,
                    scope_str,
                    (shot.size_bytes + 512) / 1024
                );
                output = format!(
                    "Screenshot captured ({}, {}x{}, {} bytes). Screen origin=({},{}), original size={}x{}. To click a visual pixel (ix,iy) in this image, convert to screen coords: x = {} + ix*{}/{}, y = {} + iy*{}/{}.{}",
                    shot.resolution,
                    shot.img_width,
                    shot.img_height,
                    shot.size_bytes,
                    shot.orig_left,
                    shot.orig_top,
                    shot.orig_width,
                    shot.orig_height,
                    shot.orig_left,
                    shot.orig_width,
                    shot.img_width.max(1),
                    shot.orig_top,
                    shot.orig_height,
                    shot.img_height.max(1),
                    if extra_note.is_empty() {
                        String::new()
                    } else {
                        format!(" {extra_note}")
                    }
                );
                cue(
                    Some((
                        shot.orig_left + shot.orig_width as i32 / 2,
                        shot.orig_top + shot.orig_height as i32 / 2,
                    )),
                    action_label(tool),
                    false,
                )?;
                attached_image = Some(ChatImage {
                    mime_type: shot.mime_type,
                    base64_data: shot.base64_data,
                });
            }

            "memory_save" => {
                let kind = args
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("memory");
                let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
                let content =
                    args.get("content").and_then(|v| v.as_str()).unwrap_or("");
                summary = format!("Saved memory \"{}\"", short_label(key, 20));
                output = self.memory.save(kind, key, content)?;
            }

            "memory_search" => {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let limit =
                    args.get("limit").and_then(|v| v.as_u64()).unwrap_or(5) as usize;
                let hits = self.memory.search(query, limit)?;
                summary = format!("Memory search ({} hits)", hits.len());
                if hits.is_empty() {
                    output = format!("No markdown memory entries matched '{}'.", query);
                } else {
                    output = hits
                        .into_iter()
                        .map(|h| format!("[{}] {}\n{}", h.file, h.heading, h.snippet))
                        .collect::<Vec<_>>()
                        .join("\n---\n");
                }
            }

            "memory_read" => {
                let file = args
                    .get("file")
                    .and_then(|v| v.as_str())
                    .unwrap_or("scratchpad.md");
                let max_chars = args
                    .get("max_chars")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2400) as usize;
                summary = format!("Read {}", short_label(file, 20));
                output = self.memory.read(file, max_chars)?;
            }

            other => {
                return Err(anyhow!("unknown tool '{}'", other));
            }
        }

        let new_snapshot = if let Some(spec) = dom_watch_spec.filter(|_| observe_after)
        {
            // Code-level parsed-DOM element-change trigger: polls UIA DOM in pure Rust with
            // zero LLM turns and triggers the EXACT millisecond the target element appears,
            // disappears, or changes from its baseline value (instantly cancellable via Stop!).
            let deadline =
                Instant::now() + Duration::from_millis(refresh_budget.max(100));
            let mut latest: Option<UiSnapshot> = None;
            let mut triggered_msg: Option<String> = None;
            loop {
                if cancel_hub.as_ref().is_some_and(|h| h.is_cancelled()) {
                    aborted_by_user = true;
                    break;
                }
                if let Ok(snap) = self.uia.snapshot_foreground(90).await {
                    if let Some(hit) = eval_dom_watch_predicate(&spec, &snap, last_snap)
                    {
                        triggered_msg = Some(hit);
                        latest = Some(snap);
                        break;
                    }
                    latest = Some(snap);
                }
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                let sleep_dur = Duration::from_millis(60).min(deadline - now);
                if let Some(ref hub) = cancel_hub {
                    tokio::select! {
                        biased;
                        _ = hub.cancelled() => {
                            aborted_by_user = true;
                            break;
                        }
                        _ = tokio::time::sleep(sleep_dur) => {}
                    }
                } else {
                    tokio::time::sleep(sleep_dur).await;
                }
            }
            let elapsed_ms = started.elapsed().as_millis();
            if aborted_by_user {
                output = format!("DOM watch cancelled after {elapsed_ms}ms.");
            } else if let Some(hit) = triggered_msg {
                output = format!("[DOM TRIGGERED in {elapsed_ms}ms]: {hit}");
            } else {
                output = format!(
                    "[DOM WATCH TIMEOUT after {elapsed_ms}ms]: Condition ({}) did not trigger yet.",
                    spec.describe()
                );
            }
            latest
        } else if need_dom_refresh && observe_after {
            // Pure-Rust temporal CV transition watcher: exits the INSTANT the new screen state
            // paints and stabilizes instead of sleeping fixed multi-second delays!
            let cv_report = if let Some(base) = cv_baseline {
                let (onset_ms, settle_cap_ms, poll_ms) = match tool {
                    "open_url" | "open_app" | "open_path" => (850, 480, 30),
                    "window_control" | "focus_window" => (220, 180, 24),
                    "wait" if wait_until_change => (refresh_budget, 260, 60),
                    "wait" => (refresh_budget.clamp(250, 1200), refresh_budget, 40),
                    _ => (110, 240, 24),
                };
                let hub_for_cv = cancel_hub.clone();
                tokio::task::spawn_blocking(move || {
                    if let Some(hub) = hub_for_cv {
                        wait_for_visual_transition_cancellable(
                            &base,
                            onset_ms,
                            settle_cap_ms,
                            poll_ms,
                            move || hub.is_cancelled(),
                        )
                    } else {
                        wait_for_visual_transition(
                            &base,
                            onset_ms,
                            settle_cap_ms,
                            poll_ms,
                        )
                    }
                })
                .await
                .ok()
            } else {
                if settle_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(settle_ms)).await;
                }
                None
            };
            if cancel_hub.as_ref().is_some_and(|h| h.is_cancelled()) {
                aborted_by_user = true;
            }
            if let Some(ref rep) = cv_report {
                output.push(' ');
                output.push_str(&rep.summary_tag());
            }
            // For static-chrome GPU apps (e.g. Blender / games exposing <=8 UIA nodes),
            // if the same HWND is still foreground after click/hotkey/drag/scroll/wait, reuse
            // `last_snap` in 0ms instead of stalling 400-2180ms re-walking an empty UIA tree!
            let same_sparse_gpu_window = last_snap.is_some_and(|s| {
                s.nodes.len() <= 8
                    && window != 0
                    && matches!(
                        tool,
                        "click"
                            | "hotkey"
                            | "drag"
                            | "draw_strokes"
                            | "scroll"
                            | "wait"
                    )
                    && foreground_window_rect().is_some_and(|(fg, ..)| fg == window)
            });
            let mut fresh = if same_sparse_gpu_window {
                last_snap.cloned()
            } else {
                self.uia.snapshot_foreground(90).await.ok()
            };
            // Browser navigation and sorting can briefly expose the old results.
            // Recheck locally only when needed (CV already settled normal clicks & waits!).
            let opened_url = if tool == "open_url" {
                args.get("url").and_then(|v| v.as_str()).unwrap_or("")
            } else {
                ""
            };
            let is_new_google_doc = opened_url.contains("docs.new")
                || opened_url.contains("sheets.new")
                || opened_url.contains("slides.new");
            let is_youtube_results = opened_url.contains("youtube.com/results?");
            let launched_app_q = if tool == "open_app" {
                args.get("app")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_ascii_lowercase())
            } else {
                None
            };
            let cv_already_settled =
                cv_report.as_ref().is_some_and(|r| r.changed && r.settled);
            let is_yt_sort_tab = matches!(tool, "click" | "select")
                && last_snap.is_some_and(|prev| {
                    is_channel(prev)
                        && prev
                            .find_node(args["id"].as_str(), args["name"].as_str())
                            .is_some_and(|n| {
                                n.role == "tab"
                                    && matches!(
                                        n.name.as_str(),
                                        "Oldest" | "Latest" | "Popular"
                                    )
                            })
                });
