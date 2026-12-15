#!/bin/bash
# Build a locally runnable, ad-hoc signed Chasm Native app. No Apple account needed.
set -euo pipefail
cd "$(dirname "$0")"

if [[ $(uname -s) != Darwin ]]; then
    echo "This script requires macOS and the Xcode command line tools." >&2
    exit 1
fi

case "${1:-}" in
    --release) profile=release ;;
    ""|--debug) profile=debug ;;
    *) echo "usage: $0 [--debug | --release]" >&2; exit 2 ;;
esac
out="${CARGO_TARGET_DIR:-target}"
app="$out/$profile/Chasm Native.app"
contents="$app/Contents"
version=$(awk -F '"' '/^version *=/ {print $2; exit}' desktop/Cargo.toml)

build=(cargo build --locked -p chasm-desktop --target-dir "$out")
if [[ $profile == release ]]; then build+=(--release); fi
"${build[@]}"

mkdir -p "$contents/MacOS" "$contents/Resources"
install -m 755 "$out/$profile/chasm-desktop" "$contents/MacOS/Chasm"
cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Chasm Native</string>
    <key>CFBundleExecutable</key><string>Chasm</string>
    <key>CFBundleIconFile</key><string>Chasm.icns</string>
    <key>CFBundleIdentifier</key><string>org.guaka.chasm.native</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>NSCameraUseContinuityCameraDeviceType</key><true/>
    <key>NSCameraUsageDescription</key><string>Use the camera as a live video layer in Chasm when you start it.</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$contents/Info.plist"

icons="$out/$profile/Chasm.iconset"
mkdir -p "$icons"
for size in 16 32 128 256 512; do
    base="$icons/icon_${size}x$size"
    sips -Z "$size" desktop/Chasm.png --out "$base.png" >/dev/null
    sips -Z "$((size * 2))" desktop/Chasm.png --out "$base@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$contents/Resources/Chasm.icns"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
echo "Built $app"
