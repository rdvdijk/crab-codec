#!/usr/bin/env bash
# Builds the tests for Windows, and runs them on the Windows that this WSL belongs to.
#
# Needs: sudo apt install gcc-mingw-w64-x86-64
#        rustup target add x86_64-pc-windows-gnu
#
# The programs run from a new folder in the temporary folder of Windows, which is removed at the
# end, because Windows programs reach the files of WSL only through a slow network path.
set -euo pipefail
cd "$(dirname "$0")/../.."

build=(cargo test --quiet --workspace --exclude crab-fuzz --exclude crab-bench --locked
    --target x86_64-pc-windows-gnu --target-dir target/windows --no-run --message-format json)
programs=$("${build[@]}" | python3 -c '
import json, sys
for line in sys.stdin:
    message = json.loads(line)
    if message.get("executable"):
        print("test" if message["profile"]["test"] else "crab", message["executable"], sep="\t")
')

# Started from a Linux folder, cmd.exe warns that it does not support such paths.
temporary=$(cd /mnt/c && cmd.exe /d /c 'echo %TEMP%' | tr -d '\r')
folder=$(mktemp -d "$(wslpath -u "$temporary")/crab-test-XXXXXX")
trap 'cd / && rm -rf "$folder"' EXIT
cp -r testdata "$folder"
tests=()
while IFS=$'\t' read -r kind path; do
    if [[ $kind == crab ]]; then
        cp "$path" "$folder/crab.exe"
    else
        cp "$path" "$folder"
        tests+=("$(basename "$path")")
    fi
done <<<"$programs"

cd "$folder"
export CRAB_TEST_FOLDER=$folder WSLENV=CRAB_TEST_FOLDER/p
failed=0
for test in "${tests[@]}"; do
    echo "== $test"
    "./$test" "$@" </dev/null || failed=1
done
exit "$failed"
