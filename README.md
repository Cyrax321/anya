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
  <a href="docs/setup.md">Choose a model</a> &nbsp; · &nbsp;
  <a href="#build">Build</a>
</p>

## Why use ChatGPT Skydive when Anya exists?

Anya is an open-source, Rust-native computer-use agent for macOS. Everything ChatGPT Skydive does, Anya does too, with no Pro subscription or cloud lock-in.

- **Real-time desktop control.** Anya sees your screen via Screen Recording, Accessibility, and Apple Vision OCR, glides her own cursor across windows, opens apps, clicks controls, and types for you.
- **Interactive and interruptible.** Watch every step live, jump in with your mouse or keyboard at any time (Anya pauses automatically for physical input), or speak to redirect or stop her.
- **100% offline or bring your own model.** After setup, Whisper listens, Qwen plans, and Kokoro speaks locally with no cloud credits. Or switch to ChatGPT via Codex, Claude, Gemini, Ollama, LM Studio, or any OpenAI-compatible endpoint. Speech stays local; online models only receive screen/text context when selected.

## From a sketch to a bouncing bunny

> Anya, open three tabs for the docs, the drawing and the preview. Draw a bunny, make it hop with CSS, then show me the result.

<img src="docs/media/bunny-studio.png" width="100%" alt="Six manga panels follow Anya as she opens browser tabs, sketches a bunny, writes keyframes and previews the hop." />

*An illustrated workflow. Results depend on the model and the apps you use.*

<details>
<summary><strong>See the bunny hop and try the CSS</strong></summary>

<p align="center"><img src="docs/media/hop.svg" width="360" alt="A little ink bunny hopping in place. The bunny rests when Reduce Motion is on." /></p>

Apply this class to an image or an SVG group. [Open the complete example](docs/media/hop.svg).

```css
.bunny { animation: hop 1.4s ease-in-out infinite; }
@keyframes hop {
  0%, 60%, 100% { transform: translateY(0); }
  30% { transform: translateY(-24px); }
}
@media (prefers-reduced-motion: reduce) {
  .bunny { animation: none; }
}
```

</details>

## Install

1. [Download `Anya-0.2.0-macOS-arm64.dmg` directly](https://github.com/Cyrax321/anya/releases/latest/download/Anya-0.2.0-macOS-arm64.dmg) (the native Rust app executable is only 13 MB; you can also verify the download with [`Anya-0.2.0-macOS-arm64.dmg.sha256`](https://github.com/Cyrax321/anya/releases/latest/download/Anya-0.2.0-macOS-arm64.dmg.sha256)), open the DMG, drag **Anya** into **Applications**, and launch it there. If you are building from source, [build the DMG](#build) first.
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

## Build

Install the Xcode Command Line Tools, Rust 1.101.0, Python 3 and uv. Run these commands from the repository root.

```sh
./tools/fetch-speech-model
./tools/build-mac
./tools/package-dmg
```

The scripts verify the speech weights, build `dist/Anya.app` and create a DMG with a source archive and a separate SHA-256 checksum in `dist/`. Your installed copy stays in place.

[AGPL-3.0-only](LICENSE) · [Notices](NOTICE)
