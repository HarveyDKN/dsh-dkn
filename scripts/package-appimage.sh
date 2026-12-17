#!/usr/bin/env bash
# Compila DSH DKN y empaqueta el instalador como AppImage.
#
# Requisitos: Rust, webkit2gtk4.1-devel, gtk3-devel, curl, mksquashfs y FUSE
# para ejecutar AppImages (en Fedora: sudo dnf install webkit2gtk4.1-devel gtk3-devel fuse fuse-libs).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
BIN="$TARGET_DIR/release/dsh-dkn"
WORK="$ROOT/.cache/appimage"
APPDIR="$WORK/DSH-DKN.AppDir"
OUT="$ROOT/dist/DSH-DKN-$VERSION-x86_64.AppImage"
TOOL_DIR="$ROOT/.cache/tools"
TOOL="$TOOL_DIR/squashfs-root/AppRun"

log() { printf '\033[1;31m▸\033[0m %s\n' "$*"; }

log "Compilando DSH DKN $VERSION…"
(cd "$ROOT" && cargo build --release)

log "Preparando AppDir…"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" \
         "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
         "$APPDIR/usr/share/icons/hicolor/256x256/apps"

install -m 0755 "$BIN" "$APPDIR/usr/bin/dsh-dkn"
install -m 0644 "$ROOT/assets/dsh-dkn.svg" "$APPDIR/dsh-dkn.svg"
install -m 0644 "$ROOT/assets/dsh-dkn.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/dsh-dkn.svg"
install -m 0644 "$ROOT/assets/dsh-dkn-256.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/dsh-dkn.png"
install -m 0644 "$ROOT/assets/dsh-dkn-256.png" "$APPDIR/.DirIcon"
install -m 0644 "$ROOT/packaging/AppRun" "$APPDIR/AppRun"
chmod 0755 "$APPDIR/AppRun"
sed "s/@VERSION@/$VERSION/g" "$ROOT/packaging/dsh-dkn.desktop" > "$APPDIR/dsh-dkn.desktop"
cp "$APPDIR/dsh-dkn.desktop" "$APPDIR/usr/share/applications/dsh-dkn.desktop"

if [[ ! -x "$TOOL" ]]; then
  log "Descargando appimagetool…"
  mkdir -p "$TOOL_DIR"
  curl -fsSL -o "$TOOL_DIR/appimagetool-x86_64.AppImage" \
    https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
  chmod +x "$TOOL_DIR/appimagetool-x86_64.AppImage"
  (cd "$TOOL_DIR" && ./appimagetool-x86_64.AppImage --appimage-extract >/dev/null)
fi

log "Empaquetando AppImage…"
mkdir -p "$ROOT/dist"
rm -f "$OUT"
ARCH=x86_64 "$TOOL" --no-appstream "$APPDIR" "$OUT"
chmod 0755 "$OUT"
(cd "$ROOT/dist" && sha256sum "$(basename "$OUT")" > SHA256SUMS)

log "Listo: $OUT"
ls -lh "$OUT"
