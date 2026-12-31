#[cfg(target_os = "macos")]
#[path = "shell/mac_app.rs"]
mod panel;

#[cfg(windows)]
#[path = "shell/mark.rs"]
mod art;
#[cfg(windows)]
#[path = "shell/folio.rs"]
mod companion;
#[cfg(windows)]
#[path = "make_ready/conduits.rs"]
mod dependencies;
#[cfg(windows)]
#[path = "make_ready/ink_pack.rs"]
mod install;
#[cfg(windows)]
#[path = "shell/slug.rs"]
mod notch;
#[cfg(windows)]
#[path = "make_ready/imprint.rs"]
mod package;
#[cfg(windows)]
#[path = "make_ready/edition.rs"]
mod updates;

#[cfg(windows)]
use std::sync::Arc;
#[cfg(windows)]
use std::sync::atomic::AtomicBool;
use std::{path::Path, time::Duration};

use anyhow::Result;
use clap::{Parser, Subcommand};
use fountain::{ProviderEngine, probe_all_providers};
use ink::TranscribeEngine;
#[cfg(windows)]
use ink::VoiceEngine;
#[cfg(windows)]
use parking_lot::RwLock;
use plate::{
    AppConfig, ProviderKind, ReasoningEffort, SteerEvent, SteeringHub, TraceStore,
};
use platen::{
    AppCatalog, CursorAnimator,
    index::{UiaEngine, UiaEventWatcher},
};
use press::{AgentHarness, ToolExecutor};
#[cfg(windows)]
use press::{
    TestMode, run_sandbox_deterministic_tests, run_sandbox_window_process,
    run_test_case,
};

#[derive(Parser)]
#[command(
    name = "anya",
    version,
    about = "Desktop assistant with voice and text controls"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Launch Floating HUD + Full Companion Observability App (default)
    Gui,
    /// Run a live Windows task and print the full observability trace + timings
    Run {
        goal: String,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        effort: Option<String>,
        #[arg(long)]
        no_cursor: bool,
        /// Simulate a mid-flight 3-word voice steer after N milliseconds
        #[arg(long)]
        steer_after: Option<String>,
        #[arg(long, default_value_t = 1200)]
        steer_delay_ms: u64,
        #[arg(long)]
        trace_out: Option<String>,
    },
    /// Inspect foreground window UIA DOM + estimated token count
    UiaDump {
        #[arg(long, default_value_t = 60)]
        max_nodes: usize,
    },
    /// Probe all BYOS subscription CLIs and models
    Providers {
        #[arg(long)]
        discover: bool,
    },
    /// Verify local streaming STT (`transcribe.dll` + Moonshine Medium / Nemotron GGUF, optional --wav real speech test)
    TestStt {
        #[arg(long)]
        wav: Option<String>,
        #[arg(long)]
        model: Option<String>,
    },
    #[cfg(target_os = "macos")]
    CheckDesktop,
    /// Probe the default microphone + 16 kHz resampler + VAD levels
    TestMic {
        #[arg(long, default_value_t = 1500)]
        ms: u64,
    },
    /// Run built-in Sandbox & Live Computer benchmark suite
    #[cfg(windows)]
    TestSuite {
        #[arg(long, default_value = "sandbox")]
        mode: String,
        #[arg(long)]
        model: Option<String>,
    },
    /// Internal: run the out-of-process Win32 accessible sandbox target window
    #[cfg(windows)]
    SandboxWindow {
        #[arg(long)]
        state_file: String,
    },
    /// Render the Rune UI headlessly to a PNG screenshot for visual inspection
    #[cfg(windows)]
    Snap {
        #[arg(long, default_value = "anya-ui.png")]
        out: String,
        #[arg(long, default_value = "timeline")]
        tab: String,
    },
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(
                |_| "info,winit=warn,eframe=warn,egui_glow=warn".into(),
            ),
        )
        .init();

    // Ensure DPI awareness on Windows so UIA rects, BitBlt screenshots, and cursor overlay align 1:1!
    #[cfg(windows)]
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }

    let cli = Cli::parse();
    #[cfg(windows)]
    if matches!(&cli.command, None | Some(Commands::Gui)) {
        // Explorer creates a private console for console-subsystem executables.
        // Keep CLI output and any terminal the user actually launched from.
        use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
        unsafe {
            if GetConsoleProcessList(&mut [0; 2]) == 1 {
                let _ = FreeConsole();
            }
        }
    }
    #[cfg(windows)]
    if cli.command.is_none() {
        let path = std::env::current_exe()?;
        if package::is_setup(&path) {
            let result = package::setup(&path, true);
            if let Err(e) = &result {
                package::report_error(e);
            }
            return result;
        }
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    match cli.command.unwrap_or(Commands::Gui) {
        #[cfg(windows)]
        Commands::Gui => run_gui(rt),
        #[cfg(target_os = "macos")]
        Commands::Gui => panel::run_gui(rt),
        #[cfg(target_os = "macos")]
        Commands::CheckDesktop => {
            let (accessibility, screen_recording) = platen::bridge::permissions();
            let tagged = platen::bridge::event_mark_fixture();
            println!(
                "Accessibility: {accessibility}\nScreen Recording: {screen_recording}\nQuartz event tag: {tagged}"
            );
            anyhow::ensure!(tagged, "Quartz did not retain the event tag");
            Ok(())
        }
        Commands::Run {
            goal,
            provider,
            model,
            effort,
            no_cursor,
            steer_after,
            steer_delay_ms,
            trace_out,
        } => rt.block_on(run_cli_task(
            goal,
            provider,
            model,
            effort,
            no_cursor,
            steer_after,
            steer_delay_ms,
            trace_out,
        )),
        Commands::UiaDump { max_nodes } => rt.block_on(run_uia_dump(max_nodes)),
        Commands::Providers { discover } => rt.block_on(run_providers_probe(discover)),
        Commands::TestStt { wav, model } => run_test_stt(wav, model),
        Commands::TestMic { ms } => {
            println!("{}", ink::probe_microphone(ms)?);
            Ok(())
        }
        #[cfg(windows)]
        Commands::TestSuite { mode, model } => rt.block_on(run_test_suite(mode, model)),
        #[cfg(windows)]
        Commands::SandboxWindow { state_file } => {
            run_sandbox_window_process(Path::new(&state_file))
        }
        #[cfg(windows)]
        Commands::Snap { out, tab } => {
            if tab == "notch" {
                return notch::preview(&out);
            }
            if tab == "annotations" {
                return platen::annotate::preview(&out);
            }
            let t = match tab.to_ascii_lowercase().as_str() {
                "models" => companion::ActiveTab::Models,
                "tests" => companion::ActiveTab::Tests,
                _ => companion::ActiveTab::Timeline,
            };
            companion::render_headless_snap(&out, t, &tab)?;
            println!("Rendered Rune UI snapshot to {}", out);
            Ok(())
        }
    }
}

