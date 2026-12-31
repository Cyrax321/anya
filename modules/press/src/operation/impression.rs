use std::{sync::Arc, time::Instant};

use anyhow::Result;
use fountain::{
    AgentDecision, ChatImage, PlannedStep, ProviderEngine, TurnDelta, TurnRequest,
    extract_decision,
};
use parking_lot::RwLock;
use plate::{
    AppConfig, RunTrace, SteerEvent, SteerSource, SteeringHub, TraceEvent,
    TraceEventKind, TraceStore,
};
use platen::index::UiSnapshot;
use tokio::sync::mpsc;

use crate::{
    agenda::{self, Change, Paused},
    executor::ToolExecutor,
    prompt::SYSTEM_PROMPT,
};

/// Presentation state is explicit so provider text cannot change the activity indicator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Activity {
    #[default]
    Idle,
    Reading,
    Thinking,
    Acting,
    Watching,
    Verifying,
}

#[derive(Debug, Clone, Default)]
pub struct LiveStatus {
    pub activity: Activity,
    pub output_clock: String,
    pub action_flash: Option<(Instant, Instant, String)>,
    pub running: bool,
    pub step: usize,
    pub goal: String,
    pub status_text: String,
    pub last_run_id: Option<String>,
    /// Row 2 in Floating HUD: live streaming / latest reasoning thought
    pub thinking_text: String,
    /// Row 3 in Floating HUD: latest active tool call / action summary
    pub tool_text: String,
    /// Expanded Row 3 log: recent tool calls with timings in this session
    pub tool_history: Vec<String>,
    /// Row 4 in Floating HUD: latest response / answer transcript from Anya
    pub output_text: String,
    /// Timestamp when `output_text` was last updated (keeps notch gently open to read responses)
    pub output_updated_at: Option<Instant>,
}

impl LiveStatus {
    fn publish_reply(&mut self, text: &str) {
        self.output_text = text.to_owned();
        self.output_clock = chrono::Local::now().format("%H:%M:%S").to_string();
        self.output_updated_at = Some(Instant::now());
    }

    fn begin_tool(&mut self, tool: &str, args: &serde_json::Value) {
        self.activity = match tool {
            "wait" | "watch_dom" => Activity::Watching,
            "inspect" | "screenshot" | "snippet" => Activity::Reading,
            _ => Activity::Acting,
        };
        let label = crate::executor::action_caption(tool, args);
        let now = Instant::now();
        let start = self
            .action_flash
            .as_ref()
            .filter(|(_, last, _)| last.elapsed().as_millis() < 1400)
            .map_or(now, |(start, _, _)| *start);
        self.action_flash =
            (self.activity == Activity::Acting).then(|| (start, now, label.clone()));
        self.tool_text = format!("{label}…");
    }
}

#[derive(Debug, Clone)]
pub struct SessionTurn {
    pub goal: String,
    pub summary: String,
}

/// Watermarked summary generated asynchronously in the background before context rollover
/// so rotating to a fresh session swaps in compressed history + verbatim delta turns with 0ms stall.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompactedMemory {
    pub summary: String,
    pub covered_turns: usize,
    pub covered_actions: usize,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone)]
pub struct AgentRunOutcome {
    pub run_id: String,
    pub latest_input: SteerEvent,
    pub used_provider: bool,
    pub provider_turns_in_session: usize,
    pub model_signature: String,
    pub model_label: String,
    pub history: Vec<SessionTurn>,
    pub total_history_turns: usize,
    pub compacted: Option<CompactedMemory>,
    pub recent_actions: Vec<String>,
    pub success: bool,
    pub summary: String,
    pub steps_taken: usize,
    pending_tasks: Vec<Paused>,
    cancel_epoch: u64,
    pub total_ms: u64,
}

