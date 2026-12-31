use std::{
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use plate::{ByokConfig, ProviderKind};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{Notify, mpsc},
};

use crate::{
    discovery::{
        account_env, command_for_provider, resolve_executable, spawn_cli_command,
    },
    types::{TurnDelta, TurnRequest, TurnResponse},
};

#[derive(Debug, Clone, Default)]
pub struct CliTurnOptions {
    /// For session-capable CLIs like Grok (`--session-id` / `--resume`): `(session_uuid, is_resume)`.
    pub resume_session: Option<(String, bool)>,
    /// Optional cancel notifier that immediately aborts the child process on Stop/steer.
    pub cancel_notify: Option<Arc<Notify>>,
}

/// Executes a turn via non-ACP subscription CLI (`codex exec`, `claude -p --output-format stream-json`,
/// `opencode run`, `cursor-agent -p`, `grok`, `pi`).
pub async fn run_cli_turn(
    kind: &ProviderKind,
    account: Option<uuid::Uuid>,
    req: &TurnRequest,
    delta_tx: Option<mpsc::UnboundedSender<TurnDelta>>,
) -> Result<TurnResponse> {
    run_cli_turn_with_opts(kind, account, req, delta_tx, CliTurnOptions::default())
        .await
}

pub async fn run_cli_turn_with_opts(
    kind: &ProviderKind,
    account: Option<uuid::Uuid>,
    req: &TurnRequest,
    delta_tx: Option<mpsc::UnboundedSender<TurnDelta>>,
    opts: CliTurnOptions,
) -> Result<TurnResponse> {
    let started = Instant::now();
    let cmd_name = command_for_provider(kind);
    let exe = resolve_executable(cmd_name)
        .ok_or_else(|| anyhow!("CLI '{}' not found in PATH", cmd_name))?;

    let workdir =
        std::env::temp_dir().join(format!("anya-cli-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&workdir)?;
    // Also dispose of temporary screen captures when a steer drops this future.
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Scratch(workdir.clone());

    let combined_prompt = if req.system_prompt.is_empty() {
        req.prompt.clone()
    } else {
        format!("{}\n\n{}", req.system_prompt, req.prompt)
    };

    let combined_prompt = if matches!(kind, ProviderKind::Codex) {
        format!(
            "Produce the JSON input for a separate Windows program. Its actions are implemented by Anya after you respond. Do not call CLI tools.\n{combined_prompt}"
        )
    } else {
        combined_prompt
    };

    // Materialize images to temp files for Codex `--image`
    let mut image_paths = Vec::new();
    for (i, img) in req.images.iter().enumerate() {
        if let Ok(bytes) =
            base64::engine::general_purpose::STANDARD.decode(&img.base64_data)
        {
            let ext = if img.mime_type.contains("png") {
                "png"
            } else {
                "jpg"
            };
            let p = workdir.join(format!("screen-{}.{}", i + 1, ext));
            if std::fs::write(&p, bytes).is_ok() {
                image_paths.push(p);
            }
        }
    }

    let mut args: Vec<String> = Vec::new();
    match kind {
        ProviderKind::Codex => {
            args.extend([
                "exec".into(),
                "--skip-git-repo-check".into(),
                "--sandbox".into(),
                "read-only".into(),
                "--ephemeral".into(),
                "-c".into(),
                format!("model_reasoning_effort=\"{}\"", req.effort.as_str()),
            ]);
            for p in &image_paths {
                args.push("--image".into());
                args.push(p.to_string_lossy().to_string());
            }
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
            args.push("-".into());
        }
        ProviderKind::Claude => {
            args.extend([
                "-p".into(),
                "--tools".into(),
                "".into(),
                "--strict-mcp-config".into(),
                "--disable-slash-commands".into(),
                "--no-session-persistence".into(),
                "--output-format".into(),
                "stream-json".into(),
                "--verbose".into(),
                "--include-partial-messages".into(),
                "--effort".into(),
                req.effort.as_str().into(),
            ]);
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
        }
        ProviderKind::OpenCode => {
            args.extend(["run".into(), "--format".into(), "json".into()]);
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
        }
        ProviderKind::Cursor => {
            args.extend(["-p".into(), "--output-format".into(), "text".into()]);
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
        }
        ProviderKind::Grok => {
            let is_resume = opts
                .resume_session
                .as_ref()
                .is_some_and(|(_, resuming)| *resuming);
            let prompt_body = if is_resume {
                &req.prompt
            } else {
                &combined_prompt
            };
            let prompt_file = workdir.join("task.txt");
            std::fs::write(&prompt_file, prompt_body)?;
            args.extend([
                "--tools".into(),
                "".into(),
                "--disable-web-search".into(),
                "--no-memory".into(),
                "--no-plan".into(),
                "--no-subagents".into(),
                "--reasoning-effort".into(),
                req.effort.as_str().into(),
                "--prompt-file".into(),
                prompt_file.to_string_lossy().to_string(),
            ]);
            if let Some((ref sid, resuming)) = opts.resume_session {
                if resuming {
                    args.push("--resume".into());
                    args.push(sid.clone());
                } else {
                    args.push("--session-id".into());
                    args.push(sid.clone());
                    args.push("--system-prompt-override".into());
                    args.push("You are Anya, a fast Windows desktop automation planner. Reply only with one raw JSON object. Never call built-in CLI tools.".into());
                }
            }
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
        }
        ProviderKind::Pi => {
            args.extend([
                "--print".into(),
                "--no-tools".into(),
                "--thinking".into(),
                req.effort.as_str().into(),
            ]);
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
        }
        _ => return Err(anyhow!("unsupported CLI provider {:?}", kind)),
    }

    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let mut cmd = spawn_cli_command(&exe, &arg_refs);
    cmd.current_dir(&workdir)
        .env_clear()
        .envs(account_env(kind, account)?)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let mut child = cmd
        .spawn()
        .with_context(|| format!("spawn {} failed", exe.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        if !matches!(kind, ProviderKind::Grok) {
            tokio::time::timeout(
                Duration::from_secs(10),
                stdin.write_all(combined_prompt.as_bytes()),
            )
            .await
            .context("Provider did not accept its prompt in time")??;
        }
        let _ = stdin.shutdown().await;
    }

    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let mut raw_text = String::new();
    let mut thoughts = String::new();

    let read_future = async {
        while let Some(line) = lines.next_line().await? {
            if matches!(kind, ProviderKind::Claude) {
                let t = line.trim();
                if t.starts_with('{') {
                    if let Ok(evt) = serde_json::from_str::<Value>(t) {
                        if evt.get("type").and_then(|v| v.as_str())
                            == Some("stream_event")
                        {
                            if let Some(delta) = evt.pointer("/event/delta") {
                                let dtype = delta
                                    .get("type")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if dtype == "thinking_delta" {
                                    if let Some(th) =
                                        delta.get("thinking").and_then(|v| v.as_str())
                                    {
                                        thoughts.push_str(th);
                                        if let Some(ref tx) = delta_tx {
                                            let _ = tx.send(TurnDelta::Thought(
                                                th.to_string(),
                                            ));
                                        }
                                    }
                                } else if dtype == "text_delta" {
                                    if let Some(tx_s) =
                                        delta.get("text").and_then(|v| v.as_str())
                                    {
                                        raw_text.push_str(tx_s);
                                        if let Some(ref tx) = delta_tx {
                                            let _ = tx.send(TurnDelta::Text(
                                                tx_s.to_string(),
                                            ));
                                        }
                                    }
                                }
                            }
                        } else if evt.get("type").and_then(|v| v.as_str())
                            == Some("result")
                            && raw_text.is_empty()
                        {
                            if let Some(r) = evt.get("result").and_then(|v| v.as_str())
                            {
                                raw_text.push_str(r);
                            }
                        }
                    }
                }
            } else if matches!(kind, ProviderKind::OpenCode) {
                if let Ok(evt) = serde_json::from_str::<Value>(line.trim()) {
                    if evt.get("type").and_then(|v| v.as_str()) == Some("text") {
                        if let Some(txt) =
                            evt.pointer("/part/text").and_then(|v| v.as_str())
                        {
                            raw_text.push_str(txt);
                        }
                    }
                }
            } else {
                raw_text.push_str(&line);
                raw_text.push('\n');
            }
        }
        Ok::<_, anyhow::Error>(())
    };

    let read_res = if let Some(ref cancel) = opts.cancel_notify {
        let notified = cancel.notified();
        tokio::select! {
            biased;
            _ = notified => {
                let _ = child.kill().await;
                return Err(anyhow!("{} turn cancelled", kind.short_name()));
            }
            r = tokio::time::timeout(Duration::from_secs(45), read_future) => r,
        }
    } else {
        tokio::time::timeout(Duration::from_secs(45), read_future).await
    };

    // Propagate the timeout before waiting. A stalled CLI used to keep the
