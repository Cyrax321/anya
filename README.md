<p align="center">
  <img src="docs/media/anya.png" width="100%" alt="Anya - Real-time macOS computer-use agent written in Rust. Anya hugs a little white bunny." />
</p>

<p align="center">
  <strong>Real-time macOS computer-use agent. Speak or type what you want done, and watch Anya operate your Mac.</strong><br />
  Written in Rust · Apple Silicon · macOS 26+ · Preview 0.2.0 · By <a href="https://github.com/Cyrax321">Cyrax321</a>
</p>

<p align="center">
  <a href="https://github.com/Cyrax321/anya/releases/latest/download/Anya-0.2.0-macOS-arm64.dmg"><strong>Download DMG for Mac (Apple Silicon)</strong></a> &nbsp; · &nbsp;
  <a href="docs/media/kawaii-anya.wav">Hear Anya (4s)</a> &nbsp; · &nbsp;
  <a href="docs/setup.md">Choose a model</a>
</p>

## Why use ChatGPT Skydive when Anya exists?

- **Real-time desktop control:** Sees your screen, moves its own cursor, opens apps, clicks controls, and types across macOS.
- **Interactive and interruptible:** Watch every step live, take over with your mouse or keyboard at any time, or speak to redirect.
- **Offline or bring your own model:** Runs locally on Apple Silicon (Whisper, Qwen, Kokoro) with no subscription, or connects to Codex, Claude, Gemini, Ollama, and OpenAI-compatible endpoints.

## Example workflow

> *"Open three tabs for the docs, the drawing, and the preview. Draw a bunny, make it hop with CSS, and show me the result."*

<img src="docs/media/bunny-studio.png" width="100%" alt="Illustrated multi-step macOS workflow showing Anya opening browser tabs, editing code, and previewing the result." />

*Multi-step browser and editor workflow. Results vary by model and application.*

## Install

1. [Download `Anya-0.2.0-macOS-arm64.dmg`](https://github.com/Cyrax321/anya/releases/latest/download/Anya-0.2.0-macOS-arm64.dmg) ([SHA-256](https://github.com/Cyrax321/anya/releases/latest/download/Anya-0.2.0-macOS-arm64.dmg.sha256)), open the DMG, drag **Anya** into **Applications**, and launch it.
2. Right-click Anya, open **Settings** and choose **Set up local speech**. Initial setup needs internet access.
3. For offline use, start Ollama, choose **Set up offline**, then **Local · Offline**. For ChatGPT, sign in to Codex and select **Online · ChatGPT**.

This preview uses an ad hoc signature. Apple has not notarized it, so macOS may block it on another Mac.

### Permissions

Under **Desktop access**, enable **Accessibility** for clicks and typing, and **Screen Recording** for reading windows. Choose **Relaunch Anya** if prompted. Anya starts listening when you grant microphone access on first launch.

Already enabled but still stuck? Choose **Already enabled? → Show in Finder**. In **System Settings → Privacy & Security**, replace the affected Anya entry with that exact copy, enable it and relaunch.

## Your first request

Double-click Anya, type **“Open Calculator, clear it and multiply 21 by 2”** and press Return. Watch for **42**.

| Control | What happens |
| --- | --- |
| Click or drag Anya | Show controls or move her out of the way |
| Right-click | Open settings or switch models |
| ⌥ ⇧ Space | Pause or resume the microphone |
| **Stop** | Cancel the task, silence replies, clear queued speech and close the microphone |

**Stop stays in effect after a restart.** Click Play to listen again. Turn on Reduce Motion in macOS to disable cursor glides and character animation.

[AGPL-3.0-only](LICENSE) · [Notices](NOTICE)