#[derive(Clone)]
pub struct AgentHarness {
    pub providers: ProviderEngine,
    pub executor: ToolExecutor,
    pub traces: TraceStore,
    pub hub: SteeringHub,
    pub live_status: Arc<RwLock<LiveStatus>>,
    pub dom_watch_flag: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl AgentHarness {
    pub fn new(
        providers: ProviderEngine,
        executor: ToolExecutor,
        traces: TraceStore,
        hub: SteeringHub,
    ) -> Self {
        Self {
            providers,
            executor,
            traces,
            hub,
            live_status: Arc::new(RwLock::new(LiveStatus::default())),
            dom_watch_flag: None,
        }
    }

    pub fn with_dom_watch_flag(
        mut self,
        flag: Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        self.dom_watch_flag = Some(flag);
        self
    }

    pub fn status(&self) -> LiveStatus {
        self.live_status.read().clone()
    }

    pub fn set_status_text(&self, text: impl Into<String>) {
        self.live_status.write().status_text = text.into();
    }

    /// Runs a full observe-plan-act-steer computer-use task with live 3-word user steering
    /// and real-time UIA DOM-change event steering.
    pub async fn run_task(
        &self,
        initial_goal: impl Into<String>,
        cfg: AppConfig,
        pinned_hwnd: Option<isize>,
    ) -> Result<AgentRunOutcome> {
        let mut events = self.hub.subscribe();
        let text = initial_goal.into();
        let initial = SteerEvent::text_final(&text, text.split_whitespace().count());
        self.run_with_events(initial, cfg, pinned_hwnd, None, &mut events)
            .await
    }

    pub async fn run_with_events(
        &self,
        mut input: SteerEvent,
        cfg: AppConfig,
        pinned_hwnd: Option<isize>,
        resume: Option<&AgentRunOutcome>,
        steer_rx: &mut tokio::sync::broadcast::Receiver<SteerEvent>,
    ) -> Result<AgentRunOutcome> {
        let started = Instant::now();
        input.text = input.text.trim().to_string();
        {
            let mut status = self.live_status.write();
            anyhow::ensure!(!status.running, "Another task is already active");
            self.hub.reset_for_run();
            status.running = true;
            status.activity = Activity::Reading;
            status.output_text.clear();
            status.output_clock.clear();
            status.action_flash = None;
            status.output_updated_at = None;
        }
        // RAII guard guarantees `live_status.running` ALWAYS resets to `false` on ANY early return,
        // error, cancel, or unwind — the Notch Stop button and runner can NEVER get stuck!
        struct RunActiveGuard {
            live_status: Arc<RwLock<LiveStatus>>,
            dom_watch_flag: Option<Arc<std::sync::atomic::AtomicBool>>,
        }
        impl Drop for RunActiveGuard {
            fn drop(&mut self) {
                let mut st = self.live_status.write();
                st.running = false;
                st.activity = Activity::Idle;
                if let Some(ref flag) = self.dom_watch_flag {
                    flag.store(false, std::sync::atomic::Ordering::SeqCst);
                }
            }
        }
        let _run_guard = RunActiveGuard {
            live_status: Arc::clone(&self.live_status),
            dom_watch_flag: self.dom_watch_flag.clone(),
        };
        if let Some(ref flag) = self.dom_watch_flag {
            flag.store(cfg.dom_event_steering, std::sync::atomic::Ordering::SeqCst);
        }

        let (run_id, offset) = resume
            .and_then(|prior| {
                let id = &prior.run_id;
                self.traces.resume(id, &input.text).map(|step| {
                    self.traces.update_model_info(
                        id,
                        cfg.provider.id(),
                        &cfg.model,
                        cfg.reasoning_effort.as_str(),
                    );
                    (id.to_string(), step)
                })
            })
            .unwrap_or_else(|| {
                (
                    self.traces.start_run(RunTrace::new(
                        &input.text,
                        cfg.provider.id(),
                        &cfg.model,
                        cfg.reasoning_effort.as_str(),
                    )),
                    0,
                )
            });

        {
            let mut st = self.live_status.write();
            st.running = true;
            st.step = 0;
            st.goal = input.text.clone();
            st.status_text = format!("Starting: {}", input.text);
            st.thinking_text.clear();
            st.tool_text.clear();
            st.last_run_id = Some(run_id.clone());
        }

        let continuation = resume
            .filter(|prev| prev.run_id == run_id && input.extends(&prev.latest_input));
        let event = if continuation.is_some() {
            TraceEvent::new(
                offset,
                TraceEventKind::WordSteer,
                format!("Live continuation ({} words)", input.word_count),
                format!("Full: \"{}\"", input.text),
            )
        } else {
            TraceEvent::new(
                offset,
                TraceEventKind::RunStarted,
                format!("Started ({} · {})", cfg.provider.short_name(), cfg.model),
                format!("Goal: {}", input.text),
            )
        };
        self.traces.push_event(&run_id, event);

        // Capture initial foreground (or pinned sandbox) UIA DOM (high-signal, pruned!)
        let mut last_snap: Option<UiSnapshot> = match pinned_hwnd {
            None if crate::local::early_launch(&input, Some(&self.executor.apps))
                .is_some() =>
            {
                None
            }
            Some(hwnd) => {
                let _ = self.executor.focus_hwnd(hwnd);
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                self.executor.uia.snapshot_window(hwnd, 90).await.ok()
            }
            None => self.executor.uia.snapshot_foreground(90).await.ok(),
        };

        if let Some(ref snap) = last_snap {
            self.record_snapshot_visit(snap);
            self.traces.push_event(
                &run_id,
                TraceEvent::new(
                    offset,
                    TraceEventKind::DomSnapshot,
                    format!("Initial UIA DOM ({} nodes)", snap.nodes.len()),
                    snap.to_compact_prompt(90),
                )
                .with_duration(snap.captured_ms),
            );
        }

        let mut pending_images: Vec<ChatImage> = Vec::new();
        let mut verification_frame = false;
        let mut parse_failures = 0;
        let mut provider_blocked = false;
        let mut reminded_renderer = false;
        let mut last_action_report = String::new();
        let mut last_tool_sig = String::new();
        let mut repeat_count = 0usize;
        let mut recovery_note = String::new();
        let mut needs_visual_verify = false;
        let mut verify_passes = 0usize;
        const MAX_VISUAL_VERIFY_PASSES: usize = 2;
        let mut final_success = false;
        let mut final_summary = String::new();
        let mut steps_taken = 0usize;
        let mut committed_prefix = String::new();

        let account = cfg.account_id(&cfg.provider);
        let providers = self.providers.for_account(account);
        let model_signature = format!(
            "{}:{}:{}:{account:?}",
            cfg.provider.id(),
            cfg.model,
            cfg.reasoning_effort.as_str()
        );
        let model_label = cfg.model_pill_label();
        // Roll over the underlying ACP LLM context every 10 turns (or on model switch) so turn #92
        // stays just as fast as turn #1 (~2s instead of 14s!). At turn 7 (70% full), fire an async
        // background sidecar pre-compactor + standby session pre-warm so Turn 10 swaps with 0ms stall!
        const MAX_ACP_TURNS_BEFORE_ROLLOVER: usize = 12;
        const PRECOMPACT_TRIGGER_TURN: usize = 8;
        let switched_model = resume
            .filter(|p| p.run_id == run_id && p.model_signature != model_signature);
        let same_acp_context = resume.is_some_and(|p| {
            p.used_provider
                && p.run_id == run_id
                && p.model_signature == model_signature
                && p.provider_turns_in_session < MAX_ACP_TURNS_BEFORE_ROLLOVER
        });
        let mut needs_session = !same_acp_context;
        let mut used_provider = same_acp_context;
        let mut provider_turns_in_session = if same_acp_context {
            resume.map_or(0, |p| p.provider_turns_in_session)
        } else {
            0
        };
        let mut prior_history: Vec<SessionTurn> =
            resume.map(|p| p.history.clone()).unwrap_or_default();
        let mut total_history_turns: usize = resume
            .map(|p| p.total_history_turns.max(p.history.len()))
            .unwrap_or(0);
        let mut compacted_memory: Option<CompactedMemory> = resume
            .filter(|p| p.run_id == run_id)
            .and_then(|p| p.compacted.clone());
        let precompact_slot: Arc<RwLock<Option<CompactedMemory>>> =
            Arc::new(RwLock::new(None));
        let mut precompact_launched = false;
        let mut recent_actions: Vec<String> =
            resume.map(|p| p.recent_actions.clone()).unwrap_or_default();
        let mut total_actions_count: usize = recent_actions.len();

        // T3-style Provider Context Handoff when user switches provider/model mid-session!
        let mut handoff_packet: Option<String> = None;
        if let Some(prev) = switched_model {
            let mut packet = format!(
                "[PROVIDER CONTEXT HANDOFF]\nSwitched from {} to {} inside the SAME continuous session.\nContinue seamlessly from the current desktop state without repeating already completed work.\n",
                prev.model_label, model_label
            );
            if !prev.history.is_empty() {
                packet.push_str("Prior completed turns handed off:\n");
                for (i, h) in prev.history.iter().rev().take(6).rev().enumerate() {
                    packet.push_str(&format!(
                        "{}. User: \"{}\" -> {}\n",
                        i + 1,
                        h.goal,
                        h.summary
                    ));
                }
            }
            if !prev.recent_actions.is_empty() {
                packet.push_str("Recent actions already executed:\n");
                for act in prev.recent_actions.iter().rev().take(8).rev() {
                    packet.push_str(&format!("- {}\n", act));
                }
            }
            let mem = self.executor.memory.compact_prompt_context(1100);
            if !mem.is_empty() {
                packet.push_str(&mem);
            }
            let visible_note = format!(
                "Handed off {} turn(s) and {} action(s) from {} -> {}",
                prev.history.len(),
                prev.recent_actions.len(),
                prev.model_label,
                model_label
            );
            self.traces.push_event(
                &run_id,
                TraceEvent::new(
                    offset,
                    TraceEventKind::ContextHandoff,
                    format!("Handoff · {} → {}", prev.model_label, model_label),
                    visible_note,
                ),
            );
            handoff_packet = Some(packet);
        }
        // Keep a separate checkpoint for each unfinished task. Never queue stale model
        // steps or screen coordinates: resumption always starts from a fresh observation.
        let cancel_epoch = self.hub.cancel_epoch();
        let mut pending = resume
            .filter(|p| p.run_id == run_id && p.cancel_epoch == cancel_epoch)
            .map(|p| p.pending_tasks.clone())
            .unwrap_or_default();
        let mut transition: Option<Change> = None;
        let mut round = 0usize;
        let mut model_ready = false;
        let mut bot_game: Option<crate::bot::Game> = None;
        let mut progress = Progress::default();
        'planning: loop {
            while self.hub.is_paused() && !self.hub.is_cancelled() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            if cfg.model.trim().is_empty() {
                final_summary = "No model selected. Choose a model in Settings.".into();
                self.traces.push_event(
                    &run_id,
                    TraceEvent::new(
                        offset,
                        TraceEventKind::Error,
                        "Model required",
                        &final_summary,
                    ),
                );
                break;
            }
            if self.hub.is_cancelled() {
                final_success = false;
                final_summary = "Cancelled by user.".into();
                break;
            }
            if let Some(change) = transition.take() {
                bot_game = None;
                let step = offset + steps_taken;
                let log = |title: &str, detail: &str| {
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(
                            step,
                            TraceEventKind::StatusUpdate,
                            title,
                            detail,
                        ),
                    )
                };
                if let Some(ref flag) = self.dom_watch_flag {
                    flag.store(
                        cfg.dom_event_steering,
                        std::sync::atomic::Ordering::SeqCst,
                    );
                }
                let mut restore = None;
                match change {
                    Change::Stop => {
                        self.hub.request_cancel();
                        final_summary = "Cancelled by user.".into();
                        break;
                    }
                    Change::DropPrevious | Change::DropOriginal => {
                        if !pending.is_empty() {
                            let index = if matches!(change, Change::DropOriginal) {
                                0
                            } else {
                                pending.len() - 1
                            };
                            log(
                                "Discarded paused task",
                                &pending.remove(index).input.text,
                            );
                        }
                        recovery_note = "Continue the current task only. Check progress before acting.".into();
                        continue;
                    }
                    Change::Discard | Change::Finished => {
                        if final_success {
                            prior_history.push(SessionTurn {
                                goal: input.text.clone(),
                                summary: final_summary.clone(),
                            });
                            total_history_turns += 1;
                            self.executor
                                .memory
                                .append_session_turn(&input.text, &final_summary);
                            log("Interruption completed", &final_summary);
                            self.live_status.write().publish_reply(&final_summary);
                        } else {
                            log("Discarded current task", &input.text);
                        }
                        let Some(old) = pending.pop() else {
                            final_summary = "Discarded the current task.".into();
                            break;
                        };
                        restore = Some(old);
                    }
                    Change::Interrupt(next) => {
                        log("Paused task", &input.text);
                        pending.push(Paused {
                            input: input.clone(),
                            prefix: std::mem::take(&mut committed_prefix),
                            actions: std::mem::take(&mut recent_actions),
                            last_result: std::mem::take(&mut last_action_report),
                            window: last_snap.as_ref().map(|s| s.window.clone()),
                            verify: needs_visual_verify,
                            passes: verify_passes,
                            round,
                        });
                        // Keep at most 2 paused tasks so stale 4-minute-old goals never resurface
                        if pending.len() > 2 {
                            pending.remove(0);
                        }
                        input = next;
                    }
                    Change::Replace(next) => {
                        log("Replaced task", &input.text);
                        input = next;
                    }
                }
                pending_images.clear();
                verification_frame = false;
                parse_failures = 0;
                reminded_renderer = false;
                progress = Progress::default();
                last_tool_sig.clear();
                repeat_count = 0;
                handoff_packet = None;
                needs_session = true;
                provider_turns_in_session = 0;
                precompact_launched = false;
                final_success = false;
                final_summary.clear();
                if let Some(old) = restore {
                    input = old.input;
                    committed_prefix = old.prefix;
                    recent_actions = old.actions;
                    last_action_report = old.last_result;
                    needs_visual_verify = old.verify;
                    verify_passes = old.passes;
                    round = old.round.saturating_sub(1);
                    log("Resuming task", &input.text);
                    let mut window_note = String::new();
                    if let Some(win) = old.window {
                        // Never auto-refocus Anya's own companion window when resuming a task!
                        if !platen::index::is_self_window(&win) {
                            window_note = format!(
                                "Previously active window: {} ({}).",
                                win.title, win.process_name
                            );
                            // Check identity before restoring focus. A handle may have been recycled.
                            if pinned_hwnd.is_none()
                                && win.hwnd != 0
                                && !win.process_name.is_empty()
                                && self.executor.uia.list_windows().await.is_ok_and(
                                    |wins| {
                                        wins.iter().any(|w| {
                                            w.hwnd == win.hwnd
                                                && w.process_name == win.process_name
                                                && w.title == win.title
                                        })
                                    },
                                )
                                && !self.hub.is_cancelled()
                            {
                                let _ = self.executor.focus_hwnd(win.hwnd);
                            }
                        }
                    }
                    recovery_note = format!(
                        "[RESUMED TASK] {window_note} Check the current window and restore the right app/tab before acting. Continue unfinished work only. Never repeat completed actions or use old element IDs. Recent progress:\n{}",
                        recent_actions.join("\n")
                    );
                    if last_action_report.is_empty() && !recent_actions.is_empty() {
                        last_action_report = recent_actions.join("\n");
                    }
                } else {
                    log("New active task", &input.text);
                    round = 0;
                    needs_visual_verify = false;
                    verify_passes = 0;
                    committed_prefix.clear();
                    recent_actions.clear();
                    last_action_report.clear();
                    recovery_note.clear();
                }
                self.traces.update_goal(&run_id, &input.text);
                {
                    let mut st = self.live_status.write();
                    st.goal = input.text.clone();
                    st.activity = Activity::Reading;
                    st.action_flash = None;
                    st.thinking_text.clear();
                    st.tool_text.clear();
                    st.status_text =
                        format!("{} · {} paused", input.text, pending.len());
                }
                last_snap = match pinned_hwnd {
                    Some(hwnd) => {
                        self.executor.uia.snapshot_window(hwnd, 90).await.ok()
                    }
                    None if last_action_report.is_empty()
                        && crate::local::early_launch(
                            &input,
                            Some(&self.executor.apps),
                        )
                        .is_some() =>
                    {
                        None
                    }
                    None => self.executor.uia.snapshot_foreground(90).await.ok(),
                };
                if self.hub.is_cancelled() {
                    continue;
                }
            }
            round += 1;
            let continuous_mode = is_continuous_until_stop_goal(&input.text);
            if !continuous_mode && cfg.max_steps > 0 && round > cfg.max_steps {
                break;
            }
            steps_taken += 1;
            let step = offset + steps_taken;
            if self.hub.is_cancelled() {
                final_summary = "Cancelled by user.".into();
                self.traces.push_event(
                    &run_id,
                    TraceEvent::new(
                        step,
                        TraceEventKind::RunCancelled,
                        "Run Cancelled",
                        &final_summary,
                    ),
                );
                break;
            }

            // Background watermarked pre-compaction + standby session pre-warm at 70% of rollover
            // budget (turn 7 of 10). Runs concurrently on an isolated sidecar session so turns 8-10
            // execute with ZERO interruption, and Turn 10 swaps in the compressed memory + verbatim
            // delta turns with 0ms stall!
            if provider_turns_in_session >= PRECOMPACT_TRIGGER_TURN
                && provider_turns_in_session < MAX_ACP_TURNS_BEFORE_ROLLOVER
                && !precompact_launched
                && used_provider
            {
                precompact_launched = true;
                // 1) Pre-warm the NEXT standby session so Turn 10 rollover skips ~1.2s session/new!
                let warm_providers = providers.clone();
                let warm_kind = cfg.provider.clone();
                let warm_model = cfg.model.clone();
                let warm_effort = cfg.reasoning_effort;
                tokio::spawn(async move {
                    let _ = warm_providers
                        .warm_up_session(
                            warm_kind,
                            &warm_model,
                            warm_effort,
                            SYSTEM_PROMPT,
                        )
                        .await;
                });

                // 2) Compact older turns/actions in the background if there is real state to distill
                if let Some(digest_prompt) = build_precompaction_input(
                    compacted_memory.as_ref(),
                    &prior_history,
                    total_history_turns,
                    &recent_actions,
                    total_actions_count,
                    &input.text,
                ) {
                    let slot = Arc::clone(&precompact_slot);
                    let bg_providers = providers.clone();
                    let bg_kind = cfg.provider.clone();
                    let bg_byok = cfg.api().clone();
                    let bg_model = cfg.model.clone();
                    let snap_turns = total_history_turns;
                    let snap_actions = total_actions_count;
                    tokio::spawn(async move {
                        let t0 = Instant::now();
                        if let Ok(Some(summary)) = bg_providers
                            .compact_context(
                                &bg_kind,
                                &bg_byok,
                                &bg_model,
                                crate::prompt::COMPACTION_SYSTEM_PROMPT,
                                &digest_prompt,
                            )
                            .await
                        {
                            let clean = summary.trim();
                            if !clean.is_empty() && clean.len() <= 1400 {
                                *slot.write() = Some(CompactedMemory {
                                    summary: clean.to_string(),
                                    covered_turns: snap_turns,
                                    covered_actions: snap_actions,
                                    elapsed_ms: t0.elapsed().as_millis() as u64,
                                });
                            }
                        }
                    });
                }
            }

            // In long-running sessions, roll over the underlying ACP session every 10 turns so
            // turn #100 stays just as fast (~2s) as turn #1 without overflowing provider context!
            // Never block waiting for background pre-compaction: swap instantaneously if ready!
            if provider_turns_in_session >= MAX_ACP_TURNS_BEFORE_ROLLOVER {
                needs_session = true;
                provider_turns_in_session = 0;
                precompact_launched = false;
                if let Some(ready) = precompact_slot.write().take() {
                    let detail = format!(
                        "Swapped pre-compacted summary (0ms main-loop stall · background {}ms · covered {} turns, {} actions)",
                        ready.elapsed_ms, ready.covered_turns, ready.covered_actions
                    );
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(
                            step,
                            TraceEventKind::ContextHandoff,
                            "Pre-compacted context swapped (0ms stall)",
                            detail,
                        ),
                    );
                    compacted_memory = Some(ready);
                }
            }

