#!/bin/bash
# Builds "OSULZER Connect.app" and "OSULZER-Connect-<version>.dmg" on a Mac (also used by the release workflow).
#
#   bash macos/build-mac.sh            universal app (Apple Silicon + Intel)
#   bash macos/build-mac.sh --native   only for this Mac's processor (faster)
#
# Needs: Xcode command line tools (xcode-select --install) and Rust (https://rustup.rs).
# Result: dist/OSULZER Connect.app and dist/OSULZER-Connect-<version>.dmg
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$(pwd)"
APP_NAME="OSULZER Connect"
BIN="osulzer-connect"
VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"(.*)".*/\1/')"
DIST="$ROOT/dist"
APP="$DIST/$APP_NAME.app"
export MACOSX_DEPLOYMENT_TARGET=11.0

if [[ "$(uname)" != "Darwin" ]]; then
    echo "Dieses Skript muss auf einem Mac laufen." >&2
    exit 1
fi
command -v cargo >/dev/null || { echo "Rust fehlt: https://rustup.rs installieren." >&2; exit 1; }
xcode-select -p >/dev/null 2>&1 || { echo "Xcode-Befehlszeilenwerkzeuge fehlen: xcode-select --install" >&2; exit 1; }

if [[ "${1:-}" == "--native" ]]; then
    TARGETS=("$(rustc -vV | sed -n 's/^host: //p')")
else
    TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)
fi

for t in "${TARGETS[@]}"; do
    rustup target add "$t" >/dev/null
    echo "==> Baue für $t"
    cargo build --release --target "$t"
done

echo "==> Erzeuge $APP_NAME.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
# one program: the window, `ctl` and `mcp` are its subcommands
for b in "$BIN"; do
    if [[ ${#TARGETS[@]} -gt 1 ]]; then
        lipo -create -output "$APP/Contents/MacOS/$b" \
            "target/aarch64-apple-darwin/release/$b" "target/x86_64-apple-darwin/release/$b"
    else
        cp "target/${TARGETS[0]}/release/$b" "$APP/Contents/MacOS/$b"
    fi
    chmod +x "$APP/Contents/MacOS/$b"
done
sed "s/__VERSION__/$VERSION/g" macos/Info.plist > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

# icon: every size macOS asks for, from the 1024 px picture
ICONSET="$DIST/AppIcon.iconset"
rm -rf "$ICONSET"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
    sips -z $s $s macos/icon-1024.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
    d=$((s * 2))
    sips -z $d $d macos/icon-1024.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$ICONSET"

# Signature: with a Developer ID (export SIGN_ID="Developer ID Application: …") the app is
# signed properly; otherwise ad hoc, which is enough to run it on this and other Macs
# (they open it the first time via right-click → Öffnen).
SIGN_ID="${SIGN_ID:--}"
echo "==> Signiere (${SIGN_ID})"
if [[ "$SIGN_ID" == "-" ]]; then
    codesign --force --deep --sign - "$APP"
else
    codesign --force --deep --options runtime --timestamp --sign "$SIGN_ID" "$APP"
fi
codesign --verify --deep --strict "$APP"

echo "==> Erzeuge Installationsdatei (.dmg)"
DMG="$DIST/OSULZER-Connect-$VERSION.dmg"
STAGE="$DIST/dmg-stage"
rm -rf "$STAGE" "$DMG"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Programme"
hdiutil create -volname "$APP_NAME" -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null
rm -rf "$STAGE"

# Optional notarisation (no warning at all on other Macs), needs an Apple developer account:
#   export NOTARY_PROFILE=<name from: xcrun notarytool store-credentials>
if [[ -n "${NOTARY_PROFILE:-}" && "$SIGN_ID" != "-" ]]; then
    echo "==> Notarisiere"
    codesign --sign "$SIGN_ID" --timestamp "$DMG"
    xcrun notarytool submit "$DMG" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$DMG"
fi

echo
echo "Fertig:"
echo "  $APP"
echo "  $DMG"
