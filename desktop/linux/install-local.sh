#!/usr/bin/env bash
# Compila o cliente 100% nativo em Rust (`cpx-app`) em modo release e instala
# o binário, o ícone e o atalho no menu de aplicativos do usuário (~/.local).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DESKTOP_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

BIN_DIR="${HOME}/.local/bin"
APP_DIR="${HOME}/.local/share/applications"
ICON_DIR="${HOME}/.local/share/icons/hicolor/256x256/apps"

# Se libfontconfig1-dev não estiver instalado, mas libfontconfig.so.1 existir,
# cria um pkg-config temporário para permitir o link sem exigir sudo.
TEMP_FC=""
cleanup() {
    if [[ -n "$TEMP_FC" && -d "$TEMP_FC" ]]; then
        rm -rf "$TEMP_FC"
    fi
}
trap cleanup EXIT

if ! pkg-config --exists fontconfig 2>/dev/null; then
    FC_SO="$(ldconfig -p 2>/dev/null | awk '/libfontconfig\.so\.1 / {print $NF; exit}')"
    if [[ -n "$FC_SO" && -f "$FC_SO" ]]; then
        TEMP_FC="$(mktemp -d)"
        ln -sf "$FC_SO" "$TEMP_FC/libfontconfig.so"
        cat >"$TEMP_FC/fontconfig.pc" <<EOF
Name: Fontconfig
Description: Fontconfig (local shim)
Version: 2.13.1
Libs: -L${TEMP_FC} -lfontconfig
EOF
        export PKG_CONFIG_PATH="${TEMP_FC}${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
        echo "Nota: usando libfontconfig.so.1 do sistema (sem libfontconfig1-dev)."
    else
        echo "Erro: instale libfontconfig1-dev (ex.: sudo apt install libfontconfig1-dev)." >&2
        exit 1
    fi
fi

echo "Compilando CPX Call nativo para Linux (release)..."
cargo build --manifest-path "$DESKTOP_DIR/Cargo.toml" -p cpx-app --release --locked

mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR"
install -m 755 "$DESKTOP_DIR/target/release/cpx-app" "$BIN_DIR/cpx-call"
install -m 644 "$DESKTOP_DIR/icons/icon.png" "$ICON_DIR/cpx-call.png"
sed "s|^Exec=.*|Exec=${BIN_DIR}/cpx-call %u|" \
    "$SCRIPT_DIR/cpx-call.desktop" >"$APP_DIR/cpx-call.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi

echo ""
echo "CPX Call instalado para o seu usuário!"
echo "  Binário : ${BIN_DIR}/cpx-call"
echo "  Menu    : ${APP_DIR}/cpx-call.desktop"
echo "  Rodar   : ${BIN_DIR}/cpx-call (ou procure 'CPX Call' no menu)"
