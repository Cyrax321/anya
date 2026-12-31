use std::{
    collections::HashMap,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use plate::{ProviderKind, ReasoningEffort};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin},
    sync::{Mutex, Notify, mpsc, oneshot},
};

use crate::{
    discovery::{
        account_env, command_for_provider, resolve_executable, spawn_cli_command,
    },
    types::{ChatImage, TurnDelta, TurnRequest, TurnResponse},
};

#[derive(Debug, Clone)]
struct StandbyThread {
    thread_id: String,
    model: String,
    effort: ReasoningEffort,
    system_prompt: String,
}

#[derive(Debug)]
struct TurnDone {
    status: String,
    error: Option<String>,
    fallback_text: String,
}

struct ActiveTurn {
    thread_id: String,
    turn_id: Option<String>,
    delta_tx: mpsc::UnboundedSender<TurnDelta>,
    fallback_text: String,
    done_tx: Option<oneshot::Sender<TurnDone>>,
}

/// Persistent warm JSON-RPC 2.0 client for `codex app-server --listen stdio://`.
/// Eliminates cold `codex exec` process spawns (~6-10s/turn), preserves OpenAI prompt KV-cache
/// across turns on a persistent thread, overrides Codex's heavy coding base instructions with
/// Anya's compact `SYSTEM_PROMPT`, streams live deltas, and supports instant `turn/interrupt`.
pub struct WarmCodexClient {
    cwd: PathBuf,
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>,
    active_turn: Arc<Mutex<Option<ActiveTurn>>>,
    turn_done_notify: Arc<Notify>,
    next_id: AtomicU64,
    child: Arc<Mutex<Option<Child>>>,
    active_thread_id: Arc<Mutex<Option<String>>>,
    active_model: Arc<Mutex<String>>,
    active_effort: Arc<Mutex<ReasoningEffort>>,
    active_system_prompt: Arc<Mutex<String>>,
    standby_thread: Arc<Mutex<Option<StandbyThread>>>,
}

impl WarmCodexClient {
    pub async fn connect(account: Option<uuid::Uuid>) -> Result<Self> {
        let fast_args: &[&str] = &[
            "app-server",
            "--listen",
            "stdio://",
            "-c",
            "notify=[]",
            "--disable",
            "plugins",
            "--disable",
            "apps",
        ];
        match Self::connect_with_args(account, fast_args).await {
            Ok(client) => Ok(client),
            Err(first_err) => {
                tracing::debug!(
                    "codex app-server fast flags failed ({first_err:#}); retrying plain stdio://"
                );
                Self::connect_with_args(
                    account,
                    &["app-server", "--listen", "stdio://"],
                )
                .await
            }
        }
    }

    async fn connect_with_args(
        account: Option<uuid::Uuid>,
        args: &[&str],
    ) -> Result<Self> {
        let cmd_name = command_for_provider(&ProviderKind::Codex);
        let exe = resolve_executable(cmd_name)
            .ok_or_else(|| anyhow!("CLI '{}' not found in PATH", cmd_name))?;
        let cwd = std::env::temp_dir().join("anya-codex-cwd");
        let _ = std::fs::create_dir_all(&cwd);

        let mut cmd = spawn_cli_command(&exe, args);
        cmd.current_dir(&cwd)
            .env_clear()
            .envs(account_env(&ProviderKind::Codex, account)?)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn {} app-server", exe.display()))?;
        let stdin = Arc::new(Mutex::new(child.stdin.take().unwrap()));
        let stdout = child.stdout.take().unwrap();

        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let active_turn: Arc<Mutex<Option<ActiveTurn>>> = Arc::new(Mutex::new(None));
        let turn_done_notify = Arc::new(Notify::new());

        let pending_bg = Arc::clone(&pending);
        let active_bg = Arc::clone(&active_turn);
        let notify_bg = Arc::clone(&turn_done_notify);
        let stdin_bg = Arc::clone(&stdin);

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if !trimmed.starts_with('{') {
                    continue;
                }
                let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };

                // 1. Server -> client RPC request: immediately decline approvals / native tool calls
                //    so Codex never stalls or runs local shell commands.
                if let (Some(req_id), Some(method)) =
                    (msg.get("id"), msg.get("method").and_then(|m| m.as_str()))
                {
                    let reply = build_server_request_reply(req_id, method);
                    let mut guard = stdin_bg.lock().await;
                    let _ = guard.write_all(format!("{}\n", reply).as_bytes()).await;
                    let _ = guard.flush().await;
                    continue;
                }

                // 2. Response to one of our JSON-RPC requests
                if let Some(id) = msg.get("id").and_then(|v| v.as_u64()) {
                    if let Some(tx) = pending_bg.lock().await.remove(&id) {
                        if let Some(err) = msg.get("error") {
                            let emsg = err
                                .get("message")
                                .and_then(|m| m.as_str())
                                .unwrap_or("Codex app-server error")
                                .to_string();
                            let _ = tx.send(Err(anyhow!("{}", emsg)));
                        } else {
                            let _ = tx.send(Ok(msg
                                .get("result")
                                .cloned()
                                .unwrap_or(Value::Null)));
                        }
                    }
                    continue;
                }

