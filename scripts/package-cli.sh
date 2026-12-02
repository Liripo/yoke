#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
  echo 'Usage: bash scripts/package-cli.sh <binary> [output-directory]' >&2
  exit 2
fi

binary=$1
output_dir=${2:-dist}
if [[ "$binary" != /* ]]; then
  binary="$PWD/$binary"
fi

case $(uname -s) in
  Darwin)
    case $(lipo -archs "$binary") in
      arm64) target=aarch64-apple-darwin ;;
      x86_64) target=x86_64-apple-darwin ;;
      *) echo 'Expected an arm64 or x86_64 macOS binary.' >&2; exit 2 ;;
    esac
    checksum=(shasum -a 256)
    ;;
  Linux)
    if [[ $(uname -m) != x86_64 ]]; then
      echo 'Expected an x86_64 Linux host.' >&2
      exit 2
    fi
    target=x86_64-unknown-linux-gnu
    checksum=(sha256sum)
    ;;
  *) echo 'Expected a macOS or Linux host.' >&2; exit 2 ;;
esac

read -r program version <<< "$("$binary" --version)"
if [[ "$program" != yoke || ! "$version" =~ ^[0-9][0-9A-Za-z.+-]*$ ]]; then
  echo "Expected yoke <version> from $binary --version." >&2
  exit 2
fi

asset="yoke-cli-$version-$target.tar.gz"
repo=$(cd "$(dirname "$0")/.." && pwd)
stage=$(mktemp -d "${TMPDIR:-/tmp}/yoke-package.XXXXXX")
trap 'rm -rf "$stage"' EXIT
install -m 755 "$binary" "$stage/yoke"
install -m 644 "$repo/LICENSE" "$repo/THIRD-PARTY-NOTICES" "$stage/"
members=(yoke LICENSE THIRD-PARTY-NOTICES)
if [[ "$target" == *-apple-darwin ]]; then
  install -m 644 "$repo/ui/desktop/shadcn/LICENSE-APACHE" "$stage/LICENSE-APACHE"
  members+=(LICENSE-APACHE)
fi
COPYFILE_DISABLE=1 tar -czf "$stage/$asset" -C "$stage" "${members[@]}"
(cd "$stage" && "${checksum[@]}" "$asset" > "$asset.sha256")

mkdir -p "$output_dir"
mv "$stage/$asset" "$stage/$asset.sha256" "$output_dir/"
printf '%s\n' "$output_dir/$asset" "$output_dir/$asset.sha256"
