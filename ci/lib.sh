# shellcheck shell=bash
# Sourced by the ci/ scripts (each one a job of .github/workflows/*.yml, run the same way on GitHub
# and here by ci/local.sh). Moves to the checkout's root and gives:
#   need <tool...>     stops (exit 127) with one clear message naming every tool not on the PATH
#   os                 windows | macos | linux
#   jobs               the parallel jobs for native builds: $JOBS, else the CPU count
#   tmp                scratch space: $RUNNER_TEMP on GitHub, else build/ci-tmp
#   firmware_source <ref>   the firmware source (the tests' cross-checks) in $tmp, at a branch or
#                      a commit, as STRISO_FW_DIR; optional: on a failure the tests skip
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
FIRMWARE_REPO="${FIRMWARE_REPO:-aidin-foroughi/striso-control-firmware}"
need() {
  local t missing=()
  for t in "$@"; do command -v "$t" > /dev/null 2>&1 || missing+=("$t"); done
  [ ${#missing[@]} -eq 0 ] && return 0
  echo "ci: missing tool(s) on the PATH: ${missing[*]} (a runner image update may have dropped them: install them in the workflow's setup)" >&2
  if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error::missing tool(s): ${missing[*]}"; fi
  exit 127
}
# shellcheck disable=SC2034 # for the sourcing scripts
case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) os=windows ;; Darwin) os=macos ;; *) os=linux ;; esac
# shellcheck disable=SC2034 # for the sourcing scripts
jobs="${JOBS:-$( (nproc || sysctl -n hw.ncpu) 2> /dev/null || echo 4)}"
export CMAKE_BUILD_PARALLEL_LEVEL="$jobs"
tmp="${RUNNER_TEMP:-$PWD/build/ci-tmp}"
mkdir -p "$tmp"
firmware_source() { # <branch | commit>   FIRMWARE_SOURCE: the repository to fetch it from (default GitHub's)
  local d="$tmp/striso-control-firmware" src="${FIRMWARE_SOURCE:-https://github.com/$FIRMWARE_REPO.git}"
  rm -rf "$d"
  if git init --quiet "$d" && git -C "$d" fetch --quiet --depth 1 "$src" "$1" &&
    git -C "$d" checkout --quiet FETCH_HEAD; then
    export STRISO_FW_DIR="$d"
    echo "firmware source: $1 ($(git -C "$d" rev-parse --short HEAD))"
  else
    echo "firmware source: none (the cross-checks skip)"
  fi
}
