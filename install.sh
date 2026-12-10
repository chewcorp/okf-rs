#!/bin/sh
# Install the okf binary from a chewcorp/okf-rs GitHub release and check its
# SHA-256. Usage: install.sh [tag]   (default: latest release)
# Env: OKF_INSTALL_DIR (default ~/.local/bin). The repository is private, so
# this uses `gh` when it is logged in, else curl with GH_TOKEN or GITHUB_TOKEN.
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

if command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; then
  if [ "$tag" = latest ]; then
    gh release download --repo "$repo" --dir "$tmp" --pattern "$asset" --pattern SHA256SUMS
  else
    gh release download "$tag" --repo "$repo" --dir "$tmp" --pattern "$asset" --pattern SHA256SUMS
  fi
else
  token=${GH_TOKEN:-${GITHUB_TOKEN:-}}
  [ -n "$token" ] || { echo "okf install: log in with gh, or set GH_TOKEN" >&2; exit 1; }
  api=https://api.github.com/repos/$repo/releases
  if [ "$tag" = latest ]; then url=$api/latest; else url=$api/tags/$tag; fi
  release=$(curl -fsSL -H "Authorization: Bearer $token" "$url")
  for name in "$asset" SHA256SUMS; do
    id=$(printf '%s\n' "$release" | tr -d '\n' | sed 's/},/}\n/g' | grep "\"name\": *\"$name\"" | sed -n 's/.*"url": *"[^"]*\/assets\/\([0-9]*\)".*/\1/p' | head -n 1)
    [ -n "$id" ] || { echo "okf install: $name not in release $tag" >&2; exit 1; }
    curl -fsSL -H "Authorization: Bearer $token" -H "Accept: application/octet-stream" \
      -o "$tmp/$name" "$api/assets/$id"
  done
fi

cd "$tmp"
grep " $asset\$" SHA256SUMS > want
if command -v sha256sum >/dev/null 2>&1; then sha256sum -c want; else shasum -a 256 -c want; fi
mkdir -p "$dir"
install -m 0755 "$asset" "$dir/okf"
echo "installed $("$dir/okf" --version) to $dir/okf"
