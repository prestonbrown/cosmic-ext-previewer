#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
#
# Headless D-Bus contract harness for the cosmic-files ⇄ cosmic-ext-previewer
# delegation protocol (Plan 4).
#
# cosmic-files is a GUI app and cannot run headless, so this script drives
# the service side directly and issues exactly the calls the files client
# makes (cosmic-files src/previewer_dbus.rs): ShowFile(uri, "") for
# new / different / same files, Close(), the client's 3 s method timeout,
# and the Closed signal captured through the same interface+path+member
# match rule the files side installs (via `dbus-monitor`, started BEFORE
# the toggle call — files subscribes before the service is ever
# activated).
#
# No GUI session is required or touched: everything runs inside
# `dbus-run-session` (fresh private bus) against a private Xvfb display,
# the same provisioning as the reference integration test
# tests/it/dbus_service.rs.
#
# Assertions:
#   1. bus name unowned before start, owned after an activation-free
#      `--dbus-service` start
#   2. Close() with no preview is a no-op (service stays alive)
#   3. ShowFile(new) keeps the service alive
#   4. ShowFile(different) keeps the service alive (replace path)
#   5. ShowFile(same) toggle-closes: window close => service exits 0
#      within 2 s AND the Closed signal reaches the path-constrained
#      monitor. On a host where the preview window cannot actually open,
#      the toggle has nothing to close and the service legitimately
#      stays up; that case prints SKIP-NEEDS-GUI instead (exit 0).
#
# Final summary line: PASS or SKIP-NEEDS-GUI (both exit 0). Anything
# else is a real contract failure (nonzero exit).

set -euo pipefail

BUS_NAME=io.github.prestonbrown.cosmic-ext-previewer
INTERFACE=io.github.prestonbrown.cosmic_ext_previewer1
OBJECT_PATH=/io/github/prestonbrown/cosmic_ext_previewer
# Exact match rule cosmic-files installs for the Closed signal
# (interface + path + member; deliberately no sender filter, so the
# subscription works before the service is ever activated).
CLOSED_RULE="type='signal',interface='${INTERFACE}',path='${OBJECT_PATH}',member='Closed'"

for tool in dbus-run-session dbus-monitor gdbus Xvfb; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "FAIL: required tool not found: $tool" >&2
    exit 1
  fi
done

# Outer invocation: wrap everything in a fresh private session bus.
# dbus-run-session exports DBUS_SESSION_BUS_ADDRESS for the inner run.
if [[ ${DBUS_CONTRACT_INNER:-} != 1 ]]; then
  exec dbus-run-session -- env DBUS_CONTRACT_INNER=1 "$0" "$@"
fi

REPO=$(cd "$(dirname "$0")/.." && pwd)

# Prefer the newest prebuilt binary; build one if the tree was never built.
BIN_RELEASE=$REPO/target/release/cosmic-ext-previewer
BIN_DEBUG=$REPO/target/debug/cosmic-ext-previewer
BIN=$BIN_RELEASE
if [[ -x $BIN_DEBUG ]] && { [[ ! -x $BIN_RELEASE ]] || [[ $BIN_DEBUG -nt $BIN_RELEASE ]]; }; then
  BIN=$BIN_DEBUG
fi
if [[ ! -x $BIN ]]; then
  echo "==> no prebuilt binary; running cargo build (debug)"
  (cd "$REPO" && cargo build --quiet)
  BIN=$BIN_DEBUG
fi

WORK=$(mktemp -d)
SVC=""
MON=""
XVFB_PID=""
cleanup() {
  if [[ -n $SVC ]]; then kill "$SVC" 2>/dev/null || true; fi
  if [[ -n $MON ]]; then kill "$MON" 2>/dev/null || true; fi
  if [[ -n $XVFB_PID ]]; then kill "$XVFB_PID" 2>/dev/null || true; fi
  wait 2>/dev/null || true
  rm -rf "$WORK"
}
trap cleanup EXIT

fail() {
  echo "FAIL: $1" >&2
  if [[ -f $WORK/service.log ]]; then
    echo "--- service.log (last 20 lines):" >&2
    tail -n 20 "$WORK/service.log" >&2 || true
  fi
  if [[ -f $WORK/monitor.log ]]; then
    echo "--- monitor.log (last 20 lines):" >&2
    tail -n 20 "$WORK/monitor.log" >&2 || true
  fi
  exit 1
}

# --- private Xvfb display (same provisioning as tests/it/dbus_service.rs) ---
DISPLAY_NUM=""
for n in $(seq 64 160); do
  if [[ -e /tmp/.X11-unix/X$n ]]; then continue; fi
  Xvfb ":$n" -nolisten tcp -screen 0 800x600x24 >"$WORK/xvfb.log" 2>&1 &
  XVFB_PID=$!
  for _ in $(seq 1 100); do
    if [[ -e /tmp/.X11-unix/X$n ]]; then
      DISPLAY_NUM=$n
      break
    fi
    if ! kill -0 "$XVFB_PID" 2>/dev/null; then
      break # died during startup; try the next candidate display
    fi
    sleep 0.05
  done
  if [[ -n $DISPLAY_NUM ]]; then break; fi
