#!/usr/bin/env bash
# The passthrough bit for bit: the self-test's passthrough digest (every simulated pull's output and
# the passthrough's state after it, selftest.c) of a commit's native/striso_audio against the
# working tree's, both built here by the same compiler on the working tree's ioquay. A change to
# sa_core.c meant to keep the sound must keep the digest; run it on each platform the library ships
# on (the digest is the compiler's and the libm's, so it is compared, never stored).
# Usage: tool/bit_exact.sh [<commit>]   (default HEAD; a commit that has the digest)
# Exit status: 0 the same, 1 different, 2 a build or a self-test run failed.
set -euo pipefail
cd "$(dirname "$0")/.."
base="${1:-HEAD}"
root="$(pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/base" "$work/scratch"
git archive "$base" native/striso_audio | tar -x -C "$work/base"

digest_of() { # <source dir> <build dir>: the digest line of its self-test
  local exe
  cmake -S "$1" -B "$2" -DCMAKE_BUILD_TYPE=Release -DIOQ_DIR="$root/native/striso_audio/third_party/ioquay" > "$2.log" 2>&1 &&
    cmake --build "$2" --config Release -j 4 >> "$2.log" 2>&1 || { tail -20 "$2.log" >&2; exit 2; }
  exe="$(ls "$2"/Release/striso_audio_check.exe "$2"/striso_audio_check 2> /dev/null | head -1)"
  [ -n "$exe" ] || { echo "no striso_audio_check in $2" >&2; exit 2; }
  "$exe" --selftest "$work/scratch" | grep '^passthrough digest' || { echo "$1: no passthrough digest (a commit before it?)" >&2; exit 2; }
}

was="$(digest_of "$work/base/native/striso_audio" "$work/build-base")"
now="$(digest_of "$root/native/striso_audio" "$work/build-now")"
echo "$base:         $was"
echo "working tree: $now"
[ "$was" = "$now" ] && echo "bit-exact: the same" && exit 0
echo "bit-exact: DIFFERENT" >&2
exit 1