#[cfg(windows)]
fn run_gui(rt: tokio::runtime::Runtime) -> Result<()> {
    let cfg = Arc::new(RwLock::new(AppConfig::load()));
    let hub = SteeringHub::new();
    let traces = TraceStore::new();
    let uia = UiaEngine::start()?;
    let apps = AppCatalog::new_indexed();
    let cursor =
        CursorAnimator::start(hub.clone(), cfg.read().human_override_enabled).ok();
    let providers = ProviderEngine::new();
    let watcher = UiaEventWatcher::start(
        uia.clone(),
        hub.clone(),
        cfg.read().dom_debounce_ms,
        rt.handle().clone(),
    )
    .ok();
    let executor = ToolExecutor::new(uia, cursor, apps);
    let mut harness =
        AgentHarness::new(providers.clone(), executor, traces, hub.clone());
    if let Some(ref w) = watcher {
        harness = harness.with_dom_watch_flag(w.active_flag());
    }

    let voice = VoiceEngine::start(cfg.read().voice.clone(), hub.clone());

    // Pre-warm active ACP provider + standby configured session in background for 0ms first-turn setup!
    let warm_cfg = cfg.read().clone();
    let providers_warm = providers.for_account(warm_cfg.account_id(&warm_cfg.provider));
    rt.spawn(async move {
        if let Err(e) = providers_warm
            .warm_up_session(
                warm_cfg.provider.clone(),
                &warm_cfg.model,
                warm_cfg.reasoning_effort,
                press::SYSTEM_PROMPT,
            )
            .await
        {
            tracing::warn!(
                "Background warm-up for {:?} skipped: {e:#}",
                warm_cfg.provider
            );
        } else {
            tracing::info!(
                "Persistent warm session ready for {:?} ({})",
                warm_cfg.provider,
                warm_cfg.model
            );
        }
    });

    // One receiver owns both dispatch and steering. Always stay in ONE single continuous session
    // across mute/unmute, Stop/Cancel, >90s idle gaps, or model switches so context is NEVER lost
    // and Recent never splits one session into multiple chats (unless user clicks "New").
    let mut events = hub.subscribe();
    let runner = harness.clone();
    let settings = Arc::clone(&cfg);
    let new_session_signal = Arc::new(AtomicBool::new(false));
    let new_session_bg = Arc::clone(&new_session_signal);
    rt.spawn(async move {
        let mut active_session: Option<press::AgentRunOutcome> = None;
        loop {
            let ev = match events.recv().await {
                Ok(ev) if ev.is_user_intent() => ev,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                _ => continue,
            };
            if runner.status().running {
                continue;
            }
            if new_session_bg.swap(false, std::sync::atomic::Ordering::SeqCst) {
                active_session = None;
            }
            notch::wake();
            let config = settings.read().clone();
            match runner
                .run_with_events(ev, config, None, active_session.as_ref(), &mut events)
                .await
            {
                Ok(outcome) => {
                    active_session = Some(outcome);
                    notch::wake();
                }
                Err(e) => {
                    runner.set_status_text(format!("Error: {e:#}"));
                    notch::wake();
                }
            }
        }
    });

    let open_companion = Arc::new(AtomicBool::new(false));
    let notch_shared = Arc::new(notch::NotchShared {
        harness: harness.clone(),
        voice: voice.clone(),
        hub: hub.clone(),
        config: Arc::clone(&cfg),
        open_companion: Arc::clone(&open_companion),
    });
    notch::spawn_dynamic_notch(notch_shared)?;

    let deps = Arc::new(companion::AppDeps {
        harness,
        voice: voice.clone(),
        hub,
        config: cfg,
        runtime: rt.handle().clone(),
        open_companion_signal: open_companion,
        new_session_signal,
    });

    companion::run_rune_companion(deps);

    notch::release_shortcut();
    voice.shutdown();
    rt.block_on(providers.shutdown_all());
    let result = updates::finish();
    if let Err(e) = &result {
        package::report_error(e);
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_cli_task(
    goal: String,
    provider: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    no_cursor: bool,
    steer_after: Option<String>,
    steer_delay_ms: u64,
    trace_out: Option<String>,
) -> Result<()> {
    let mut cfg = AppConfig::load();
    if let Some(p) = provider.and_then(|s| ProviderKind::from_id(&s)) {
        cfg.provider = p;
    }
    if let Some(m) = model {