            self.live_status.write().step = step;

            let pending_launch = if round == 1 && pinned_hwnd.is_none() {
                crate::local::early_launch(&input, Some(&self.executor.apps))
                    .map(|action| (input.clone(), action))
            } else {
                None
            };
            // Drain any queued 3-word user steers & coalesce DOM-change steers (keep latest 2!)
            let mut steer_notes = Vec::new();
            let mut dom_steers = Vec::new();
            while let Ok(ev) = steer_rx.try_recv() {
                if ev.source == SteerSource::DomChange {
                    dom_steers.push(ev);
                } else {
                    if let Some(change) = agenda::route(&input, &ev) {
                        transition = Some(change);
                        continue 'planning;
                    }
                    self.apply_steer_event(
                        &run_id,
                        step,
                        &ev,
                        &mut input,
                        &mut committed_prefix,
                        &mut steer_notes,
                    );
                }
            }
            // Wait locally for a missing object instead of sending an incomplete drawing
            // prompt and burning model turns inspecting an unchanged window.
            while matches!(
                input.source,
                SteerSource::VoiceFinal | SteerSource::VoicePartial
            ) && agenda::unfinished_request(&input.text)
            {
                self.live_status.write().activity = Activity::Watching;
                tokio::select! {
                    biased;
                    _ = self.hub.cancelled() => continue 'planning,
                    Some(ev) = next_user_intent(steer_rx) => {
                        if let Some(change) = agenda::route(&input, &ev) {
                            transition = Some(change);
                            continue 'planning;
                        }
                        self.apply_steer_event(&run_id, step, &ev, &mut input, &mut committed_prefix, &mut steer_notes);
                    }
                    _ = tokio::time::sleep(std::time::Duration::from_millis(3000)) => break,
                }
            }
            let dom_len = dom_steers.len();
            for ev in dom_steers.into_iter().skip(dom_len.saturating_sub(2)) {
                self.apply_steer_event(
                    &run_id,
                    step,
                    &ev,
                    &mut input,
                    &mut committed_prefix,
                    &mut steer_notes,
                );
            }

