#!/bin/sh
set -eu

fail() {
  printf 'yoke 安装失败：%s\n' "$1" >&2
  exit 1
}

download() {
  curl -q -fsSL --proto '=https' --proto-redir '=https' --connect-timeout 10 "$@"
}

release_assets() {
  case "$system" in
    Darwin)
      count=$(plutil -extract assets raw -expect array -o - "$1") || return 1
      index=0
      while [ "$index" -lt "$count" ]; do
        name=$(plutil -extract "assets.$index.name" raw -expect string -o - "$1") || return 1
        address=$(plutil -extract "assets.$index.browser_download_url" raw -expect string -o - "$1") || return 1
        printf '%s\t%s\n' "$name" "$address"
        index=$((index + 1))
      done
      ;;
    Linux)
      python3 - "$1" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as release:
    assets = json.load(release)["assets"]

for asset in assets:
    name, address = asset["name"], asset["browser_download_url"]
    if not all(isinstance(value, str) and value and not any(c in value for c in "\t\r\n")
               for value in (name, address)):
        sys.exit("Invalid release asset metadata")
    print(name, address, sep="\t")
PY
      ;;
  esac
}

main() {
  system=$(uname -s)
  arch=$(uname -m)
  if [ "$system:$arch" = Darwin:x86_64 ] &&
    [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
    arch=arm64
  fi
  case "$system:$arch" in
    Darwin:arm64)
      target=aarch64-apple-darwin
      set -- shasum -a 256
      ;;
    Linux:x86_64)
      command -v python3 >/dev/null || fail 'Linux 安装脚本需要 python3。'
      target=x86_64-unknown-linux-gnu
      set -- sha256sum
      ;;
    *) fail "$system/$arch 暂无预编译包，请按 README 从源码编译。" ;;
  esac

  releases=https://github.com/Liripo/yoke/releases
  bin_dir="${HOME:?}/.local/bin"
  mkdir -p "$bin_dir"
  scratch=$(mktemp -d "$bin_dir/.yoke-install.XXXXXX")
  trap 'rm -rf "$scratch"' EXIT
  trap 'exit 1' HUP INT TERM

  metadata="$scratch/release.json"
  download --max-time 30 -o "$metadata" https://api.github.com/repos/Liripo/yoke/releases/latest ||
    fail "无法读取最新发布。请检查 $releases。"
  assets="$scratch/assets.tsv"
  release_assets "$metadata" > "$assets" || fail '无法读取发布文件列表。'
  archive=
  while IFS="$(printf '\t')" read -r name address; do
    case "$name" in
      yoke-cli-*-"$target".tar.gz)
        [ -z "$archive" ] || fail "发现多个 $target 安装包，请到发布页面选择。"
        archive=$name
        url=$address
        ;;
    esac
  done < "$assets"
  [ -n "$archive" ] || fail "最新发布暂无 $target 安装包，请按 README 从源码编译。"
  case "$url" in
    "$releases"/download/*/"$archive") ;;
    *) fail '安装包下载地址无效。' ;;
  esac

  printf '正在下载 %s\n' "$archive"
  download --max-time 600 -o "$scratch/package.tar.gz" "$url" || fail '无法下载安装包。'
  download --max-time 30 -o "$scratch/package.sha256" "$url.sha256" || fail '无法下载 SHA-256 校验文件。'
  read -r expected name < "$scratch/package.sha256" || fail '无法读取 SHA-256 校验文件。'
  actual=$("$@" "$scratch/package.tar.gz") || fail '无法计算安装包的 SHA-256。'
  if [ "$name" != "$archive" ] || [ "$expected" != "${actual%% *}" ]; then
    fail '安装包的 SHA-256 校验失败。'
  fi

  destination="$bin_dir/yoke"
  [ ! -d "$destination" ] || fail "$destination 是目录，请另选安装路径。"
  tar -xOzf "$scratch/package.tar.gz" yoke > "$scratch/yoke" || fail '无法解压 yoke。'
  chmod 755 "$scratch/yoke"
  mv -f "$scratch/yoke" "$destination"
  printf '已安装到 %s\n' "$destination"
  if [ "$(command -v yoke || true)" != "$destination" ]; then
    printf '将 %s 放在 PATH 前面，或直接运行上面的路径。\n' "$bin_dir"
  fi
}

main
