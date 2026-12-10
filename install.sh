#!/bin/sh
# Install the okf binary from a chewcorp/okf-rs GitHub release and check its
# SHA-256. Usage: install.sh [tag]   (default: latest release)
# Env: OKF_INSTALL_DIR (default ~/.local/bin).
set -eu

repo=chewcorp/okf-rs
tag=${1:-latest}
dir=${OKF_INSTALL_DIR:-$HOME/.local/bin}

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) target=x86_64-unknown-linux-musl ;;
  Linux-aarch64 | Linux-arm64) target=aarch64-unknown-linux-musl ;;
  Darwin-arm64) target=aarch64-apple-darwin ;;
  Darwin-x86_64) target=x86_64-apple-darwin ;;
  *) echo "okf install: unsupported platform $(uname -s)-$(uname -m)" >&2; exit 1 ;;
esac
asset=okf-$target

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

if [ "$tag" = latest ]; then base=https://github.com/$repo/releases/latest/download
else base=https://github.com/$repo/releases/download/$tag; fi
for name in "$asset" SHA256SUMS; do
  curl -fsSL -o "$tmp/$name" "$base/$name"
done

(
  cd "$tmp"
  grep " $asset\$" SHA256SUMS > want || { echo "okf install: $asset not in SHA256SUMS" >&2; exit 1; }
  if command -v sha256sum >/dev/null 2>&1; then sha256sum -c want; else shasum -a 256 -c want; fi
)
mkdir -p "$dir"
install -m 0755 "$tmp/$asset" "$dir/okf"
echo "installed $("$dir/okf" --version) to $dir/okf"
case ":$PATH:" in *":$dir:"*) ;; *) echo "okf install: add $dir to PATH to run okf by name" >&2 ;; esac
