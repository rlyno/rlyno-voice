#!/bin/bash
# RLYNO-Voice installer for macOS (Apple Silicon).
#
#   curl -fsSL https://raw.githubusercontent.com/rlyno/rlyno-voice/main/scripts/install.sh | bash
#
# Downloads the latest release, copies RLYNO-Voice.app into /Applications (or ~/Applications when
# /Applications isn't writable), and opens it. Because curl doesn't mark the download as coming from
# the internet, macOS doesn't ask for the extra "Open Anyway" permission afterwards.
set -euo pipefail

APP="RLYNO-Voice.app"
URL="${RLYNO_VOICE_DMG_URL:-https://github.com/rlyno/rlyno-voice/releases/latest/download/RLYNO-Voice-macOS.dmg}"

say()  { printf '\033[1;36m==>\033[0m %s\n' "$*"; }
fail() { printf '\033[1;31mError:\033[0m %s\n' "$*" >&2; exit 1; }

[ "$(uname -s)" = "Darwin" ] || fail "This installer is for macOS. On Windows, use install.ps1."
[ "$(uname -m)" = "arm64" ] || fail "RLYNO-Voice needs an Apple Silicon Mac (M1 or later). Intel Macs aren't supported yet."

TMP="$(mktemp -d)"
MNT="$TMP/mnt"
cleanup() {
  hdiutil detach "$MNT" -quiet >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

say "Downloading RLYNO-Voice…"
curl -fL --progress-bar -o "$TMP/RLYNO-Voice.dmg" "$URL" || fail "Download failed. Check your internet connection and try again."

say "Opening the disk image…"
mkdir -p "$MNT"
hdiutil attach "$TMP/RLYNO-Voice.dmg" -nobrowse -readonly -quiet -mountpoint "$MNT" || fail "Couldn't open the downloaded file."
[ -d "$MNT/$APP" ] || fail "$APP wasn't found inside the download."

DEST="${RLYNO_VOICE_DEST:-/Applications}"
if [ ! -w "$DEST" ]; then
  DEST="$HOME/Applications"
  mkdir -p "$DEST"
fi

if pgrep -xq "rlyno-voice"; then
  say "Closing the running copy of RLYNO-Voice…"
  osascript -e 'quit app "RLYNO-Voice"' >/dev/null 2>&1 || true
  sleep 2
fi

say "Installing to $DEST…"
rm -rf "${DEST:?}/$APP"
ditto "$MNT/$APP" "$DEST/$APP"
# Belt and braces: clear any quarantine flag so the first launch needs no extra approval.
xattr -dr com.apple.quarantine "$DEST/$APP" 2>/dev/null || true

VERSION="$(defaults read "$DEST/$APP/Contents/Info" CFBundleShortVersionString 2>/dev/null || echo "")"
if [ -n "${RLYNO_VOICE_NO_OPEN:-}" ]; then
  say "RLYNO-Voice ${VERSION:+$VERSION }is installed in $DEST."
else
  say "RLYNO-Voice ${VERSION:+$VERSION }is installed. Opening it now…"
  open "$DEST/$APP"
fi
