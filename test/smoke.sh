#!/usr/bin/env bash
# Opens a real window, waits for a frame and a shell prompt, changes a setting and quits.
set -uo pipefail
exe=$1
dir=$(mktemp -d)
export FFS_TRACE=1 FFS_INSTANCE=smoke FFS_CONFIG=$dir/ffs.toml
echo 'background = false' > "$FFS_CONFIG"
"$exe" "$dir" 2> "$dir/log" &
pid=$!

wait_for() {
    for _ in $(seq 120); do
        grep -q "$1" "$dir/log" && return
        kill -0 $pid 2> /dev/null || break
        sleep 0.5
    done
    echo "no \"$1\" in the log:"
    cat "$dir/log"
    kill $pid 2> /dev/null
    exit 1
}
wait_for 'before its first frame'
wait_for 'ffs: prompt'
"$exe" theme nord || exit 1
grep -q 'theme = "nord"' "$FFS_CONFIG" || exit 1
"$exe" quit
wait $pid || { echo "exit code $?"; cat "$dir/log"; exit 1; }
if grep -E 'panicked|GPU lost' "$dir/log"; then exit 1; fi
grep -E 'first frame|prompt' "$dir/log"
