#!/bin/zsh
set -eu
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"
resources="$(cd "$(dirname "$0")" && pwd)"
command -v ollama >/dev/null || { print -u2 'Install and start Ollama, then try again.'; exit 1; }
ollama pull qwen3:4b
ollama create anya-local -f "$resources/Modelfile"
print 'Offline model installed. Select Local mode.'