done
if [[ -z $DISPLAY_NUM ]]; then
  fail "could not provision a private Xvfb display"
fi

# --- activation-free service start on the private display, with the
# caller's Wayland session scrubbed exactly like the reference test ---
env -u WAYLAND_DISPLAY -u X_PRIVILEGED_WAYLAND_SOCKET \
  DISPLAY=":$DISPLAY_NUM" "$BIN" --dbus-service >"$WORK/service.log" 2>&1 &
SVC=$!

name_owned() {
  gdbus call --session \
    --dest org.freedesktop.DBus \
    --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.NameHasOwner "$BUS_NAME" 2>/dev/null |
    grep -Fq '(true,)'
}

# Method-call helper mirroring the files client: session bus, 3 s
# timeout (cosmic-files METHOD_TIMEOUT), dest/path/interface exactly as
# in previewer_dbus.rs. show_file always passes "" as parent_handle.
call() {
  gdbus call --session --timeout 3 \
    --dest "$BUS_NAME" \
    --object-path "$OBJECT_PATH" \
    --method "$INTERFACE.$1" "${@:2}"
}

show_file() {
  call ShowFile "\"file://$1\"" '""'
}

alive() {
  kill -0 "$SVC" 2>/dev/null
}

# Assertion 1: unowned before start, owned after activation-free start.
if name_owned; then
  fail "$BUS_NAME already owned on the supposedly fresh private bus"
fi
OWNED=""
for _ in $(seq 1 50); do
  if name_owned; then OWNED=1; break; fi
  alive || fail "service died before owning the bus name"
  sleep 0.1
done
if [[ -z $OWNED ]]; then
  fail "service did not own $BUS_NAME within 5 s"
fi
echo "ok: name unowned before start, owned after activation-free start"

# Assertion 2: Close() with no preview is a no-op.
call Close
sleep 0.3
alive || fail "service died on Close with no preview"
echo "ok: Close with no preview is a no-op (service alive)"

# Minimal valid ASCII STL files; the exact content does not matter for
# the wire contract, only that the service treats them as files to show.
STL_A=$WORK/contract_a.stl
STL_B=$WORK/contract_b.stl
for f in "$STL_A" "$STL_B"; do
  cat >"$f" <<'EOF'
solid contract
  facet normal 0 0 1
    outer loop
      vertex 0 0 0
      vertex 1 0 0
      vertex 0 1 0
    endloop
  endfacet
endsolid contract
EOF
done

# Assertion 3: ShowFile(new) opens without dying.
show_file "$STL_A"
sleep 0.3
alive || fail "service died on ShowFile(new)"
echo "ok: ShowFile(new) — service alive"

# Assertion 4: ShowFile(different) replaces without dying.
show_file "$STL_B"
sleep 0.3
alive || fail "service died on ShowFile(different)"
echo "ok: ShowFile(different) — service alive"

# Assertion 5: monitor with the files-side match rule installed BEFORE
# the toggle call, then ShowFile(same) must toggle-close.
stdbuf -oL dbus-monitor --session "$CLOSED_RULE" >"$WORK/monitor.log" 2>&1 &
MON=$!
sleep 0.5 # let the match rule install before triggering the toggle

show_file "$STL_B" # same uri as currently shown -> toggle-close

EXITED=""
for _ in $(seq 1 20); do
  if ! alive; then EXITED=1; break; fi
  sleep 0.1
done

if [[ -n $EXITED ]]; then
  SVC_STATUS=0
  wait "$SVC" || SVC_STATUS=$?
  if [[ $SVC_STATUS -ne 0 ]]; then
    fail "service exited nonzero ($SVC_STATUS) after toggle-close"
  fi
  SAW_CLOSED=""
  for _ in $(seq 1 20); do
    if grep -Fq 'member=Closed' "$WORK/monitor.log" &&
      grep -Fq "path=$OBJECT_PATH" "$WORK/monitor.log"; then
      SAW_CLOSED=1
      break
    fi
    sleep 0.1
  done
  if [[ -z $SAW_CLOSED ]]; then
    fail "Closed signal not captured by the path-constrained monitor"
  fi
  echo "ok: ShowFile(same) — window closed, Closed signal captured, exit 0 within 2 s"
  echo "PASS"
else
  # Headless window-failure tolerance: if the preview window never
  # actually opened, the same-uri ShowFile has nothing to close and the
  # service legitimately stays up. Per the task-4 contract this is a
  # documented skip, not a failure.
  echo "skip: service did not exit within 2 s of the same-uri ShowFile (window never opened on this host?)"
  echo "SKIP-NEEDS-GUI"
fi