                // 3. Server notifications (streaming text, reasoning, turn lifecycle)
                let Some(method) = msg.get("method").and_then(|m| m.as_str()) else {
                    continue;
                };
                let params = msg.get("params").unwrap_or(&Value::Null);
                match method {
                    "turn/started" => {
                        let tid = params
                            .get("threadId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let turn_id = params
                            .pointer("/turn/id")
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        if let Some(turn_id) = turn_id {
                            let mut guard = active_bg.lock().await;
                            if let Some(active) = guard.as_mut() {
                                if active.thread_id == tid && active.turn_id.is_none() {
                                    active.turn_id = Some(turn_id);
                                }
                            }
                        }
                    }
                    "item/agentMessage/delta" => {
                        let tid = params
                            .get("threadId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let delta =
                            params.get("delta").and_then(|v| v.as_str()).unwrap_or("");
                        if !delta.is_empty() {
                            let guard = active_bg.lock().await;
                            if let Some(active) = guard.as_ref() {
                                if active.thread_id == tid {
                                    let _ = active
                                        .delta_tx
                                        .send(TurnDelta::Text(delta.to_string()));
                                }
                            }
                        }
                    }
                    "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                        let tid = params
                            .get("threadId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let delta =
                            params.get("delta").and_then(|v| v.as_str()).unwrap_or("");
                        if !delta.is_empty() {
                            let guard = active_bg.lock().await;
                            if let Some(active) = guard.as_ref() {
                                if active.thread_id == tid {
                                    let _ = active
                                        .delta_tx
                                        .send(TurnDelta::Thought(delta.to_string()));
                                }
                            }
                        }
                    }
                    "item/completed" => {
                        let tid = params
                            .get("threadId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let item_type = params
                            .pointer("/item/type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if item_type == "agentMessage" {
                            if let Some(txt) =
                                params.pointer("/item/text").and_then(|v| v.as_str())
                            {
                                if !txt.is_empty() {
                                    let mut guard = active_bg.lock().await;
                                    if let Some(active) = guard.as_mut() {
                                        if active.thread_id == tid {
                                            active.fallback_text = txt.to_string();
                                        }
                                    }
                                }
                            }
                        }
                    }
                    "turn/completed" => {
                        let tid = params
                            .get("threadId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let completed_turn_id =
                            params.pointer("/turn/id").and_then(|v| v.as_str());
                        let status = params
                            .pointer("/turn/status")
                            .and_then(|v| v.as_str())
                            .unwrap_or("completed")
                            .to_string();
                        let error = params.pointer("/turn/error").and_then(|e| {
                            if e.is_null() {
                                None
                            } else {
                                e.get("message")
                                    .and_then(|m| m.as_str())
                                    .map(str::to_string)
                                    .or_else(|| Some(e.to_string()))
                            }
                        });
                        let finished = {
                            let mut guard = active_bg.lock().await;
                            let matches_active = guard.as_ref().is_some_and(|a| {
                                a.thread_id == tid
                                    && match (a.turn_id.as_deref(), completed_turn_id) {
                                        (Some(exp), Some(got)) => exp == got,
                                        _ => true,
                                    }
                            });
                            if matches_active { guard.take() } else { None }
                        };
                        if let Some(mut active) = finished {
                            if let Some(done_tx) = active.done_tx.take() {
                                let _ = done_tx.send(TurnDone {
                                    status,
                                    error,
                                    fallback_text: active.fallback_text,
                                });
                            }
                            notify_bg.notify_waiters();
                        }
                    }
                    _ => {}
                }
            }

            // Fail any remaining waiters if app-server exited unexpectedly
            {
                let mut guard = pending_bg.lock().await;
                for (_, tx) in guard.drain() {
                    let _ = tx.send(Err(anyhow!("Codex app-server process exited")));
                }
            }
            if let Some(mut active) = active_bg.lock().await.take() {
                if let Some(done_tx) = active.done_tx.take() {
                    let _ = done_tx.send(TurnDone {
                        status: "failed".into(),
                        error: Some(
                            "Codex app-server exited before turn completed".into(),
                        ),
                        fallback_text: active.fallback_text,
                    });
                }
                notify_bg.notify_waiters();
            }
        });

        let client = Self {
            cwd,
            stdin,
            pending,
            active_turn,
            turn_done_notify,
            next_id: AtomicU64::new(1),
            child: Arc::new(Mutex::new(Some(child))),
            active_thread_id: Arc::new(Mutex::new(None)),
            active_model: Arc::new(Mutex::new(String::new())),
            active_effort: Arc::new(Mutex::new(ReasoningEffort::Low)),
            active_system_prompt: Arc::new(Mutex::new(String::new())),
            standby_thread: Arc::new(Mutex::new(None)),
        };

        client
            .request(
                "initialize",
                json!({
                    "clientInfo": {
                        "name": "Anya",
                        "version": "0.2.0"
                    }
                }),
                Duration::from_secs(12),
            )
            .await
            .context("Codex app-server initialize failed")?;

        Ok(client)
    }

    pub async fn is_alive(&self) -> bool {
        let mut guard = self.child.lock().await;
        if let Some(child) = guard.as_mut() {
            matches!(child.try_wait(), Ok(None))
        } else {
            false
        }
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);

        let payload = json!({
            "id": id,
            "method": method,
            "params": params
        });
        {
            let mut guard = self.stdin.lock().await;
            if let Err(e) = guard.write_all(format!("{}\n", payload).as_bytes()).await {
                self.pending.lock().await.remove(&id);
                return Err(e.into());
            }
            if let Err(e) = guard.flush().await {
                self.pending.lock().await.remove(&id);
                return Err(e.into());
            }
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => {
                Err(anyhow!("Codex app-server waiter dropped for {}", method))
            }
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(anyhow!(
                    "Codex app-server '{}' timed out after {:?}",
                    method,
                    timeout
                ))
            }
        }
    }

    /// Pre-creates a standby `thread/start` while idle so Turn 1 has 0ms thread startup latency!
    pub async fn prewarm_session(
        &self,
        model: &str,
        effort: ReasoningEffort,
