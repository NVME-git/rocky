#!/bin/sh
# Rocky one-liner installer (Linux x86_64/arm64, macOS x86_64/arm64)
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/NVME-git/rocky/main/scripts/install.sh | sh
#
# Environment overrides:
#   ROCKY_VERSION=v0.1.0          (default: latest GitHub release)
#   ROCKY_INSTALL_DIR=~/.local/bin

set -eu

REPO="NVME-git/rocky"
INSTALL_DIR="${ROCKY_INSTALL_DIR:-$HOME/.local/bin}"

say() {
  printf '  \033[1;32m✓\033[0m %s\n' "$*"
}

info() {
  printf '  \033[0;36m·\033[0m %s\n' "$*"
}

err() {
  printf '  \033[1;31m✗\033[0m %s\n' "$*" >&2
  exit 1
}

need_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    err "Required command '$1' not found. Please install it and try again."
  fi
}

need_cmd uname
need_cmd mktemp

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Linux)
    case "$ARCH" in
      x86_64|amd64)   ARTIFACT="rocky-linux-x64" ;;
      aarch64|arm64)  ARTIFACT="rocky-linux-arm64" ;;
      *) err "Unsupported Linux architecture: $ARCH (try: cargo install --git https://github.com/$REPO)" ;;
    esac
    ;;
  Darwin)
    case "$ARCH" in
      x86_64|amd64)   ARTIFACT="rocky-macos-x64" ;;
      arm64|aarch64)  ARTIFACT="rocky-macos-arm64" ;;
      *) err "Unsupported macOS architecture: $ARCH" ;;
    esac
    ;;
  *)
    err "Unsupported OS: $OS (on Windows, download rocky-windows-x64.exe from https://github.com/$REPO/releases)"
    ;;
esac

download() {
  url="$1"
  dest="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$url" -o "$dest"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$dest" "$url"
  else
    err "Neither 'curl' nor 'wget' found. Please install one and retry."
  fi
}

VERSION="${ROCKY_VERSION:-latest}"
if [ "$VERSION" = "latest" ]; then
  BASE_URL="https://github.com/$REPO/releases/latest/download"
else
  BASE_URL="https://github.com/$REPO/releases/download/$VERSION"
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT INT TERM

info "Downloading $ARTIFACT ($VERSION)..."
if ! download "$BASE_URL/$ARTIFACT" "$TMP_DIR/$ARTIFACT"; then
  err "Failed to download $BASE_URL/$ARTIFACT (if no release binary exists yet for your platform, run: cargo install --git https://github.com/$REPO)"
fi

if [ "${ROCKY_SKIP_VERIFY:-0}" != "1" ]; then
  if ! download "$BASE_URL/$ARTIFACT.sha256" "$TMP_DIR/$ARTIFACT.sha256" 2>/dev/null; then
    err "Failed to download $BASE_URL/$ARTIFACT.sha256 (set ROCKY_SKIP_VERIFY=1 to bypass checksum verification)"
  fi
  info "Verifying SHA-256 checksum..."
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$TMP_DIR" && sha256sum -c "$ARTIFACT.sha256" >/dev/null 2>&1) || err "SHA-256 checksum verification failed!"
    say "SHA-256 checksum verified"
  elif command -v shasum >/dev/null 2>&1; then
    (cd "$TMP_DIR" && shasum -a 256 -c "$ARTIFACT.sha256" >/dev/null 2>&1) || err "SHA-256 checksum verification failed!"
    say "SHA-256 checksum verified"
  else
    err "Neither 'sha256sum' nor 'shasum' found — cannot verify SHA-256 checksum (set ROCKY_SKIP_VERIFY=1 to bypass)"
  fi
fi

mkdir -p "$INSTALL_DIR"
chmod +x "$TMP_DIR/$ARTIFACT"
cp "$TMP_DIR/$ARTIFACT" "$INSTALL_DIR/.rocky.tmp.$$"
chmod +x "$INSTALL_DIR/.rocky.tmp.$$"
mv "$INSTALL_DIR/.rocky.tmp.$$" "$INSTALL_DIR/rocky"

say "Installed rocky to $INSTALL_DIR/rocky"

case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    printf '\n  \033[1;33m!\033[0m Add %s to your PATH:\n' "$INSTALL_DIR"
    # shellcheck disable=SC2016
    printf '    export PATH="%s:$PATH"\n' "$INSTALL_DIR"
    ;;
esac

printf '\n  Next step — inside any git repo, run:\n'
printf '    \033[1mrocky install all\033[0m\n\n'
