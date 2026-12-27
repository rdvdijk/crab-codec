#!/usr/bin/env bash
# Build Monkey's Audio from its official source into tools/codecs/bin/mac.
set -euo pipefail

version=1373
sha256=5d63001d69690e5f9459d319efe294ad53c8e3c51ab4352483d5e2cf3b500e65
url=https://monkeysaudio.com/files/MAC_${version}_SDK.zip

for tool in curl sha256sum unzip cmake c++; do
    command -v "$tool" >/dev/null || { echo "missing required tool: $tool" >&2; exit 1; }
done

bin=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/bin
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

curl -fsSL --retry 3 -o "$work/mac.zip" "$url"
echo "$sha256  $work/mac.zip" | sha256sum --check --quiet
unzip -q "$work/mac.zip" -d "$work/src"

# With the default shared build, the installed program cannot find libMAC.
cmake -S "$work/src" -B "$work/build" -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED=OFF >/dev/null
cmake --build "$work/build" --parallel "$(nproc)" >"$work/build.log" 2>&1 || {
    tail -n 40 "$work/build.log" >&2
    exit 1
}

mkdir -p "$bin"
install -m 755 "$work/build/mac" "$bin/mac"
echo "installed $bin/mac"
