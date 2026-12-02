#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 || $# -gt 3 || $(uname -s) != Darwin ]]; then
  echo 'Usage on macOS: bash scripts/package-macos.sh <cli|gui> <binary> [output-directory]' >&2
  exit 2
fi

variant=$1
binary=$2
output_dir=${3:-dist}
case "$variant" in
  cli) exec bash "$(dirname "$0")/package-cli.sh" "$binary" "$output_dir" ;;
  gui) ;;
  *) echo "Unknown package variant: $variant" >&2; exit 2 ;;
esac

if [[ "$binary" != /* ]]; then
  binary="$PWD/$binary"
fi
case $(lipo -archs "$binary") in
  arm64) arch=aarch64 ;;
  x86_64) arch=x86_64 ;;
  *) echo 'Expected an arm64 or x86_64 macOS binary.' >&2; exit 2 ;;
esac

executable=yoke-desktop
read -r program version <<< "$("$binary" --version)"
if [[ "$program" != "$executable" || ! "$version" =~ ^[0-9][0-9A-Za-z.+-]*$ ]]; then
  echo "Expected $executable <version> from $binary --version." >&2
  exit 2
fi

stage=$(mktemp -d "${TMPDIR:-/tmp}/yoke-package.XXXXXX")
trap 'rm -rf "$stage"' EXIT

asset="Yoke_${version}_${arch}.dmg"
repo=$(cd "$(dirname "$0")/.." && pwd)
bundle_id=$(plutil -extract id raw -o - "$repo/nsh.json")
short_version=${version%%[-+]*}
disk="$stage/disk"
app="$disk/Yoke.app"
iconset="$stage/Yoke.iconset"
resources="$app/Contents/Resources"
licenses="$resources/licenses/shadcn-nsh"
shadcn="$repo/ui/desktop/shadcn"
mkdir -p "$app/Contents/MacOS" "$licenses" "$iconset"
install -m 755 "$binary" "$app/Contents/MacOS/$executable"
install -m 644 "$repo/LICENSE" "$repo/THIRD-PARTY-NOTICES" "$resources/"
install -m 644 "$shadcn/LICENSE" "$shadcn/LICENSE-APACHE" "$shadcn/NOTICE" "$licenses/"

for size in 16 32 128 256 512; do
  double=$((size * 2))
  sips -z "$size" "$size" "$repo/assets/yoke-brand-mark.png" \
    --out "$iconset/icon_${size}x${size}.png" >/dev/null
  sips -z "$double" "$double" "$repo/assets/yoke-brand-mark.png" \
    --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$resources/Yoke.icns"

plist="$app/Contents/Info.plist"
plutil -create xml1 "$plist"
plutil -insert CFBundleIdentifier -string "$bundle_id" "$plist"
plutil -insert CFBundleName -string Yoke "$plist"
plutil -insert CFBundleExecutable -string "$executable" "$plist"
plutil -insert CFBundlePackageType -string APPL "$plist"
plutil -insert CFBundleIconFile -string Yoke.icns "$plist"
plutil -insert CFBundleShortVersionString -string "$short_version" "$plist"
plutil -insert CFBundleVersion -string "$short_version" "$plist"

codesign --force --sign - "$app"
codesign --verify --strict "$app"
ln -s /Applications "$disk/Applications"
hdiutil create -volname Yoke -srcfolder "$disk" -format UDZO "$stage/$asset"

(cd "$stage" && shasum -a 256 "$asset" > "$asset.sha256")
mkdir -p "$output_dir"
mv "$stage/$asset" "$stage/$asset.sha256" "$output_dir/"
printf '%s\n' "$output_dir/$asset" "$output_dir/$asset.sha256"
