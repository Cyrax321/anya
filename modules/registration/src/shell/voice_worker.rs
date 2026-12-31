use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use parking_lot::{Mutex, RwLock};
use plate::{SteerEvent, SteeringHub};
use serde_json::{Value, json};

#[derive(Clone, Default)]
pub struct SpeechState {
    pub ready: bool,
    pub listening: bool,
    session: u64,
    pub speaking: bool,
    pub spoken_text: String,
    pub level: f64,
    pub transcript: String,
    pub error: Option<String>,
}

struct Process {
    child: Child,
    input: ChildStdin,
}

#[derive(Clone)]
pub struct LocalSpeech {
    process: Arc<Mutex<Option<Process>>>,
    state: Arc<RwLock<SpeechState>>,
    hub: SteeringHub,
}

impl LocalSpeech {
    pub fn new(hub: SteeringHub) -> Self {
        Self {
            process: Arc::default(),
            state: Arc::default(),
            hub,
        }
    }

    fn ensure_started(&self) -> Result<()> {
        let mut process = self.process.lock();
        if let Some(active) = process.as_mut() {
            if active.child.try_wait()?.is_none() {
                return Ok(());
            }
            *process = None;
        }
        let home =
            std::env::var_os("HOME").context("Cannot resolve your home folder")?;
        let root = PathBuf::from(home).join("Library/Application Support/Anya/voice");
        let interpreter = root.join(".venv/bin/python");
        ensure!(
            interpreter.is_file(),
            "Install local speech from Anya Settings first"
        );
        let executable = std::env::current_exe()?;
        let script = executable
            .parent()
            .context("Missing application folder")?
            .join("../Resources/Voice/worker.py");
        ensure!(
            script.is_file(),
            "The local speech worker is missing from this app"
        );
        let mut child = Command::new(&interpreter)
            .arg("-u")
            .arg(script)
            .arg("--models")
            .arg(root.join("models"))
            .env("PYTHONUNBUFFERED", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Cannot start local speech")?;
        let output = child.stdout.take().context("Cannot read local speech")?;
        let input = child.stdin.take().context("Cannot write to local speech")?;
        *process = Some(Process { child, input });
        let state = self.state.clone();
        let hub = self.hub.clone();
        std::thread::Builder::new()
            .name("anya-local-speech".into())
            .spawn(move || {
                for line in BufReader::new(output).lines() {
                    let Ok(line) = line else { break };
                    let Ok(event) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    let mut state = state.write();
                    match event["event"].as_str().unwrap_or_default() {
                        "ready" => {
                            state.ready = true;
                            state.error = None;
                        }
                        "listening" => {
                            if event["session"].as_u64() != Some(state.session) {
                                continue;
                            }
                            state.listening = event["value"].as_bool().unwrap_or(false);
                            if !state.listening {
                                state.level = 0.0;
                            }
                            if state.listening {
