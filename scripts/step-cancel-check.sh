#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
#
# Navigating away from, or closing, a loading STEP file must not leave the
# tessellation helper running. Private Xvfb + private bus. Needs a build with
# --features step-occt (COSMIC_EXT_PREVIEWER_BIN) and BIG_STEP=<slow file>.
# Prints the child/helper counts at each stage; helpers must read 0 after.
set -uo pipefail
if [[ ${NAV_INNER:-} != 1 ]]; then exec dbus-run-session -- env NAV_INNER=1 "$0" "$@"; fi
BIN=${COSMIC_EXT_PREVIEWER_BIN:-$(cd "$(dirname "$0")/.." && pwd)/target/release/cosmic-ext-previewer}
BIG=${BIG_STEP:?set BIG_STEP to a STEP file that takes several seconds to load}
SMALL=$(cd "$(dirname "$0")/.." && pwd)/tests/fixtures/mesh/box.step
NUM=""; for n in $(seq 64 160); do [[ -e /tmp/.X11-unix/X$n ]] && continue; Xvfb ":$n" -nolisten tcp -noreset -screen 0 900x700x24 >/dev/null 2>&1 & XV=$!; sleep 1; [[ -e /tmp/.X11-unix/X$n ]] && { NUM=$n; break; }; done
env -u WAYLAND_DISPLAY DISPLAY=":$NUM" "$BIN" --dbus-service >/dev/null 2>&1 & SVC=$!
for _ in $(seq 50); do gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus --method org.freedesktop.DBus.NameHasOwner io.github.prestonbrown.cosmic-ext-previewer 2>/dev/null | grep -Fq '(true,)' && break; sleep 0.1; done
show() { gdbus call --session --timeout 3 --dest io.github.prestonbrown.cosmic-ext-previewer --object-path /io/github/prestonbrown/cosmic_ext_previewer --method io.github.prestonbrown.cosmic_ext_previewer1.ShowFile "\"file://$1\"" '""' >/dev/null; }
helpers() { ls -l /proc/*/exe 2>/dev/null | grep -c memfd; }
echo "helpers before: $(helpers)"
show "$BIG"; sleep 4
echo "svc children while big file loads: $(pgrep -P $SVC | wc -l), memfd helpers: $(helpers)"
show "$SMALL"; sleep 2
echo "after navigating to small file: children $(pgrep -P $SVC | wc -l), memfd helpers: $(helpers)"
show "$BIG"; sleep 4
echo "big again: children $(pgrep -P $SVC | wc -l), helpers $(helpers)"
show "$BIG"; sleep 2   # same file again toggles the window closed
kill -0 $SVC 2>/dev/null && echo "service still alive" || echo "service exited"
echo "after closing window mid-load: memfd helpers: $(helpers)"
kill $SVC 2>/dev/null; kill $XV 2>/dev/null; wait 2>/dev/null
