# Setting up Anya

[Back to Anya](../README.md) · [Desktop permissions](../README.md#permissions)

Right-click Anya and open **Settings**. The menu bar has the same shortcut. Changes to the active model apply to new requests and persist across launches.

## Local speech

Choose **Set up local speech** while connected to the internet. The installer creates a private Python environment in `~/Library/Application Support/Anya/`, installs the pinned packages and copies the voice files there. The English recognition model stays in the app bundle. After setup, both speech models work offline.

- **Recognition** uses Whisper Base English with CTranslate2 int8 on the CPU. Allow microphone access to speak. Double-click the character to type instead.
- **Replies** stream from Kokoro 82M int8 through the Mac audio player. Under **A voice for Anya**, select Kawaii, Sweet, Soft, Bright or Gentle. Adjust the speed and click **Hear Anya**. Kawaii blends three styles. Sweet · Heart restores the earlier voice.
- **Interruption** is optional. Normally Anya suspends transcription while speaking. Enabling interruption keeps the microphone active so you can cut a reply short. Try headphones first because room noise or the speakers can trigger the detector.

## Local planning

1. Install and start Ollama on your Mac.
2. Choose **Set up offline**. This downloads [Qwen3-4B](https://huggingface.co/Qwen/Qwen3-4B) and creates the `anya-local` alias.
3. Select **Local · Offline** in Settings, the menu bar or the character menu. Try opening Calculator.

Anya uses only that local alias on loopback port 11434 in this mode. It rejects redirects and cloud models. If Ollama stops, the task fails without switching providers. Websites and other apps you open may still use the network.

The local configuration uses Q4_K_M weights, a 4,096-token context and structured decisions with thinking disabled. The resident model used about 3.2 GB of unified memory on the development M1 Air. In five synthetic tests, warm action decisions took 1.5–2.5 seconds. Those measurements exclude model loading, speech, OCR and desktop interaction. Small models can miss steps, especially on unfamiliar screens.

## Online planning

**Online · ChatGPT** uses your existing Codex sign-in. Other options include Claude Code, Antigravity, OpenCode, Cursor, Kiro, Pi, Grok, Anthropic and Gemini. CLI connections require the matching executable and sign-in. Availability depends on your account. OpenCode still needs an end-to-end test.

An online planner can receive the words you say, typed requests, accessible controls and screen content. Review the visible windows before starting a task. The provider’s usage limits and fees apply.

## Custom connections

Anya has OpenAI-compatible presets for Ollama, LM Studio, llama.cpp, MLX, Jan, OpenRouter, Groq, DeepSeek, Mistral, Together AI and xAI.

1. Choose a preset and enter the server root or its `/v1` endpoint. Loopback servers can work without a key. Check the model name carefully. Ollama also lists remote models.
2. Choose **Refresh models** and select an installed model or type a model ID. Refreshing the list does not install weights.
3. Leave **Use image input** off for text models. Anya supplies control IDs and bounds, plus text extracted on the Mac by Apple Vision. OCR boxes are relative to the captured image. A vision model can also interpret icons and artwork when image input is enabled.
4. Choose **Test model** to request a short reply. A local model can take up to two minutes to start. Click **Save connection** to keep the provider, model, endpoint and image setting together.

API providers including Anthropic and Gemini use the key field. Keys are stored in the local configuration file. Keep it private.

[Ollama API](https://docs.ollama.com/api/openai-compatibility) · [LM Studio API](https://lmstudio.ai/docs/developer/openai-compat) · [OpenRouter setup](https://openrouter.ai/docs/quickstart)
