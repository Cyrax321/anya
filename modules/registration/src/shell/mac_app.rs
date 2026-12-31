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
