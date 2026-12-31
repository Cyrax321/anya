#!/bin/zsh
set -eu
resources="$(cd "$(dirname "$0")" && pwd)"
runtime="$HOME/Library/Application Support/Anya/voice"
mkdir -p "$runtime/models"
export UV_PYTHON_INSTALL_DIR="$runtime/python"
export UV_CACHE_DIR="$runtime/cache"
"$resources/bin/uv" venv --python 3.12 "$runtime/.venv"
"$resources/bin/uv" pip install --python "$runtime/.venv/bin/python" -r "$resources/requirements.txt"
sitepackages="$("$runtime/.venv/bin/python" -c 'import site; print(site.getsitepackages()[0])')"
cp "$resources/anya_native_playback.py" "$sitepackages/anya_native_playback.py"
"$runtime/.venv/bin/python" - "$sitepackages/sitecustomize.py" <<'PYTHON'
import sys
from pathlib import Path
p=Path(sys.argv[1])
existing=p.read_text() if p.exists() else ''
line='from anya_native_playback import install; install()'
if 'from anya_native_playback import install' not in existing:
    p.write_text(existing+'\n'+line+'\n')
PYTHON
# Recognition weights are read directly from the signed bundle.
cp -c "$resources/models/kokoro-v1.0.int8.onnx" "$resources/models/voices-v1.0.bin" "$runtime/models/"
printf '%s\n' 'Anya local speech is ready.'
