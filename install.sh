#!/bin/sh
# Installs the latest mtop release.
#   curl -fsSL https://raw.githubusercontent.com/chriscorbell/mtop/main/install.sh | sh
# Set MTOP_INSTALL_DIR to choose where it goes.
set -eu

fail() { echo "mtop: $1" >&2; exit 1; }

[ "$(uname -s)" = Darwin ] || fail "this is a macOS program"
# A shell running under Rosetta reports x86_64, so ask the hardware.
[ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] || fail "this needs a Mac with Apple Silicon"

name=mtop-aarch64-apple-darwin.tar.gz
url=https://github.com/chriscorbell/mtop/releases/latest/download
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

curl -fsSL -o "$tmp/$name" "$url/$name" || fail "couldn't download $url/$name"
curl -fsSL -o "$tmp/$name.sha256" "$url/$name.sha256" || fail "couldn't download the checksum"
(cd "$tmp" && shasum -a 256 -c "$name.sha256" >/dev/null 2>&1) || fail "the download is damaged; try again"
tar -xzf "$tmp/$name" -C "$tmp"

if [ -n "${MTOP_INSTALL_DIR:-}" ]; then
  dir=$MTOP_INSTALL_DIR
elif [ -d /usr/local/bin ] && [ -w /usr/local/bin ]; then
  dir=/usr/local/bin
else
  dir=$HOME/.local/bin
fi
mkdir -p "$dir"
install -m 755 "$tmp/mtop" "$dir/mtop"
echo "Installed $("$dir/mtop" --version) in $dir"
case ":$PATH:" in
  *":$dir:"*) ;;
  *) echo "That folder isn't on your PATH yet. Add it with:"
     echo "  echo 'export PATH=\"$dir:\$PATH\"' >> ~/.zshrc" ;;
esac
