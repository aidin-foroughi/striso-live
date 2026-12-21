# shellcheck shell=bash
# Sourced by the ci/ scripts (each one a job of .github/workflows/*.yml, run the same way on GitHub
# and here by ci/local.sh). ci/common.sh, the start every repository's shares (ioquay's, at
# ci/common.pin): moves to the checkout's root; os, jobs (also as CMAKE_BUILD_PARALLEL_LEVEL), need.
# And:
#   setup_tools_macos  the tools the workflows install (need takes them as the runner's): Python
#                      for the release (actions/setup-python)
#   tmp                scratch space: $RUNNER_TEMP on GitHub, else build/ci-tmp
#   firmware_source <commit>   the firmware source (the tests' cross-checks) in $tmp, at a commit
#                      (ci/firmware.pin's, or a zip's), as STRISO_FW_DIR; a failure fails the job
#   run_example <package> <example>   runs a crate's example and checks what it prints against
#                      crates/<package>/examples/<example>.expected: each of its lines (but blanks and
#                      #s) an extended regular expression a line of the output matches, in order
# shellcheck source=ci/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
# shellcheck disable=SC2034 # read by need
setup_tools_macos="python"
FIRMWARE_REPO="${FIRMWARE_REPO:-aidin-foroughi/striso-control-firmware}"
export CMAKE_BUILD_PARALLEL_LEVEL="$jobs"
tmp="${RUNNER_TEMP:-$PWD/build/ci-tmp}"
mkdir -p "$tmp"
firmware_source() { # <commit>   FIRMWARE_SOURCE: the repository to fetch it from (default GitHub's)
  local d="$tmp/striso-control-firmware" src="${FIRMWARE_SOURCE:-https://github.com/$FIRMWARE_REPO.git}"
  rm -rf "$d"
  if git init --quiet "$d" && git -C "$d" fetch --quiet --depth 1 "$src" "$1" &&
    git -C "$d" checkout --quiet FETCH_HEAD; then
    export STRISO_FW_DIR="$d"
    echo "firmware source: $1 ($(git -C "$d" rev-parse --short HEAD))"
  else
    echo "ci: the firmware source at $1 could not be fetched from $src" >&2
    exit 1
  fi
}

run_example() { # <package> <example>
  local out want="crates/$1/examples/$2.expected"
  out="$(cargo run --locked -j "$jobs" -q -p "$1" --example "$2")" || { echo "ci: example $2 failed" >&2; return 1; }
  printf '%s\n' "$out"
  printf '%s\n' "$out" | tr -d '\r' | awk -v want="$want" '
    BEGIN { while ((getline p < want) > 0) { sub(/\r$/, "", p); if (p != "" && p !~ /^#/) pats[n++] = p } }
    i < n && $0 ~ pats[i] { i++ }
    END { if (i < n) { printf "ci: example output: no line matches %s (%s)\n", pats[i], want > "/dev/stderr"; exit 1 } }'
}
