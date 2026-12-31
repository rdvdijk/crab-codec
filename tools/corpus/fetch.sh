#!/usr/bin/env bash
set -euo pipefail

usage() {
    cat <<'USAGE'
Download the CRAB test corpus into corpus/ and verify every file.

Usage: tools/corpus/fetch.sh [options] [tuning|heldout|independent|testbench|concerts]...

With no set named, all except the concerts are fetched, which need another
10 GB. Verified files are skipped and interrupted downloads resume, so it is
safe to run this again at any time.

Options:
  --check      verify the files already present; download nothing
  --list       show the selected files with their size and licence
  --jobs N     parallel downloads (default 4)
  --help       show this text
USAGE
}

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
manifest=$root/tools/corpus/manifest.tsv
dest=$root/corpus
mode=fetch
jobs=4
sets=()

while (($#)); do
    case $1 in
        --check) mode=check ;;
        --list) mode=list ;;
        --jobs)
            jobs=${2:-}
            [[ $jobs =~ ^[1-9][0-9]*$ ]] || { echo "--jobs needs a positive number" >&2; exit 2; }
            shift
            ;;
        --help) usage; exit 0 ;;
        tuning | heldout | independent | testbench | concerts) sets+=("$1") ;;
        *) echo "unknown argument: $1" >&2; usage >&2; exit 2 ;;
    esac
    shift
done
((${#sets[@]})) || sets=(tuning heldout independent testbench)

for tool in curl sha1sum awk xargs; do
    command -v "$tool" >/dev/null || { echo "missing required tool: $tool" >&2; exit 1; }
done

rows() {
    awk -F '\t' -v sets=" ${sets[*]} " '!/^#/ && index(sets, " " $1 " ")' "$manifest"
}

verified() {
    [[ -f $1 ]] && [[ $(sha1sum <"$1") == "$2  -" ]]
}

handle() {
    local sha1 path url file part
    IFS=$'\t' read -r _ _ _ _ sha1 _ path url <<<"$1"
    file=$dest/$path
    part=$file.part

    if verified "$file" "$sha1"; then
        echo "ok       $path"
        return
    fi
    if [[ $mode == check ]]; then
        if [[ -f $file ]]; then echo "CORRUPT  $path"; else echo "MISSING  $path"; fi
        return 1
    fi

    mkdir -p "$(dirname "$file")"
    # A finished .part left by an interrupted run would make curl request an empty range and fail.
    if ! verified "$part" "$sha1"; then
        if ! curl --fail --location --silent --show-error \
            --connect-timeout 30 --speed-limit 1024 --speed-time 60 \
            --retry 5 --retry-delay 5 --retry-all-errors \
            --continue-at - --output "$part" "$url"; then
            echo "FAILED   $path (run again to resume)"
            return 1
        fi
        if ! verified "$part" "$sha1"; then
            rm -f "$part"
            echo "CHANGED  $path (does not match the manifest, discarded)"
            return 1
        fi
    fi
    mv "$part" "$file"
    echo "fetched  $path"
}

if [[ $mode == list ]]; then
    rows | awk -F '\t' '
        { printf "%7.1f MB  %-16s %s\n", $6 / 1e6, $3, $7; total += $6 }
        END { printf "%7.1f MB  total, %d files\n", total / 1e6, NR }'
    exit
fi

export -f handle verified
export dest mode
if rows | tr '\n' '\0' | xargs -0 -P "$jobs" -I{} bash -c 'handle "$1"' _ {}; then
    echo "All files are present and verified."
else
    echo "Some files are missing or invalid, see above." >&2
    exit 1
fi
