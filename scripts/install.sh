#!/bin/sh
# Jooy standalone CLI installer for macOS and Linux (`M5-T05`).
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/4lancegao/jooy/main/scripts/install.sh | sh
#   JOOY_VERSION=v0.1.0 JOOY_INSTALL_DIR="$HOME/.local/bin" sh install.sh

set -eu

REPO="${JOOY_GITHUB_REPO:-4lancegao/jooy}"
VERSION="${JOOY_VERSION:-latest}"
INSTALL_DIR="${JOOY_INSTALL_DIR:-$HOME/.local/bin}"
DRY_RUN="${JOOY_INSTALL_DRY_RUN:-0}"

detect_target() {
  os_name="$(uname -s)"
  arch_name="$(uname -m)"

  case "$os_name" in
    Darwin) os_part="apple-darwin" ;;
    Linux)  os_part="unknown-linux-gnu" ;;
    *)
      echo "Unsupported operating system: $os_name" >&2
      exit 1
      ;;
  esac

  case "$arch_name" in
    x86_64|amd64)   arch_part="x86_64" ;;
    arm64|aarch64)  arch_part="aarch64" ;;
    *)
      echo "Unsupported CPU architecture: $arch_name" >&2
      exit 1
      ;;
  esac

  printf '%s-%s' "$arch_part" "$os_part"
}

verify_sha256() {
  archive_file="$1"
  sums_file="$2"
  archive_base="$(basename "$archive_file")"
  expected="$(grep " ${archive_base}\$" "$sums_file" | awk '{print $1}' | head -n 1)"
  if [ -z "$expected" ]; then
    echo "Checksum entry for ${archive_base} not found in SHA256SUMS.txt" >&2
    exit 1
  fi

  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$archive_file" | awk '{print $1}')"
  elif command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "$archive_file" | awk '{print $1}')"
  else
    echo "Neither sha256sum nor shasum is available to verify download integrity" >&2
    exit 1
  fi

  if [ "$actual" != "$expected" ]; then
    echo "SHA-256 mismatch for ${archive_base}: expected ${expected}, got ${actual}" >&2
    exit 1
  fi
}

TARGET="$(detect_target)"
ARCHIVE="jooy-${TARGET}.tar.gz"

if [ "$VERSION" = "latest" ]; then
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
else
  BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
fi

ARCHIVE_URL="${BASE_URL}/${ARCHIVE}"
SUMS_URL="${BASE_URL}/SHA256SUMS.txt"

if [ "$DRY_RUN" = "1" ]; then
  printf 'target=%s\narchive_url=%s\ninstall_dir=%s\n' "$TARGET" "$ARCHIVE_URL" "$INSTALL_DIR"
  exit 0
fi

TMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

echo "Downloading Jooy CLI (${TARGET}) from ${ARCHIVE_URL}..."
curl -fsSL "$ARCHIVE_URL" -o "${TMP_DIR}/${ARCHIVE}"
curl -fsSL "$SUMS_URL" -o "${TMP_DIR}/SHA256SUMS.txt"

verify_sha256 "${TMP_DIR}/${ARCHIVE}" "${TMP_DIR}/SHA256SUMS.txt"

mkdir -p "$INSTALL_DIR"
tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "$TMP_DIR"
install -m 0755 "${TMP_DIR}/jooy" "${INSTALL_DIR}/jooy"

echo "Installed jooy -> ${INSTALL_DIR}/jooy"
case ":${PATH:-}:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    echo "Add ${INSTALL_DIR} to your PATH:"
    echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    ;;
esac
