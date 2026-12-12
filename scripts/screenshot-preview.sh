#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
#
# Headless screenshot of the previewer showing one file: a private Xvfb
# display inside a fresh dbus-run-session, so the caller's display and
# session bus are never touched. The window is opened through the D-Bus
# service path (ShowFile), whose opaque backing works on Xvfb's visuals.
#
# usage: screenshot-preview.sh <file> <out.png> [settle-seconds]

set -euo pipefail

if [[ $# -lt 2 ]]; then
  echo "usage: $0 <file> <out.png> [settle-seconds]" >&2
  exit 2
fi
for tool in dbus-run-session gdbus Xvfb import; do
  command -v "$tool" >/dev/null || { echo "FAIL: required tool not found: $tool" >&2; exit 1; }
done

if [[ ${SHOT_INNER:-} != 1 ]]; then
  exec dbus-run-session -- env SHOT_INNER=1 "$0" "$@"
fi

REPO=$(cd "$(dirname "$0")/.." && pwd)
BIN=${COSMIC_EXT_PREVIEWER_BIN:-$REPO/target/release/cosmic-ext-previewer}
[[ -x $BIN ]] || { echo "FAIL: build first: $BIN" >&2; exit 1; }
FILE=$(realpath "$1")
OUT=$(realpath -m "$2")
SETTLE=${3:-4}

WORK=$(mktemp -d)
APP=""
XVFB=""
cleanup() {
  [[ -n $APP ]] && kill "$APP" 2>/dev/null || true
  [[ -n $XVFB ]] && kill "$XVFB" 2>/dev/null || true
  wait 2>/dev/null || true
  rm -rf "$WORK"
}
trap cleanup EXIT

NUM=""
for n in $(seq 64 160); do
  [[ -e /tmp/.X11-unix/X$n ]] && continue
  Xvfb ":$n" -nolisten tcp -noreset -screen 0 900x700x24 >"$WORK/xvfb.log" 2>&1 &
  XVFB=$!
  for _ in $(seq 1 100); do
    [[ -e /tmp/.X11-unix/X$n ]] && { NUM=$n; break; }
    kill -0 "$XVFB" 2>/dev/null || break
    sleep 0.05
  done
  [[ -n $NUM ]] && break
done
[[ -n $NUM ]] || { echo "FAIL: no private Xvfb display" >&2; exit 1; }

env -u WAYLAND_DISPLAY -u X_PRIVILEGED_WAYLAND_SOCKET DISPLAY=":$NUM" \
  "$BIN" --dbus-service >"$WORK/app.log" 2>&1 &
APP=$!
for _ in $(seq 1 50); do
  gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.NameHasOwner io.github.prestonbrown.cosmic-ext-previewer 2>/dev/null |
    grep -Fq '(true,)' && break
  sleep 0.1
done
gdbus call --session --timeout 3 --dest io.github.prestonbrown.cosmic-ext-previewer \
  --object-path /io/github/prestonbrown/cosmic_ext_previewer \
  --method io.github.prestonbrown.cosmic_ext_previewer1.ShowFile "\"file://$FILE\"" '""' >/dev/null
sleep "$SETTLE"
kill -0 "$APP" 2>/dev/null || { echo "FAIL: previewer exited" >&2; cat "$WORK/app.log" >&2; exit 1; }
DISPLAY=":$NUM" import -window root "$OUT"
echo "wrote $OUT"
