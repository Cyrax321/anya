use std::{
    ffi::{CStr, CString, c_char},
    fs::{File, OpenOptions},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use fountain::ProviderEngine;
#[path = "connections.rs"]
mod connections;
#[path = "voice_worker.rs"]
mod speech;
use parking_lot::RwLock;
use plate::{AppConfig, ProviderKind, SteerEvent, SteeringHub, TraceStore};
use platen::{
    AppCatalog, CursorAnimator,
    index::{UiaEngine, UiaEventWatcher},
};
use press::{AgentHarness, ToolExecutor, harness::Activity};
use serde_json::json;
use speech::LocalSpeech;

unsafe extern "C" {
    fn registration_run(
        action: extern "C" fn(i32, *const c_char),
        product: *const c_char,
    ) -> bool;
    fn registration_state(
        label: *const c_char,
        note: *const c_char,
        amplitude: f64,
        recording: bool,
        seconds: u64,
        permission: i32,
    );
    fn registration_trace(text: *const c_char);
    fn registration_active(text: *const c_char);
    fn registration_connection(text: *const c_char);
    fn registration_models(text: *const c_char);
    fn flock(fd: i32, operation: i32) -> i32;
}

struct Session {
    config: Arc<RwLock<AppConfig>>,
    harness: AgentHarness,
    hub: SteeringHub,
    voice: LocalSpeech,
    runtime: tokio::runtime::Handle,
    providers: ProviderEngine,
}

static PANEL: OnceLock<Session> = OnceLock::new();
static HAND_TIME: AtomicU64 = AtomicU64::new(0);
fn elapsed_millis() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
        + 1
}
extern "C" fn hand_input(kind: i32) {
    if let Some(session) = PANEL.get() {
        if kind == 2 {
            session.hub.request_cancel();
            session.voice.stop();
        } else if session.harness.status().running {
            HAND_TIME.store(elapsed_millis(), Ordering::Release);
            session.hub.set_paused(true);
        }
    }
}

fn lock_instance() -> Result<File> {
    let folder = AppConfig::config_path();
    let folder = folder
        .parent()
        .context("Cannot resolve application support directory")?;
    std::fs::create_dir_all(folder)?;
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(folder.join("instance.lock"))?;
    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;
    ensure!(
        unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) } == 0,
        "The desktop assistant is already running"
    );
    Ok(file)
}

fn native(text: &str) -> CString {
    CString::new(text.replace('\0', "")).expect("NUL bytes were removed")
}

extern "C" fn dispatch(action: i32, data: *const c_char) {
    let Some(session) = PANEL.get() else { return };
    let data = if data.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(data) }.to_str().ok()
    };
    if let Err(error) = dispatch_action(session, action, data) {
        if [11, 13, 14].contains(&action) {
            let request = data
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .and_then(|value| value["request"].as_u64())
                .unwrap_or_default();
            unsafe {
                registration_models(
                    native(
                        &json!({"request":request,"message":format!("{error:#}")})
                            .to_string(),
                    )
                    .as_ptr(),
                );
            }
        }
        session.harness.set_status_text(error.to_string());
    }
}

const DESKTOP_BLOCKED: &str = "Desktop access required";

fn desktop_warning((accessibility, screen): (bool, bool)) -> Option<&'static str> {
    match (accessibility, screen) {
        (true, true) => None,
        (false, true) => Some("Allow Accessibility for Anya in System Settings."),
        (true, false) => Some("Allow Screen Recording for Anya in System Settings."),
        (false, false) => Some(
            "Allow Accessibility and Screen Recording for Anya in System Settings.",
        ),
    }
}

fn blocked_request(config: &AppConfig, text: &str) -> Option<&'static str> {
    let warning = desktop_warning(platen::bridge::permissions())?;
    if config.api().local_only && press::local_app_launch(text) {
        return None;
    }
    Some(warning)
}

