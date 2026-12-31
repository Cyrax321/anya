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
    for voice in ('af_heart', 'af_bella', 'af_sky', 'af_nicole', 'jf_tebukuro'):
        name = voice + '.npy'
        output.writestr(name, source.read(name))
PYTHON
cat > "$bundle/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Anya</string>
<key>CFBundleDisplayName</key><string>Anya</string>
<key>CFBundleIdentifier</key><string>com.cyrax.anya</string>
<key>CFBundleExecutable</key><string>anya</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.2.0</string>
<key>CFBundleVersion</key><string>3</string>
<key>CFBundleIconFile</key><string>anya.icns</string>
<key>LSMinimumSystemVersion</key><string>26.0</string>
<key>LSUIElement</key><true/>
<key>NSHighResolutionCapable</key><true/>
<key>NSMicrophoneUsageDescription</key><string>Listen to your instructions while you control the desktop.</string>
<key>NSAppleEventsUsageDescription</key><string>Open and control the applications you choose.</string>
</dict></plist>
PLIST
identity="${ANYA_CODESIGN_IDENTITY:--}"
if [[ "$identity" == "-" ]]; then
    print -u2 'Ad hoc signing. A changed build may need new desktop permissions. Set ANYA_CODESIGN_IDENTITY to reuse a signing certificate.'
fi
codesign --force --sign "$identity" "$bundle"
codesign --verify --strict "$bundle"
if [[ -e "$destination/Anya.app" ]]; then
    mv "$destination/Anya.app" "$stage/previous.app"
fi
if ! mv "$bundle" "$destination/Anya.app"; then
    [[ ! -e "$stage/previous.app" ]] || mv "$stage/previous.app" "$destination/Anya.app"
    exit 1
fi
printf '%s\n' "$destination/Anya.app"
