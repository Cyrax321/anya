#!/bin/zsh
set -eu
project="$(cd "$(dirname "$0")/.." && pwd)"
binary="${1:?Pass the compiled executable path}"
destination="${2:-$project/dist}"
mkdir -p "$destination"
stage=$(mktemp -d "$destination/.bundle.XXXXXX")
trap 'rm -rf "$stage"' EXIT
bundle="$stage/Anya.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources/Type"
cp "$binary" "$bundle/Contents/MacOS/anya"
cp "$project/artwork/anya.icns" "$bundle/Contents/Resources/"
cp "$project/artwork/anya-avatar.png" "$bundle/Contents/Resources/"
cp "$project/artwork/tray-template.png" "$bundle/Contents/Resources/"
cp "$project"/artwork/type/* "$bundle/Contents/Resources/Type/"
mkdir -p "$bundle/Contents/Resources/Local"
cp "$project"/local/* "$bundle/Contents/Resources/Local/"
cp "$project"/{LICENSE,NOTICE} "$bundle/Contents/Resources/"
cp -R "$project/LICENSES" "$bundle/Contents/Resources/"
mkdir -p "$bundle/Contents/Resources/Voice/bin" "$bundle/Contents/Resources/Voice/models"
cp "$project"/voice/{worker.py,phrases.py,recognition.py,setup.sh,requirements.txt,anya_native_playback.py} "$bundle/Contents/Resources/Voice/"
cp -R "$project/voice/licenses" "$bundle/Contents/Resources/Voice/"
cp -c "$(command -v uv)" "$bundle/Contents/Resources/Voice/bin/uv"
runtime="$project/dist/voice-models"
models="$bundle/Contents/Resources/Voice/models"
recognition="$project/dist/voice-models/whisper-base.en"
if [[ ! -f "$recognition/model.bin" ]]; then
    print -u2 "Run ./tools/fetch-speech-model before packaging."
    exit 1
fi
cp -cR "$recognition" "$models/"
cp -c "$runtime/kokoro-v1.0.int8.onnx" "$models/"
# Four standalone voices plus the extra style used by the Kawaii blend.
python3 - "$runtime/voices-v1.0.bin" "$models/voices-v1.0.bin" <<'PYTHON'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as source, zipfile.ZipFile(sys.argv[2], 'w') as output:
