#!/usr/bin/env bash
# Install the OptimFROG encoder into tools/codecs/bin/ofr.
#
# OptimFROG is closed source and its site has no valid HTTPS certificate. The
# checksum pins the file first downloaded on 2026-12-27. It detects later
# changes, but does not prove that the original file is trustworthy.
set -euo pipefail

version=5100
sha256=d45079f8121918acda221c062943facca9bddb8680e5055508add077d69751f4
name=OptimFROG_Linux_x64_$version
url=http://losslessaudio.org/Downloads/A1C0/$version/Linux/$name.zip

if [[ $(uname -sm) != "Linux x86_64" ]]; then
    echo "this OptimFROG build only runs on x86-64 Linux" >&2
    exit 1
fi
for tool in curl sha256sum unzip; do
    command -v "$tool" >/dev/null || { echo "missing required tool: $tool" >&2; exit 1; }
done

bin=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/bin
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

curl -fsSL --retry 3 -o "$work/ofr.zip" "$url"
echo "$sha256  $work/ofr.zip" | sha256sum --check --quiet
unzip -q "$work/ofr.zip" -d "$work"

mkdir -p "$bin"
install -m 755 "$work/$name/ofr" "$bin/ofr"
echo "installed $bin/ofr"
