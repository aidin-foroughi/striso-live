# shellcheck shell=bash
# Sourced by the ci/ scripts (each one a job of .github/workflows/*.yml, run the same way on GitHub
# and here by ci/local.sh). ci/common.sh, the start every repository's shares (ioquay's, at
# ci/common.pin): moves to the checkout's root; os, jobs (also as CMAKE_BUILD_PARALLEL_LEVEL), need.
# And:
#   setup_tools_macos  the tools the workflows install (need takes them as the runner's): Python
#                      for the release (actions/setup-python)
#   tmp                scratch space: $RUNNER_TEMP on GitHub, else build/ci-tmp
#   firmware_source <ref>   the firmware source (the tests' cross-checks) in $tmp, at a branch or
#                      a commit, as STRISO_FW_DIR; optional: on a failure the tests skip
# shellcheck source=ci/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
# shellcheck disable=SC2034 # read by need
setup_tools_macos="python"
FIRMWARE_REPO="${FIRMWARE_REPO:-aidin-foroughi/striso-control-firmware}"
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