fn dispatch_action(session: &Session, action: i32, data: Option<&str>) -> Result<()> {
    match action {
        1 => {
            if let Some(text) = data.map(str::trim).filter(|value| !value.is_empty()) {
                ensure!(blocked_request(&session.config.read(), text).is_none(), DESKTOP_BLOCKED);
                session.hub.send(SteerEvent::text_final(
                    text,
                    text.split_whitespace().count(),
                ));
            }
        }
        2 => session.voice.listen()?,
        3 => {
            session.hub.request_cancel();
            session.voice.stop();
        }
        4 => {
            let (provider, model) = data
                .and_then(|value| value.split_once('\n'))
                .context("Enter a provider ID and model ID")?;
            let provider = ProviderKind::from_id(provider.trim()).context(
                "Unknown provider. Examples are codex, claude, and antigravity.",
            )?;
            ensure!(!model.trim().is_empty(), "Enter a model ID");
            let mut config = session.config.read().clone();
            config.provider = provider;
            config.model = model.trim().into();
            config.save()?;
            *session.config.write() = config;
            session.harness.set_status_text("Integration saved");
        }
        5 => {
            let speed = data.context("Missing speed")?.parse::<f64>()?;
            ensure!(speed.is_finite(), "Invalid mouse speed");
            let mut config = session.config.read().clone();
            config.cursor_glide_ms = speed.clamp(35.0, 450.0).round() as u64;
            config.save()?;
            *session.config.write() = config;
        }
        6 => {
            let trace = session
                .harness
                .status()
                .last_run_id
                .and_then(|id| session.harness.traces.get_run(&id))
                .map_or_else(
                    || "No task trace yet.".into(),
                    |trace| trace.to_markdown(),
                );
            unsafe {
                registration_trace(native(&trace).as_ptr());
            }
        }
        7 => {
            let profile=connections::profile(&session.config.read());
            unsafe { registration_connection(native(&profile.to_string()).as_ptr()); }
        }
        11 => {
            let draft=connections::parse(data)?;
            let result=connections::configuration(&session.config.read(),&draft,true);
            let message=match result {
                Ok(config)=> { session.hub.request_cancel(); session.voice.cancel_playback(); let old=session.config.read().provider.clone(); let providers=session.providers.clone(); session.runtime.spawn(async move { providers.cancel_inflight(&old).await; }); config.save()?; *session.config.write()=config; "Saved. New requests use this model.".into() }
                Err(error)=>format!("{error:#}"),
            };
            unsafe { registration_models(native(&json!({"request":draft.request,"message":message}).to_string()).as_ptr()); }
        }
        17 => {
            let script=std::env::current_exe()?.parent().context("Missing app directory")?.join("../Resources/Local/setup.sh");
            let harness=session.harness.clone();harness.set_status_text("Installing the offline model…");
            std::thread::spawn(move || {
                let result=std::process::Command::new("/bin/zsh").arg(script).output();
                harness.set_status_text(match result {Ok(output) if output.status.success()=>"Offline model installed. Select Local mode.".into(),Ok(output)=>format!("Error: {}",String::from_utf8_lossy(&output.stderr).chars().take(180).collect::<String>()),Err(error)=>format!("Error: {error}")});
            });
        }
        15 | 16 => {
            let offline=action==15;
            let text=if offline {r#"{"provider":"offline","model":"anya-local","endpoint":"http://127.0.0.1:11434/v1"}"#}
                else {r#"{"provider":"codex","model":"gpt-6.1-sol"}"#};
            let draft=connections::parse(Some(text))?;
            let config=connections::configuration(&session.config.read(),&draft,true)?;
            session.hub.request_cancel();session.voice.cancel_playback();let old=session.config.read().provider.clone();let providers=session.providers.clone();session.runtime.spawn(async move {providers.cancel_inflight(&old).await;});config.save()?;*session.config.write()=config;
            let profile=connections::profile(&session.config.read());
            unsafe {registration_connection(native(&profile.to_string()).as_ptr());}
            if offline {
                session.runtime.spawn(async {let _=reqwest::Client::new().post("http://127.0.0.1:11434/api/generate").json(&json!({"model":"anya-local","prompt":"","keep_alive":-1,"stream":false})).send().await;});
            }
        }
        13 | 14 => {
            let draft=connections::parse(data)?;
            let config=connections::configuration(&session.config.read(),&draft,action==13)?;
            session.runtime.spawn(async move {
                let started=std::time::Instant::now();
                let result:Result<serde_json::Value>=async {
                    if action==14 {
                        ensure!(config.provider==ProviderKind::OpenAiByok,"Enter a model ID for this provider; model discovery is available for OpenAI-compatible servers");
                        let models=fountain::compatible::compatible_models(config.api()).await?;
                        let note=if models.is_empty(){"Server connected, but no models were found. Install or load a model in your local server.".into()}
                            else {format!("{} models found. Names containing cloud run remotely.",models.len())};
                        Ok(json!({"request":draft.request,"models":models,"message":note}))
                    } else {
                        let engine=ProviderEngine::new();
                        let result=engine.send_turn(&config.provider,config.api(),&fountain::TurnRequest {
                            model:config.model.clone(),system_prompt:"Reply briefly. /no_think".into(),prompt:"Say READY in one word.".into(),images:vec![],effort:plate::ReasoningEffort::Low,new_session:true,
                        },None).await;
                        engine.shutdown_all().await;
                        let response=result?.raw_text;
                        ensure!(!response.trim().is_empty(),"The model returned an empty reply");
                        Ok(json!({"request":draft.request,"message":format!("{} replied · {:.1}s. Save to use it.",config.model,started.elapsed().as_secs_f64())}))
                    }
                }.await;
                let value=result.unwrap_or_else(|error|json!({"request":draft.request,"message":format!("{error:#}")}));
                unsafe { registration_models(native(&value.to_string()).as_ptr()); }
            });
        }
        8 => session.voice.send(json!({"action":"preview"}))?,
        9 => {
            let config: serde_json::Value = serde_json::from_str(data.context("Missing voice settings")?)?;
            session.voice.send(json!({"action":"configure","voice":config["voice"],
                "speed":config["speed"],"interruptible":config["interruptible"]}))?;
        }
        10 => {
            let value: serde_json::Value = serde_json::from_str(data.context("Missing endpoint")?)?;
            let mut config = session.config.read().clone();
            config.byok.openai_base_url = value["endpoint"].as_str().unwrap_or_default().trim().into();
            config.byok.openai_api_key = value["key"].as_str().unwrap_or_default().into();
            ensure!(config.byok.openai_base_url.starts_with("https://")
                || config.byok.openai_base_url.starts_with("http://127.0.0.1:")
                || config.byok.openai_base_url.starts_with("http://localhost:"), "Use HTTPS or a local model endpoint");
            config.save()?;
            *session.config.write() = config;
        }
        12 => {
            let script = std::env::current_exe()?.parent().context("Missing app folder")?
                .join("../Resources/Voice/setup.sh");
            let harness = session.harness.clone();
            harness.set_status_text("Setting up local speech…");
            std::thread::spawn(move || {
                let result = std::process::Command::new("/bin/zsh").arg(script).output();
                match result {
                    Ok(output) if output.status.success() => harness.set_status_text("Local speech is ready. Tap Talk!"),
                    Ok(output) => harness.set_status_text(format!("Speech setup: {}", String::from_utf8_lossy(&output.stderr).chars().take(180).collect::<String>())),
                    Err(error) => harness.set_status_text(format!("Speech setup: {error}")),
                }
            });
        }
        _ => {}
    }
    Ok(())
}

pub fn run_gui(runtime: tokio::runtime::Runtime) -> Result<()> {
    let instance = lock_instance()?;
    let mut loaded = AppConfig::load();
    if !AppConfig::config_path().exists()
        && fountain::resolve_executable("codex").is_some()
    {
        loaded.provider = ProviderKind::Codex;
        loaded.model = "gpt-6.1-sol".into();
    }
    let config = Arc::new(RwLock::new(loaded));
    let hub = SteeringHub::new();
    let traces = TraceStore::new();
    let access = UiaEngine::start()?;
    let providers = ProviderEngine::new();
    let cursor =
        CursorAnimator::start(hub.clone(), config.read().human_override_enabled).ok();
    let watcher = UiaEventWatcher::start(
        access.clone(),
        hub.clone(),
        config.read().dom_debounce_ms,
        runtime.handle().clone(),
    )?;
    let executor = ToolExecutor::new(access, cursor, AppCatalog::new_indexed());
    let harness = AgentHarness::new(providers.clone(), executor, traces, hub.clone())
        .with_dom_watch_flag(watcher.active_flag());
    let voice = LocalSpeech::new(hub.clone());
    if config.read().api().local_only {
        runtime.spawn(async {let _=reqwest::Client::new().post("http://127.0.0.1:11434/api/generate").json(&json!({"model":"anya-local","prompt":"","keep_alive":-1,"stream":false})).send().await;});
    }
    let mut events = hub.subscribe();
    PANEL
        .set(Session {
            config: config.clone(),
            harness: harness.clone(),
            hub: hub.clone(),
            voice: voice.clone(),
            runtime: runtime.handle().clone(),
            providers: providers.clone(),
        })
        .map_err(|_| anyhow::anyhow!("The desktop panel was already started"))?;

    let runner = harness.clone();
    let runner_hub = hub.clone();
    let runner_config = config.clone();
    let runner_voice = voice.clone();
    let runner_task = runtime.spawn(async move {
        let mut previous = None;
        loop {
            let turn = match events.recv().await {
                Ok(event) if event.is_user_intent() => event,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                _ => continue,
            };
            if turn.source == plate::SteerSource::VoiceFinal
                && !runner_voice.accepts(&turn)
            {
                continue;
            }
            let config = runner_config.read().clone();
            if let Some(warning) = blocked_request(&config, &turn.text) {
                runner.set_status_text(DESKTOP_BLOCKED);
                let _ = runner_voice.send(json!({"action":"speak","text":warning}));
                continue;
            }
            match runner
                .run_with_events(turn, config, None, previous.as_ref(), &mut events)
                .await
            {
                Ok(outcome) => previous = Some(outcome),
                Err(error) => {
                    runner_hub.request_cancel();
                    runner.set_status_text(error.to_string());
                }
            }
        }
    });

    let ui_voice = voice.clone();
    let ui_task = runtime.spawn(async move {
        let mut clock = tokio::time::interval(Duration::from_millis(90));
        let mut listening_for = Duration::ZERO;
        let mut sample = std::time::Instant::now();
        let mut observer = false;
        let mut spoken_reply = None;
        let mut last_diagnostic = std::time::Instant::now();
        let mut permissions = platen::bridge::permissions();
        let mut previous_connection = String::new();
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            clock.tick().await;
            let now = std::time::Instant::now();
            if hub.is_paused()
                && elapsed_millis().saturating_sub(HAND_TIME.load(Ordering::Acquire))
                    >= 1500
            {
                hub.set_paused(false);
            }
            let audio = ui_voice.snapshot();
            if audio.listening {
                listening_for += now.saturating_duration_since(sample);
            }
            sample = now;
            let live = harness.status();
            if live.output_updated_at.is_some()
                && live.output_updated_at != spoken_reply
                && !live.output_text.trim().is_empty()
            {
                spoken_reply = live.output_updated_at;
                if !hub.is_cancelled() {
                    if let Err(error) =
                        ui_voice.send(json!({"action":"speak","text":live.output_text}))
                    {
                        harness.set_status_text(format!("Voice: {error}"));
                    }
                }
            }
            let label = if hub.is_reviewing() {
                "Review · Stop to cancel"
            } else if hub.is_paused() {
                "Paused for you"
            } else if live.running {
                match live.activity {
                    Activity::Acting
                    | Activity::Reading
                    | Activity::Watching
                    | Activity::Verifying => "Working",
                    _ => "Thinking",
                }
            } else if audio.speaking {
                "Speaking"
            } else if audio.listening {
                "Listening"
            } else {
                "Ready"
            };
            // Task admission still checks both permissions synchronously.
            let diagnostic_due = last_diagnostic.elapsed() >= Duration::from_secs(1);
            if diagnostic_due {
                permissions = platen::bridge::permissions();
            }
            let (accessibility, screen) = permissions;
            let note = audio.error.as_deref().unwrap_or_else(|| {
                if !live.running && live.status_text == DESKTOP_BLOCKED {
                    desktop_warning((accessibility, screen))
                        .unwrap_or("Desktop access is ready. Please try again.")
                } else if !live.running && (live.status_text.contains("error") || live.status_text.contains("failed") || live.status_text.contains("timed out") || live.status_text.contains("Allow ")) {
                    &live.status_text
                } else if live.running && !live.tool_text.is_empty() {
                    &live.tool_text
                } else if !live.running
                    && audio.speaking
                    && !audio.spoken_text.is_empty()
                {
                    &audio.spoken_text
                } else if !live.running && live.status_text.starts_with("Voice:") {
                    &live.status_text
                } else if !live.output_text.is_empty() {
                    &live.output_text
                } else if !audio.transcript.is_empty() {
                    &audio.transcript
                } else {
                    &live.status_text
                }
            });
            if diagnostic_due {
                last_diagnostic=std::time::Instant::now();
                if let Some(home)=std::env::var_os("HOME") {
                    let path=std::path::PathBuf::from(home).join("Library/Application Support/Anya/runtime-status.json");
                    let _=std::fs::write(path,json!({"listening":audio.listening,"ready":audio.ready,"speaking":audio.speaking,"level":audio.level,"error":audio.error,"accessibility":accessibility,"screen":screen,"running":live.running,"state":label,"connection":format!("{}",config.read().model)}).to_string());
                }
            }
            if accessibility && !observer {
                observer = platen::bridge::observe_hand(hand_input);
            }
            let active={let cfg=config.read();format!("{} · {}",if cfg.api().local_only {"Offline"} else {cfg.provider.short_name()},cfg.model)};
            unsafe {
                if previous_connection != active {
                    registration_active(native(&active).as_ptr());
                    previous_connection = active;
                }
                registration_state(
                    native(label).as_ptr(),
                    native(note).as_ptr(),
                    audio.level,
                    audio.listening,
                    listening_for.as_secs(),
                    i32::from(accessibility) | (i32::from(screen) << 1),
                );
            }
        }
    });

    let relaunch = unsafe { registration_run(dispatch, c"Anya".as_ptr()) };
    platen::bridge::end_hand();
    runner_task.abort();
    ui_task.abort();
    voice.shutdown();
    runtime.block_on(providers.shutdown_all());
    if relaunch {
        // Launch the same bundle even if other builds share its identifier.
        let executable = std::env::current_exe()?;
        let bundle = executable
            .ancestors()
            .nth(3)
            .context("Missing Anya bundle")?;
        ensure!(
            bundle.extension().is_some_and(|ext| ext == "app"),
            "Run Anya.app to relaunch"
        );
        drop(instance);
        let status = std::process::Command::new("/usr/bin/open")
            .arg("-n")
            .arg(bundle)
            .status()?;
        ensure!(status.success(), "Could not reopen Anya");
    }
    Ok(())
}

#[test]
fn desktop_warning_tracks_partial_grants_and_recovery() {
    for (accessibility, screen) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let warning = desktop_warning((accessibility, screen));
        assert_eq!(warning.is_none(), accessibility && screen);
        let text = warning.unwrap_or_default();
        assert_eq!(text.contains("Accessibility"), !accessibility);
        assert_eq!(text.contains("Screen Recording"), !screen);
    }
}