            if last_action_report.is_empty() && pinned_hwnd.is_none() {
                let prefix = pending_launch.filter(|(first, _)| input.extends(first));
                let has_more = prefix.is_some();
                let direct = prefix
                    .map(|(_, action)| action)
                    .or_else(|| {
                        crate::local::early_launch(&input, Some(&self.executor.apps))
                    })
                    .or_else(|| {
                        crate::local::point_out(&input.text, last_snap.as_ref()?)
                    })
                    .or_else(|| {
                        crate::local::playback(&input.text, last_snap.as_ref()?).map(
                            |(tool, args)| crate::local::LocalLaunch {
                                tool,
                                args,
                                has_trailing_clause: false,
                            },
                        )
                    });
                // A complete Mac app launch needs no online model or paid probe.
                // Compound requests and other tools still use the readiness check.
                let app_only = cfg!(target_os = "macos")
                    && input.is_final && !has_more && pending.is_empty()
                    && direct.as_ref().is_some_and(|launch| {
                        launch.tool == "open_app" && !launch.has_trailing_clause
                    });
                if !model_ready
                    && !app_only
                    && !cfg.api().local_only
                    && (direct.is_some() || crate::bot::requested(&input.text))
                {
                    // A local launch can otherwise mutate the desktop before an expired
                    // subscription or a bad model is detected. Never execute the probe output.
                    let check = Instant::now();
                    self.live_status.write().thinking_text =
                        format!("Checking {model_label}…");
                    let probe = TurnRequest {
                        model: cfg.model.clone(), effort: cfg.reasoning_effort, new_session: true,
                        system_prompt: "No tools. Respond only to this connection check.".into(),
                        prompt: r#"Connection check only. No actions. Return exactly {"done":"READY"}."#.into(), images: vec![],
                    };
                    let result = tokio::select! {
                        biased;
                        _ = self.hub.cancelled() => {
                            providers.cancel_inflight(&cfg.provider).await;
                            final_summary = "Cancelled by user.".into();
                            break;
                        }
                        result = tokio::time::timeout(std::time::Duration::from_secs(
                            if cfg.provider == plate::ProviderKind::OpenAiByok && fountain::compatible::compatible_base(&cfg.api().openai_base_url).is_ok_and(|url|fountain::compatible::is_loopback(&url)) {120} else {18}),
                            providers.send_turn(&cfg.provider, cfg.api(), &probe, None)) => result,
                    };
                    let error = match result {
                        Ok(Ok(r)) if ready_reply(&r.raw_text) => None,
                        Ok(Ok(r)) => Some(model_error(&r.raw_text, &model_label)),
                        Ok(Err(e)) => {
                            Some(model_error(&format!("{e:#}"), &model_label))
                        }
                        Err(_) => {
                            providers.cancel_inflight(&cfg.provider).await;
                            Some("Model check timed out. Check your connection or choose a model in Settings.".to_owned())
                        }
                    };
                    if let Some(msg) = error {
                        final_summary = msg;
                        self.traces.push_event(
                            &run_id,
                            TraceEvent::new(
                                step,
                                TraceEventKind::Error,
                                "Model unavailable",
                                &final_summary,
                            )
                            .with_duration(check.elapsed().as_millis() as u64),
                        );
                        break;
                    }
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(
                            step,
                            TraceEventKind::StatusUpdate,
                            "Model ready",
                            &model_label,
                        )
                        .with_duration(check.elapsed().as_millis() as u64),
                    );
                    needs_session = true;
                    model_ready = true;
                    self.live_status.write().thinking_text.clear();
                    // Re-read user steers that arrived during the check before dispatching.
                    if last_snap.is_some() || !steer_rx.is_empty() {
                        if last_snap.is_some() {
                            last_snap =
                                self.executor.uia.snapshot_foreground(90).await.ok();
                        }
                        round = round.saturating_sub(1);
                        continue;
                    }
                }
                if let Some(launch) = direct {
                    let tool = launch.tool;
                    let args = launch.args;
                    let has_trailing = has_more || launch.has_trailing_clause;
                    {
                        let mut st = self.live_status.write();
                        st.begin_tool(tool, &args);
                        st.tool_history.push(format!("local · {}", tool));
                        if st.tool_history.len() > 10 {
                            st.tool_history.remove(0);
                        }
                    }
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(
                            step,
                            TraceEventKind::ToolCall,
                            format!("Local · {tool}"),
                            "",
                        )
                        .with_tool(tool, args.clone()),
                    );
                    match self
                        .executor
                        .execute_observed(
                            tool,
                            &args,
                            last_snap.as_ref(),
                            &cfg,
                            tool == "click" || has_trailing,
                            Some(self.hub.clone()),
                        )
                        .await
                    {
                        Ok(action) => {
                            {
                                let mut st = self.live_status.write();
                                st.tool_text = format!(
                                    "{} ({}ms)",
                                    action.summary, action.duration_ms
                                );
                                if let Some(last) = st.tool_history.last_mut() {
                                    *last = format!(
                                        "{} ({}ms)",
                                        action.summary, action.duration_ms
                                    );
                                }
                            }
                            self.traces.push_event(
                                &run_id,
                                TraceEvent::new(
                                    step,
                                    TraceEventKind::ToolResult,
                                    &action.summary,
                                    &action.output,
                                )
                                .with_duration(action.duration_ms),
                            );
                            recent_actions.push(format!(
                                "{}: {}",
                                action.summary,
                                action.output.chars().take(120).collect::<String>()
                            ));
                            total_actions_count += 1;
                            if recent_actions.len() > 10 {
                                recent_actions.remove(0);
                            }
                            last_action_report = action.output;
                            if let Some(ref s) = action.new_snapshot {
                                self.record_snapshot_visit(s);
                            }
                            last_snap = action.new_snapshot;
                            if self.hub.is_cancelled() || action.aborted_by_user {
                                final_summary = "Cancelled by user.".into();
                                break;
                            }
                            let mut redirected = has_trailing;
                            while let Ok(ev) = steer_rx.try_recv() {
                                if ev.is_user_intent() {
                                    if let Some(change) = agenda::route(&input, &ev) {
                                        transition = Some(change);
                                        continue 'planning;
                                    }
                                    self.apply_steer_event(
                                        &run_id,
                                        step,
                                        &ev,
                                        &mut input,
                                        &mut committed_prefix,
                                        &mut steer_notes,
                                    );
                                    redirected = true;
                                }
                            }
                            if redirected {
                                if last_snap.is_none() {
                                    last_snap = self
                                        .executor
                                        .uia
                                        .snapshot_foreground(90)
                                        .await
                                        .ok();
                                }
                                continue;
                            }
                            final_success = true;
                            final_summary = std::mem::take(&mut last_action_report);
                            if !pending.is_empty() {
                                transition = Some(Change::Finished);
                                continue;
                            }
                            self.traces.push_event(
                                &run_id,
                                TraceEvent::new(
                                    step,
                                    TraceEventKind::RunCompleted,
                                    "Done",
                                    &final_summary,
                                )
                                .with_duration(started.elapsed().as_millis() as u64),
                            );
                            break;
                        }
                        Err(e) => {
                            self.live_status.write().action_flash = None;
                            self.traces.push_event(
                                &run_id,
                                TraceEvent::new(
                                    step,
                                    TraceEventKind::Error,
                                    "Local action failed",
                                    e.to_string(),
                                ),
                            );
                            last_snap =
                                self.executor.uia.snapshot_foreground(90).await.ok();
                        }
                    }
                }
            }

            if last_snap.is_none() && pinned_hwnd.is_none() {
                last_snap = self.executor.uia.snapshot_foreground(90).await.ok();
            }

            // Route verified computer games before screenshot capture or provider startup.
            if input.is_final
                && pinned_hwnd.is_none()
                && crate::bot::requested(&input.text)
            {
                if bot_game.is_none() {
                    // The normal 90-node budget reserves 40 slots for inputs and controls,
                    // which can silently drop the newest moves even when Resign is visible.
                    if last_snap.as_ref().is_some_and(is_chess_snap) {
                        last_snap =
                            self.executor.uia.snapshot_foreground(240).await.ok();
                    }
                    if let Some(snap) = &last_snap {
                        bot_game =
                            crate::bot::Game::start(snap, &self.executor.uia).await;
                    }
                }
                if let Some(game) = bot_game.as_mut() {
                    if let Some(ref flag) = self.dom_watch_flag {
                        flag.store(false, std::sync::atomic::Ordering::SeqCst);
                    }
                    let begin = Instant::now();
                    let mv = game.next();
                    let label = mv
                        .map(|m| game.label(m))
                        .unwrap_or_else(|| "Awaiting opponent".into());
                    let args = serde_json::json!({"move":label, "ply":game.moves.len(), "search_ms":begin.elapsed().as_millis()});
                    self.live_status.write().begin_tool("computer_chess", &args);
                    self.set_status_text(format!("Computer chess · {label}"));
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(
                            step,
                            TraceEventKind::ToolCall,
                            format!("Local · {label}"),
                            "",
                        )
                        .with_tool("computer_chess", args),
                    );
                    let result = tokio::select! {
                        biased;
                        _ = self.hub.cancelled() => {
                            final_summary = "Cancelled by user.".into();
                            break;
                        }
                        Some(ev) = next_user_intent(steer_rx) => {
                            bot_game = None;
                            last_snap = None;
                            if let Some(ref flag) = self.dom_watch_flag {
                                flag.store(cfg.dom_event_steering, std::sync::atomic::Ordering::SeqCst);
                            }
                            transition = agenda::route(&input, &ev);
                            if transition.is_none() {
                                self.apply_steer_event(&run_id, step, &ev, &mut input, &mut committed_prefix, &mut steer_notes);
                            }
                            continue 'planning;
                        }
                        result = game.play(mv, &self.executor.uia, self.executor.cursor.as_ref().filter(|_| cfg.animate_cursor)) => result,
                    };
                    let elapsed = begin.elapsed().as_millis() as u64;
                    match result {
                        Ok((fresh, end)) => {
                            last_action_report = format!(
                                "Recorded {label}. Latest moves: {}",
                                game.moves[game.moves.len().saturating_sub(6)..]
                                    .join(" ")
                            );
                            self.traces.push_event(
                                &run_id,
                                TraceEvent::new(
                                    step,
                                    TraceEventKind::ToolResult,
                                    "Checked computer board",
                                    &last_action_report,
                                )
                                .with_duration(elapsed),
                            );
                            last_snap = Some(fresh);
                            if let Some(won) = end {
                                final_success = won;
                                final_summary = if won {
                                    format!("Checkmate verified after {label}.")
                                } else {
                                    "Game ended without a verified checkmate by our side.".into()
                                };
                                if won && !pending.is_empty() {
                                    transition = Some(Change::Finished);
                                    continue;
                                }
                                self.traces.push_event(
                                    &run_id,
                                    TraceEvent::new(
                                        step,
                                        if won {
                                            TraceEventKind::RunCompleted
                                        } else {
                                            TraceEventKind::Error
                                        },
                                        "Computer game ended",
                                        &final_summary,
                                    ),
                                );
                                break;
                            }
                            continue;
                        }
                        Err(e) => {
                            final_summary = e.to_string();
                            self.traces.push_event(
                                &run_id,
                                TraceEvent::new(
                                    step,
                                    TraceEventKind::Error,
                                    "Stopped computer game",
                                    &final_summary,
                                )
                                .with_duration(elapsed),
                            );
                            break;
                        }
                    }
                }
            } else {
                bot_game = None;
            }

            if !continuous_mode && progress.stalled(&input.text) {
                final_summary = "Stopped after three turns without progress. Check the active window or give a more specific instruction.".into();
                self.traces.push_event(
                    &run_id,
                    TraceEvent::new(
                        step,
                        TraceEventKind::Error,
                        "No progress",
                        &final_summary,
                    ),
                );
                break;
            }
            // Skydive-style hybrid vision-DOM:
            // - After a visual creation/drawing batch (`needs_visual_verify`), auto-capture a crisp
            //   400p verification frame so the model inspects its own artwork for seams/gaps/defects
            //   (coding-agent Build -> Verify -> Polish loop).
            // - Otherwise, auto-attach a blazing-fast 270p GDI StretchBlt frame (~15ms, ~12KB!)
            //   directly into this turn when the app is sparse-UIA (<= 8 interactive nodes, e.g.
            //   Blender/Paint/games), a browser/native visual canvas (Excalidraw, Figma, Miro,
            //   Tldraw, Canva), or a Turn-1 spatial drawing/annotation request.
            let mut auto_shot_note = String::new();
            let mut paper = None;
            if pending_images.is_empty()
                && needs_visual_verify
                && verify_passes < MAX_VISUAL_VERIFY_PASSES
            {
                self.live_status.write().activity = Activity::Verifying;
                verify_passes += 1;
                needs_visual_verify = false;
                if let Some(ref c) = self.executor.cursor {
                    c.hide();
                }
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                if let Some((img, note, detail)) =
                    capture_visual_verify_frame(verify_passes, MAX_VISUAL_VERIFY_PASSES)
                {
                    verification_frame = true;
                    auto_shot_note = format!("{}\n", note);
                    pending_images.push(img);
                    self.set_status_text(format!(
                        "Step {} · Visual verify ({}/{})",
                        step, verify_passes, MAX_VISUAL_VERIFY_PASSES
                    ));
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(
                            step,
                            TraceEventKind::StatusUpdate,
                            format!(
                                "Visual Verify (400p · {}/{})",
                                verify_passes, MAX_VISUAL_VERIFY_PASSES
                            ),
                            detail,
                        ),
                    );
                }
            }
            if pending_images.is_empty() {
                if let Some(ref snap) = last_snap {
                    let is_self =
                        snap.window.process_name.eq_ignore_ascii_case("anya.exe");
                    if !is_self && needs_canvas_vision(snap, &input.text, round) {
                        let is_paint_draw = snap
                            .window
                            .process_name
                            .eq_ignore_ascii_case("mspaint.exe")
                            && drawing_request(&input.text);
                        let is_chess = is_chess_snap(snap);
                        let res = if is_paint_draw || is_chess {
                            platen::ScreenResolution::P400
                        } else {
                            platen::ScreenResolution::P270
                        };
                        // On Chess.com / Lichess, crop directly to the 8x8 square board so pieces
                        // are 2x sharper at half the JPEG size (~12KB 360x360) for lightning-fast moves!
                        let scope = if is_chess {
                            chess_board_rect(snap)
                                .map(|br| platen::ScreenshotScope::Region {
                                    left: br.left,
                                    top: br.top,
                                    width: br.width(),
                                    height: br.height(),
                                })
                                .unwrap_or(platen::ScreenshotScope::Window)
                        } else {
                            platen::ScreenshotScope::Window
                        };
                        if let Ok(shot) = platen::capture_screenshot(res, scope, &[]) {
                            if is_paint_draw {
                                paper = shot.blank_paper();
                            }
                            auto_shot_note = format!(
                                "[AUTO-VISION {} FRAME ({}x{}, {}KB)]: Screen origin=({},{}), original size={}x{}. Convert image pixel (ix,iy) to screen coords: x = {} + ix*{}/{}, y = {} + iy*{}/{}.\n",
                                res.label(),
                                shot.img_width,
                                shot.img_height,
                                (shot.size_bytes + 512) / 1024,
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
                            );
                            pending_images.push(ChatImage {
                                mime_type: shot.mime_type,
                                base64_data: shot.base64_data,
                            });
                        }
                    }
                }
            }

            if let Some([l, t, r, b]) = paper {
                auto_shot_note.push_str(&format!("Blank Paint canvas: SCREEN pixels x={l}..{r}, y={t}..{b}. Center artwork at ({},{}). Leave a margin on all sides.\n", (l+r)/2, (t+b)/2));
            }
            if let Some(ref snap) = last_snap {
                if snap.window.process_name.eq_ignore_ascii_case("mspaint.exe") {
                    if let Some(palette) = paint_palette_hint(snap) {
                        auto_shot_note.push_str(&palette);
                    }
                }
                if let Some(chess_hint) = chess_board_hint(snap) {
                    auto_shot_note.push_str(&chess_hint);
                }
                if let Some(blender_hint) = blender_workspace_hint(snap) {
                    auto_shot_note.push_str(&blender_hint);
                }
                if let Some(excal_hint) = excalidraw_canvas_hint(snap) {
                    auto_shot_note.push_str(&excal_hint);
                }
            }

            // Build compact prompt for this step
            let mut turn_prompt = String::with_capacity(2048);
            if let Some(packet) = handoff_packet.take() {
                turn_prompt.push_str(&packet);
                turn_prompt.push('\n');
            }
            if round == 1 {
                turn_prompt.push_str(&format!("USER GOAL: {}\n", input.text));
            } else {
                turn_prompt.push_str(&format!("GOAL: {}\n", input.text));
                if !last_action_report.is_empty() {
                    turn_prompt
                        .push_str(&format!("LAST RESULT:\n{}\n", last_action_report));
                }
            }
            if pinned_hwnd.is_none() && (round == 1 || needs_session) {
                let mem_ctx = self.executor.memory.compact_prompt_context(1400);
                if !mem_ctx.is_empty() {
                    turn_prompt.push_str(&mem_ctx);
                }
            }
            if crate::local::location_query(&input.text).is_some() {
                turn_prompt.push_str("[LOCATE] Point out the requested file, control or text with annotate_screen. Use a visible UIA id, or inspect a screenshot and box the exact region if needed. Do not open or activate the target unless asked. If ambiguous, ask which one. Never claim to have highlighted an unseen target.\n");
            }
            if !pending.is_empty() {
                turn_prompt.push_str("[TASK STACK] Work only on the active goal. Earlier tasks are paused. Return done for this goal only and the runtime will resume them.\n");
            }
            if (round == 1 || needs_session) && switched_model.is_none() {
                // Promote any completed background pre-compaction even if rollover was triggered
                // by a task transition or cross-turn continuation!
                if needs_session {
                    if let Some(ready) = precompact_slot.write().take() {
                        compacted_memory = Some(ready);
                    }
                }
                let session_mem = format_session_memory_block(
                    compacted_memory.as_ref(),
                    &prior_history,
                    total_history_turns,
                    &recent_actions,
                    total_actions_count,
                    needs_session || continuous_mode,
                );
                if !session_mem.is_empty() {
                    turn_prompt.push_str(&session_mem);
                }
            }
            if let Some(prev) = continuation
                .filter(|prev| prev.success && input.extends(&prev.latest_input))
            {
                turn_prompt.push_str(&format!(
                    "Already executed during this sentence: {}. Continue from the current screen without repeating it.\n",
                    prev.summary
                ));
            }
            if !input.is_final {
                turn_prompt.push_str("[LIVE PARTIAL SPEECH — USER IS STILL SPEAKING MID-SENTENCE]: Infer ONLY clear, unambiguous prerequisite actions (open named app/URL, click named button, or draw on an active canvas). CRITICAL: NEVER type the user's spoken filler, narration, or meta-speech (e.g. 'You know what...', 'this is what I'm talking about', 'bro') into any search bar or text box! NEVER launch random apps or Google-search incomplete fragments! On a canvas (Paint/Excalidraw/Blender), batch tool select + color + draw together. Do NOT call done until speech finishes.\n");
            }
            if continuous_mode {
                turn_prompt.push_str("[CONTINUOUS MODE — RUN FOREVER UNTIL USER SAYS STOP]: Do NOT call done! Keep the conversation/task going continuously. After sending a message or completing a turn, call wait({\"ms\":15000,\"until_change\":true}) so CV passively watches for the next reply/update (0 wasted turns, instant cancel when user says 'stop'), then respond again.\n");
            }
            if !steer_notes.is_empty() {
                turn_prompt.push_str(&steer_notes.join("\n"));
                turn_prompt.push('\n');
            }
            if !recovery_note.is_empty() {
                if recovery_note.starts_with('[') {
                    turn_prompt.push_str(&recovery_note);
                    turn_prompt.push('\n');
                } else {
                    turn_prompt.push_str(&format!("[RECOVERY]: {}\n", recovery_note));
                }
                recovery_note.clear();
            }
            if !auto_shot_note.is_empty() {
                turn_prompt.push_str(&auto_shot_note);
            }
            if let Some(ref snap) = last_snap {
                turn_prompt.push_str("\nCURRENT SCREEN UIA DOM:\n");
                turn_prompt.push_str(&snap.to_compact_prompt(90));
            }
            turn_prompt.push_str("\nReply with ONE JSON object for the next action (or {\"done\":\"<verified summary>\"} only after the action actually succeeded):");

            {
                let mut st = self.live_status.write();
                // A canvas preview gives the planner context. Only a post-action check is verification.
                st.activity = if std::mem::take(&mut verification_frame) {
                    Activity::Verifying
                } else {
                    Activity::Thinking
                };
                st.action_flash = None;
                st.thinking_text = if st.activity == Activity::Verifying {
                    "Checking the result against your request…".into()
                } else {
                    format!("Planning the next step with {model_label}…")
                };
                st.status_text = format!("Step {step} · {:?}", st.activity);
            }

            let paint_plan = matches!(cfg.provider, plate::ProviderKind::Codex)
                && last_snap.as_ref().is_some_and(|s| {
                    s.window.process_name.eq_ignore_ascii_case("mspaint.exe")
                })
                && drawing_request(&input.text);
            let reviewing_paint =
                paint_plan && verify_passes > 0 && !pending_images.is_empty();
            if reviewing_paint {
                turn_prompt = format!(
                    "Review only. Goal: {}\nExecuted: {}\n{}\nReturn one JSON object. Do not repeat the drawing.",
                    input.text,
                    last_action_report,
                    auto_shot_note.lines().next().unwrap_or("")
                );
            }
            // Bump Codex from Low -> Medium ONLY on the initial Paint geometry planning turn so
            // spatial layout, proportions, closed vertices, and color fills look genuinely artistic
            // while every normal desktop/web/game turn stays lightning-fast at Low (~1.3s)!
            let turn_effort = if paint_plan
                && !reviewing_paint
                && cfg.reasoning_effort == plate::ReasoningEffort::Low
            {
                plate::ReasoningEffort::Medium
            } else {
                cfg.reasoning_effort
            };
            let native_form = cfg.provider == plate::ProviderKind::Antigravity
                && pending_images.is_empty()
                && last_snap.as_ref().is_some_and(|snap| {
                    let goal = input.text.to_ascii_lowercase();
                    !snap.nodes.iter().any(|n| n.role == "doc")
                        && snap.nodes.iter().any(|n| {
                            matches!(n.role.as_str(), "edit" | "chk" | "combo")
                        })
                        && ["type ", "click ", "toggle ", "select "]
                            .iter()
                            .any(|v| goal.contains(v))
                        && ![
                            "open ", "launch ", "switch ", "draw ", "paste ", "file ",
                            "search ",
                        ]
                        .iter()
                        .any(|v| goal.contains(v))
                });
            let mut req = TurnRequest {
                system_prompt: if cfg.provider == plate::ProviderKind::OpenAiByok
                    && !cfg.api().openai_vision
                {
                    crate::prompt::TEXT_DESKTOP
                } else if native_form {
                    crate::prompt::CONTROLS
                } else if reviewing_paint {
                    crate::prompt::PAINT_REVIEW
                } else if paint_plan {
                    crate::prompt::PAINT_PLAN
                } else {
                    SYSTEM_PROMPT
                }
                .to_string(),
                prompt: turn_prompt,
                images: std::mem::take(&mut pending_images),
                model: cfg.model.clone(),
                effort: turn_effort,
                new_session: needs_session,
            };

            if cfg.provider == plate::ProviderKind::OpenAiByok
                && !cfg.api().openai_vision
            {
                req.system_prompt.push_str("\nTEXT MODEL MODE: No image input is available. Read the accessibility tree, element IDs and bounds, and locally extracted OCR text. Prefer element IDs for actions. OCR boxes use normalized top-left coordinates within the captured image, not absolute screen coordinates. Map them using the supplied screenshot region and scale before clicking. Do not claim to see images or assess artwork. If a task requires visual interpretation beyond text, explain that a vision model is needed. Never repeatedly request screenshots to inspect graphics.\n");
                #[cfg(target_os = "macos")]
                {
                    use base64::Engine;
                    for (index, image) in req.images.iter().enumerate() {
                        if let Ok(bytes) = base64::engine::general_purpose::STANDARD
                            .decode(&image.base64_data)
                        {
                            match platen::bridge::image_text(&bytes) {
                                Ok(lines)=>req.prompt.push_str(&format!("\nLOCAL OCR for captured image {} (boxes normalized x,y,width,height): {}\n",index+1,lines)),
                                Err(_)=>req.prompt.push_str("\nLocal OCR could not read this captured image. Use accessibility text and bounds.\n"),
                            }
                        }
                    }
                }
                req.images.clear();
            }
            if cfg.provider == plate::ProviderKind::OpenAiByok
                && cfg.api().openai_preset == "ollama"
                && cfg.model.to_ascii_lowercase().starts_with("qwen3:")
            {
                req.system_prompt.push_str("\n/no_think");
            }
            needs_session = false;
            used_provider = true;
            provider_turns_in_session += 1;
            let (delta_tx, mut delta_rx) = mpsc::unbounded_channel::<TurnDelta>();
            let status_arc = Arc::clone(&self.live_status);
            let stream_watcher = tokio::spawn(async move {
                let mut json = String::new();
                while let Some(d) = delta_rx.recv().await {
                    if let TurnDelta::Text(t) = d {
                        if json.len() > 4096 {
                            continue;
                        }
                        json.push_str(&t);
                        if let Some(plan) = public_plan(&json) {
                            status_arc.write().thinking_text = plan;
                            break;
                        }
                    }
                }
            });

            // Race model turn against live user-steer interrupt or cancel!
            let turn_started_final = input.is_final;
            let turn_started_words = input.word_count;
            let turn_future =
                providers.send_turn(&cfg.provider, cfg.api(), &req, Some(delta_tx));
            tokio::pin!(turn_future);

            let mut interrupted_by_steer: Option<SteerEvent> = None;
            let mut restarted_for_steer = false;
            let mut dom_changed_mid_turn = false;
            let provider_started = Instant::now();
            let slow_turn = tokio::time::sleep(std::time::Duration::from_secs(5));
            tokio::pin!(slow_turn);
            let mut slow_shown = false;
            let turn_res = loop {
                if self.hub.is_cancelled() {
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_millis(800),
                        providers.cancel_inflight(&cfg.provider),
                    )
                    .await;
                    break None;
                }
                tokio::select! {
                    biased;
                    _ = self.hub.cancelled() => {
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_millis(800),
                            providers.cancel_inflight(&cfg.provider),
                        )
                        .await;
                        break None;
                    }
                    res = &mut turn_future => break Some(res),
                    _ = &mut slow_turn, if !slow_shown => {
                        slow_shown = true;
                        let mut status = self.live_status.write();
                        status.status_text = format!("Waiting for {model_label} · over 6 seconds");
                        status.thinking_text = status.status_text.clone();
                    }
                    ev_res = steer_rx.recv() => {
                        if self.hub.is_cancelled() {
                            let _ = tokio::time::timeout(
                                std::time::Duration::from_millis(800),
                                providers.cancel_inflight(&cfg.provider),
                            )
                            .await;
                            break None;
                        }
                        if let Ok(ev) = ev_res {
                            if ev.is_user_intent() {
                                let correction = is_explicit_correction(&ev.text);
                                let same_session = ev.session.is_some() && ev.session == input.session;
                                if let Some(change) = agenda::route(&input, &ev) {
                                    transition = Some(change);
                                    let _ = tokio::time::timeout(std::time::Duration::from_millis(800),
                                        providers.cancel_inflight(&cfg.provider)).await;
                                    break None;
                                }
                                self.apply_steer_event(&run_id, step, &ev, &mut input, &mut committed_prefix, &mut steer_notes);
                                interrupted_by_steer = Some(input.clone());
                                let obsolete_tiny_partial = !turn_started_final
                                    && turn_started_words <= 5
                                    && ev.is_final
                                    && input.word_count >= turn_started_words + 4;
                                // If the updated utterance now matches an instant <20ms local fast-path
                                // (e.g. "But can you open LinkedIn" / "Cool so can you go to chess.com")
                                // before Turn 1 has executed anything, preempt the slow LLM call immediately!
                                let preempt_for_local = last_action_report.is_empty()
                                    && pinned_hwnd.is_none()
                                    && crate::local::early_launch(&input, Some(&self.executor.apps)).is_some();
                                if correction || obsolete_tiny_partial || preempt_for_local || (!ev.extends(&input) && !same_session) {
                                    // Explicit reversal/correction, local fast-path preemption, or tiny <6w
                                    // partial superseded by full utterance: cancel obsolete turn immediately!
                                    let _ = tokio::time::timeout(
                                        std::time::Duration::from_millis(800),
                                        providers.cancel_inflight(&cfg.provider),
                                    )
                                    .await;
                                    restarted_for_steer = true;
                                    break None;
                                }
                                // Continuous speech or multi-clause follow-up in the same mic session:
                                // let the current plan finish and execute progressive steps immediately!
                                continue;
                            } else if ev.source == SteerSource::DomChange {
                                dom_changed_mid_turn = true;
                                self.traces.push_event(
                                    &run_id,
                                    TraceEvent::new(step, TraceEventKind::DomChangeSteer, "DOM Changed (mid-turn)", &ev.text),
                                );
                            }
                        }
                    }
                }
            };
            stream_watcher.abort();
            if transition.is_some() {
                continue;
            }

            if restarted_for_steer && !self.hub.is_cancelled() {
                if let Some(st_ev) = interrupted_by_steer.take() {
                    recovery_note = format!(
                        "User updated goal mid-flight to: \"{}\". Act immediately on this updated goal.",
                        st_ev.text
                    );
                }
                continue;
            }

            if self.hub.is_cancelled() {
                final_summary = "Cancelled by user.".into();
                self.traces.push_event(
                    &run_id,
                    TraceEvent::new(
                        step,
                        TraceEventKind::RunCancelled,
                        "Run Cancelled",
                        &final_summary,
                    ),
                );
                break;
            }

            let resp = match turn_res {
                Some(Ok(mut r)) => {
                    r.elapsed_ms = provider_started.elapsed().as_millis() as u64;
                    r
                }
                Some(Err(e)) => {
                    let error = format!("{e:#}");
                    let limit = provider_limit(&error, cfg.provider.display_name());
                    provider_blocked = limit.is_some();
                    let msg =
                        limit.unwrap_or_else(|| model_error(&error, &model_label));
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(
                            step,
                            TraceEventKind::Error,
                            "Provider Error",
                            &msg,
                        )
                        .with_duration(provider_started.elapsed().as_millis() as u64),
                    );
                    final_summary = msg;
                    break;
                }
                None => break,
            };

            if !resp.thoughts.trim().is_empty() {
                self.traces.push_event(
                    &run_id,
                    TraceEvent::new(
                        step,
                        TraceEventKind::ModelThought,
                        format!("Model Reasoning ({}ms)", resp.elapsed_ms),
                        resp.thoughts.trim(),
                    )
                    .with_duration(resp.elapsed_ms),
                );
            }

            let decision = match extract_decision(&resp.raw_text) {
                Ok(d) => {
                    model_ready = true;
                    parse_failures = 0;
                    d
                }
                Err(e) => {
                    // ACP can return a quota warning as a successful text completion.
                    if let Some(msg) =
                        provider_limit(&resp.raw_text, cfg.provider.display_name())
                    {
                        provider_blocked = true;
                        self.traces.push_event(
                            &run_id,
                            TraceEvent::new(
                                step,
                                TraceEventKind::Error,
                                "Provider limit",
                                &msg,
                            )
                            .with_duration(resp.elapsed_ms),
                        );
                        final_summary = msg;
                        break;
                    }
                    parse_failures += 1;
                    if parse_failures >= 2 {
                        final_summary = format!(
                            "{} returned two unreadable plans. Try again or switch models.",
                            cfg.provider.display_name()
                        );
                        self.traces.push_event(
                            &run_id,
                            TraceEvent::new(
                                step,
                                TraceEventKind::Error,
                                "Invalid model response",
                                &final_summary,
                            )
                            .with_duration(resp.elapsed_ms),
                        );
                        break;
                    }
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(
                            step,
                            TraceEventKind::Error,
                            "Parse Recovery",
                            format!("{e}\nRaw output:\n{}", resp.raw_text),
                        )
                        .with_duration(resp.elapsed_ms),
                    );
                    recovery_note =
                        "Your last response was not valid JSON. Reply ONLY with {\"tool\":\"...\",\"args\":{...}} or {\"done\":\"...\"}."
                            .into();
                    continue;
                }
            };

            // A CLI may mistake the absence of an in-process canvas for a missing
            // renderer. Recover once, without repeating any already executed action.
            if paint_plan
                && verify_passes == 0
                && !reminded_renderer
                && matches!(&decision, AgentDecision::Done { summary, .. } if missing_draw_tool(summary))
            {
                reminded_renderer = true;
                recovery_note = "Return JSON coordinates for the external Rust renderer. The renderer accepts draw_strokes directly. No local tool invocation is needed.".into();
                self.traces.push_event(
                    &run_id,
                    TraceEvent::new(
                        step,
                        TraceEventKind::StatusUpdate,
                        "Requesting drawing geometry",
                        &recovery_note,
                    ),
                );
                continue;
            }
            match decision {
                AgentDecision::Done { thought, summary } => {
                    if let Some(th) = thought {
                        self.traces.push_event(
                            &run_id,
                            TraceEvent::new(
                                step,
                                TraceEventKind::ModelThought,
                                "Plan Thought",
                                th,
                            ),
                        );
                    }
                    // Reject empty/ellipsis placeholder done responses (e.g. model echoing "...")
                    // so they NEVER pollute session history or skip requested actions!
                    if is_placeholder_done(&summary) {
                        self.traces.push_event(
                            &run_id,
                            TraceEvent::new(
                                step,
                                TraceEventKind::StatusUpdate,
                                "Rejected placeholder done",
                                format!(
                                    "Raw: {}",
                                    resp.raw_text.chars().take(240).collect::<String>()
                                ),
                            ),
                        );
                        recovery_note = format!(
                            "Invalid placeholder summary '{}'. You MUST execute the remaining tool actions for goal \"{}\" (e.g. snippet, switch_tab, click, type_text) and only return a real verified summary once ALL parts of the goal are finished.",
                            summary.trim(),
                            input.text
                        );
                        continue;
                    }
                    // Reject premature "checkmate/won" claims on Chess.com/Lichess when the live
                    // DOM still shows an active game (no Rematch / Checkmate / Game Over popup)!
                    if !is_clarification_or_incomplete(&summary)
                        && last_snap.as_ref().is_some_and(|s| {
                            should_reject_premature_chess_done(s, &input.text)
                        })
                    {
                        self.traces.push_event(
                            &run_id,
                            TraceEvent::new(
                                step,
                                TraceEventKind::StatusUpdate,
                                "Rejected premature chess done",
                                &summary,
                            ),
                        );
                        recovery_note = "[GAME NOT OVER]: The Chess game is STILL ACTIVE (no Rematch / Checkmate / Game Over popup in DOM yet)! Do NOT claim checkmate early — inspect the live board image & move list and play your next move IMMEDIATELY!".into();
                        continue;
                    }
                    // If a new user voice/text steer arrived during this turn, don't finish early!
                    if let Some(st_ev) = interrupted_by_steer.take() {
                        recovery_note = format!(
                            "User just added more instruction mid-flight: \"{}\". Continue fulfilling the updated goal.",
                            st_ev.text
                        );
                        continue;
                    }
                    // If the user is STILL mid-sentence (!is_final), wait briefly for the rest of
                    // their sentence before concluding so mid-sentence execution never cuts off!
                    if !input.is_final {
                        if let Ok(Ok(ev)) = tokio::time::timeout(
                            std::time::Duration::from_millis(900),
                            steer_rx.recv(),
                        )
                        .await
                        {
                            if ev.is_user_intent() {
                                if let Some(change) = agenda::route(&input, &ev) {
                                    transition = Some(change);
                                    continue 'planning;
                                }
                                self.apply_steer_event(
                                    &run_id,
                                    step,
                                    &ev,
                                    &mut input,
                                    &mut committed_prefix,
                                    &mut steer_notes,
                                );
                                recovery_note = format!(
                                    "User finished speaking: \"{}\". Continue fulfilling the full goal.",
                                    input.text
                                );
                                continue;
                            }
                        }
                    }
                    // In continuous "until I say stop" mode, keep monitoring passively instead of
                    // ending early (unless the model genuinely needs clarification from the user!).
                    if continuous_mode
                        && !self.hub.is_cancelled()
                        && !is_clarification_or_incomplete(&summary)
                    {
                        self.traces.push_event(
                            &run_id,
                            TraceEvent::new(
                                step,
                                TraceEventKind::StatusUpdate,
                                "Continuous mode active · watching for next reply",
                                &summary,
                            ),
                        );
                        {
                            let mut st = self.live_status.write();
                            st.publish_reply(&summary);
                            st.begin_tool("watch_dom", &serde_json::Value::Null);
                        }
                        let args =
                            serde_json::json!({"ms": 15000, "until_change": true});
                        let watched = tokio::select! {
                            biased;
                            _ = self.hub.cancelled() => continue,
                            Some(ev) = next_user_intent(steer_rx) => {
                                transition = agenda::route(&input, &ev);
                                if transition.is_none() {
                                    self.apply_steer_event(&run_id, step, &ev, &mut input, &mut committed_prefix, &mut steer_notes);
                                }
                                continue;
                            }
                            result = self.executor.execute_observed("wait", &args, last_snap.as_ref(), &cfg,
                                true, Some(self.hub.clone())) => result,
                        };
                        if let Ok(exec) = watched {
                            last_action_report = exec.output;
                            if let Some(s) = exec.new_snapshot {
                                last_snap = Some(s);
                            }
                            if exec.aborted_by_user || self.hub.is_cancelled() {
                                final_summary = "Stopped by user.".into();
                                break;
                            }
                        }
                        recovery_note = "Continuous mode is still active until the user says stop. Check the latest messages/screen and continue replying or call wait({\"ms\":15000,\"until_change\":true}) if still waiting.".into();
                        continue;
                    }
                    if needs_visual_verify
                        && verify_passes < MAX_VISUAL_VERIFY_PASSES
                        && !self.hub.is_cancelled()
                        && !is_clarification_or_incomplete(&summary)
                    {
                        self.live_status.write().activity = Activity::Verifying;
                        verify_passes += 1;
                        needs_visual_verify = false;
                        if let Some(ref c) = self.executor.cursor {
                            c.hide();
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                        if let Some((img, note, detail)) = capture_visual_verify_frame(
                            verify_passes,
                            MAX_VISUAL_VERIFY_PASSES,
                        ) {
                            pending_images.clear();
                            pending_images.push(img);
                            verification_frame = true;
                            recovery_note = note;
                            self.set_status_text(format!(
                                "Step {} · Visual verify ({}/{})",
                                step, verify_passes, MAX_VISUAL_VERIFY_PASSES
                            ));
                            self.traces.push_event(
                                &run_id,
                                TraceEvent::new(
                                    step,
                                    TraceEventKind::StatusUpdate,
                                    format!(
                                        "Visual Verify (400p · {}/{})",
                                        verify_passes, MAX_VISUAL_VERIFY_PASSES
                                    ),
                                    detail,
                                ),
                            );
                            continue;
                        }
                    }
                    final_success = !is_clarification_or_incomplete(&summary);
                    final_summary = summary;
                    if final_success && !pending.is_empty() {
                        transition = Some(Change::Finished);
                        continue;
                    }
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(
                            step,
                            if final_success {
                                TraceEventKind::RunCompleted
                            } else {
                                TraceEventKind::StatusUpdate
                            },
                            if final_success { "Done" } else { "Needs Input" },
                            &final_summary,
                        )
                        .with_duration(started.elapsed().as_millis() as u64),
                    );
                    break;
                }

                AgentDecision::Steps { thought, steps } => {
                    if reviewing_paint {
                        let small_stroke_fix = steps.len() == 1
                            && steps[0].tool == "draw_strokes"
                            && crate::executor::parse_draw_strokes_args(&steps[0].args)
                                .is_ok_and(|lines| {
                                    lines.len() <= 5
                                        && lines.iter().map(Vec::len).sum::<usize>()
                                            <= 48
                                });
                        let fill_color_fix = !steps.is_empty()
                            && steps.len() <= 24
                            && steps
                                .iter()
                                .all(|s| matches!(s.tool.as_str(), "click" | "done"));
                        if (!small_stroke_fix && !fill_color_fix)
                            || verify_passes >= MAX_VISUAL_VERIFY_PASSES
                        {
                            final_summary = "Drawing made. Verification requested another redraw, so I stopped to preserve the canvas.".into();
                            self.traces.push_event(
                                &run_id,
                                TraceEvent::new(
                                    step,
                                    TraceEventKind::Error,
                                    "Prevented repeated drawing",
                                    &final_summary,
                                ),
                            );
                            break;
                        }
                    }
                    if let Some(th) = thought {
                        self.live_status.write().thinking_text = th.clone();
                        self.traces.push_event(
                            &run_id,
                            TraceEvent::new(
                                step,
                                TraceEventKind::ModelThought,
                                "Plan Thought",
                                th,
                            )
                            .with_duration(resp.elapsed_ms),
                        );
                    }

                    let mut batch_reports = Vec::new();
                    let mut aborted = false;

                    // Pre-resolve IDs against the snapshot this batch was planned on so mid-batch
                    // DOM insertions (like Calculator's Expression label) never cause ID shifts!
                    // Execute the ENTIRE planned step sequence through to completion without any
                    // arbitrary step cap (like a coding agent completing the full edit, then verifying once).
                    let pre_batch_snap = last_snap.clone();
                    let batch_steps = if pre_batch_snap
                        .as_ref()
                        .and_then(excalidraw_canvas_hint)
                        .is_some()
                        && !steps.iter().any(|s| {
                            matches!(
                                s.tool.as_str(),
                                "switch_tab" | "open_url" | "focus_window" | "open_app"
                            )
                        }) {
                        crate::shapes::native(steps, &input.text)
                    } else {
                        steps
                    };
                    let batch_len = batch_steps.len();
                    // Don't transform outlines independently of subsequent bucket fills.
                    if batch_steps
                        .iter()
                        .skip_while(|s| s.tool != "draw_strokes")
                        .skip(1)
                        .any(|s| {
                            matches!(s.tool.as_str(), "click" | "drag" | "draw_strokes")
                        })
                    {
                        paper = None;
                    }
                    let in_static_canvas = pre_batch_snap
                        .as_ref()
                        .is_some_and(|s| is_canvas_app_snap(s));
                    let in_chess_game =
                        pre_batch_snap.as_ref().is_some_and(is_chess_snap);
                    let batch_needs_verify = !in_chess_game
                        && is_visual_creation_batch(
                            &batch_steps,
                            in_static_canvas,
                            &input.text,
                        )
                        && verify_passes < MAX_VISUAL_VERIFY_PASSES;
                    let step_needs_observe: Vec<bool> = (0..batch_len)
                        .map(|i| {
                            if i + 1 == batch_len {
                                true
                            } else {
                                let next = &batch_steps[i + 1];
                                if next.tool == "done" && input.is_final {
                                    // Batch terminates immediately on the next step — never waste
                                    // 450–1950ms on a CV + UIA snapshot that gets discarded!
                                    return false;
                                }
                                let curr_is_plain_sleep = batch_steps[i].tool == "wait"
                                    && !crate::executor::has_semantic_dom_watch(
                                        &batch_steps[i].args,
                                    )
                                    && !batch_steps[i]
                                        .args
                                        .get("until_change")
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false);
                                let curr_navigates = !curr_is_plain_sleep
                                    && matches!(
                                        batch_steps[i].tool.as_str(),
                                        "open_url"
                                            | "switch_tab"
                                            | "open_app"
                                            | "open_path"
                                            | "window_control"
                                            | "focus_window"
                                            | "wait"
                                            | "watch_dom"
                                            | "inspect"
                                    );
                                // Inside Paint/Excalidraw/Figma/Blender, toolbar buttons stay fixed
                                // across clicks/draws — execute the entire drawing + fill batch in
                                // ONE fluid sweep and observe/verify ONCE at the end!
                                if in_static_canvas
                                    && !curr_navigates
                                    && !matches!(
                                        next.tool.as_str(),
                                        "screenshot" | "snippet"
                                    )
                                {
                                    return false;
                                }
                                let next_needs_dom = next.args.get("id").is_some()
                                    || next.args.get("one_of").is_some()
                                    || next.args.get("name").is_some()
                                    || matches!(
                                        next.tool.as_str(),
                                        "screenshot" | "snippet"
                                    );
                                next_needs_dom || curr_navigates
                            }
                        })
                        .collect();

                    // Pause background DOM event snapshots while tools execute so they NEVER queue
                    // ahead of `uia.invoke`/`uia.focus`/`snapshot_foreground` on Chromium's STA thread!
                    if let Some(ref flag) = self.dom_watch_flag {
                        flag.store(false, std::sync::atomic::Ordering::SeqCst);
                    }
                    // Do NOT wrap the whole batch in BatchCursorScope: each atomic click (<2ms),
                    // scroll (<0.1ms), and Blender hotkey (~25ms) saves & restores the user's
                    // physical cursor immediately so the user keeps full independent cursor control!
                    for (idx, mut planned) in batch_steps.into_iter().enumerate() {
                        let mut hard_redirect = false;
                        while let Ok(ev) = steer_rx.try_recv() {
                            if ev.is_user_intent() {
                                if is_explicit_correction(&ev.text) {
                                    hard_redirect = true;
                                }
                                if let Some(change) = agenda::route(&input, &ev) {
                                    transition = Some(change);
                                    continue 'planning;
                                }
                                self.apply_steer_event(
                                    &run_id,
                                    step,
                                    &ev,
                                    &mut input,
                                    &mut committed_prefix,
                                    &mut steer_notes,
                                );
                                interrupted_by_steer = Some(input.clone());
                            }
                        }
                        if hard_redirect {
                            break;
                        }
                        if interrupted_by_steer.is_some() || !input.is_final {
                            // Execute EVERY real tool mid-sentence (click, screenshot, window_control,
                            // open_url, open_app, hotkey, type_text, scroll, memory_*) right away!
                            // Only defer `done` until the user finishes speaking, and replace pointless
                            // mid-speech `wait` with a snappy 140ms chunk check!
                            if planned.tool == "done" {
                                recovery_note = format!(
                                    "The user is still speaking. Cumulative goal so far: \"{}\". Do NOT call done yet; act on the latest chunk or continue.",
                                    input.text
                                );
                                break;
                            }
                            if planned.tool == "wait" {
                                if let Ok(Ok(ev)) = tokio::time::timeout(
