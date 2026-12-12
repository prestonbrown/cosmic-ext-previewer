#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
#
# Builds <name>-<version>-<arch>.AppImage from a release binary
# (built with --features step-occt) and the host's GStreamer and libheif.
# The STEP helper is embedded in the binary and runs from an in-memory file,
# so it needs nothing in the AppDir.
#
# usage: appimage/build-appimage.sh <out-dir>
# env:   BIN          the binary (default target/release/<name>)
#        LINUXDEPLOY  linuxdeploy (default: linuxdeploy-<arch>.AppImage on PATH)
#        APPIMAGETOOL appimagetool (default: appimagetool on PATH)

set -euo pipefail

REPO=$(cd "$(dirname "$0")/.." && pwd)
OUT=$(realpath -m "${1:?usage: $0 <out-dir>}")
ARCH=$(uname -m)
APPID=io.github.prestonbrown.cosmic-ext-previewer
NAME=cosmic-ext-previewer
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO/Cargo.toml" | head -1)
BIN=${BIN:-$REPO/target/release/$NAME}
LINUXDEPLOY=${LINUXDEPLOY:-linuxdeploy-$ARCH.AppImage}
APPIMAGETOOL=${APPIMAGETOOL:-appimagetool}
MULTIARCH=/usr/lib/$ARCH-linux-gnu

[[ -x $BIN ]] || { echo "FAIL: build first: $BIN" >&2; exit 1; }

# The GStreamer plugins playbin needs for the common formats: containers,
# the free decoders, gst-libav for H.264/H.265/AAC, and the audio sinks.
GST_PLUGINS=(
  coreelements typefindfunctions playback app autodetect volume pbtypes
  videoconvertscale audioconvert audioresample audioparsers
  matroska isomp4 ogg avi wavparse flac id3demux apetag
  vpx aom opus opusparse vorbis theora mpg123 videoparsersbad libav
  pulseaudio alsa
)

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
APPDIR=$WORK/AppDir
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/lib/gstreamer-1.0" \
  "$APPDIR/usr/lib/gstreamer1.0/gstreamer-1.0" "$APPDIR/usr/lib/libheif/plugins"

install -m0755 "$BIN" "$APPDIR/usr/bin/$NAME"
for p in "${GST_PLUGINS[@]}"; do
  install -m0644 "$MULTIARCH/gstreamer-1.0/libgst$p.so" "$APPDIR/usr/lib/gstreamer-1.0/"
done
install -m0755 "$MULTIARCH/gstreamer1.0/gstreamer-1.0/gst-plugin-scanner" \
  "$APPDIR/usr/lib/gstreamer1.0/gstreamer-1.0/"
install -m0644 "$MULTIARCH/libheif/plugins/libheif-libde265.so" \
  "$MULTIARCH/libheif/plugins/libheif-aomdec.so" "$APPDIR/usr/lib/libheif/plugins/"
install -Dm0644 "$REPO/res/$APPID.xml" "$APPDIR/usr/share/mime/packages/$APPID.xml"
install -Dm0644 "$REPO/flatpak/$APPID.metainfo.xml" "$APPDIR/usr/share/metainfo/$APPID.appdata.xml"
install -Dm0644 -t "$APPDIR/usr/share/licenses/$NAME" "$REPO/LICENSE" "$REPO/THIRD-PARTY.md"
sed "s|^Icon=.*|Icon=$APPID|" "$REPO/res/$APPID.desktop" >"$WORK/$APPID.desktop"

"$LINUXDEPLOY" --appdir "$APPDIR" \
  --executable "$APPDIR/usr/bin/$NAME" \
  --deploy-deps-only "$APPDIR/usr/lib/gstreamer-1.0" \
  --deploy-deps-only "$APPDIR/usr/lib/gstreamer1.0/gstreamer-1.0" \
  --deploy-deps-only "$APPDIR/usr/lib/libheif/plugins" \
  --desktop-file "$WORK/$APPID.desktop" \
  --icon-file "$REPO/appimage/$APPID.svg" \
  --custom-apprun "$REPO/appimage/AppRun"

mkdir -p "$OUT"
TARGET=$OUT/$NAME-$VERSION-$ARCH.AppImage
ARCH=$ARCH "$APPIMAGETOOL" --no-appstream "$APPDIR" "$TARGET"
ls -l "$TARGET"
