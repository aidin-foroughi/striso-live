#!/usr/bin/env bash
# Runs the jobs of .github/workflows/*.yml on the commit checked out here, before a push: the same
# ci/<job>.sh scripts GitHub runs, each in its own clean clone of the commit (ci/local_lib.sh: the
# run's folders, the slots, the Mac, the machine's queue; any number of runs at once).
#   Windows jobs   on this machine, when it is Windows (the smoke run never opens an audio device:
#                  --no-audio)
#   macOS jobs     on this machine when it is a Mac, else on the Mac named by `git config ci.mac`;
#                  Rust there is rustup's (~/.cargo/bin); gh gets this machine's token for the run
#                  (on ssh's stdin)
#   Linux jobs     in Docker on this machine (ci/linux.Dockerfile: the ubuntu-24.04 runner's OS with
#                  what the app job installs), on their lane's 4 CPUs ($CI_DOCKER_ARGS); cargo's
#                  registry and git checkouts kept in Docker volumes of the job's slot
# A slot keeps build/ and target/ (later builds are incremental).
#
# SIGNING=true signs the builds of the app and release jobs (tool/sign.sh) with the credentials from
# fnox (the profile `git config ci.fnox-profile`, default "signing"; the Mac's jobs get them on ssh's
# stdin, never on a command line or in a file); the virtual jobs run unsigned.
#
# Usage: ci/local.sh [--fresh] [--affected [<base>] | <job>...]
#   jobs: app-windows app-macos app-linux virtual-windows virtual-macos (default: these five)
#         release-windows release-macos (the release workflow's builds; by name, or when HEAD is
#         tagged v*); the release job itself publishes, so it runs only on GitHub
#   --affected: those of the five whose inputs the commit changes since <base> (default: main's
#         upstream), for iterating; a full run before a push
#   The virtual jobs take ci/virtual.sh's FIRMWARE_TAG, FIRMWARE_COMMIT, FIRMWARE_ZIP and
#   FIRMWARE_SOURCE (a firmware commit not pushed yet: its local CI's zip and a repository that
#   has it); the Mac's job gets FIRMWARE_ZIP_MAC and FIRMWARE_SOURCE_MAC as those (paths there).
# Exit status: 0 when every job passed.
set -euo pipefail
. "$(dirname "$0")/local_lib.sh"
default="app-windows app-macos app-linux virtual-windows virtual-macos"
if git -C "$(dirname "$0")" describe --exact-match --tags --match 'v*' HEAD > /dev/null 2>&1; then
  default="$default release-windows release-macos"
fi
keep="/build /target"
# shellcheck disable=SC2329 # run by ci_affected
ci_changed() { # <job> <base>: the commit changes what the job builds, checks or runs since <base>
  # (the tests read README.md, CHANGELOG.md and ci/release.sh too)
  case "$1" in
  app-*) ci_diff "$2" . ':!docs' ':!tool/hwtest.*' ':!ci/virtual.sh' ':!.github/workflows/virtual-board.yml' ;;
  virtual-*) ci_diff "$2" . ':!docs' ':!tool/hwtest.*' ':!ci/linux.Dockerfile' ':!.github/workflows/striso-live.yml' ;;
  *) return 1 ;; # (release-*: by name)
  esac
}
# (the jobs longest first: the order they queue in)
ci_init "app-macos app-linux app-windows release-macos release-windows virtual-macos virtual-windows" "$default" "$@"

signing="${SIGNING:-false}"
unset SIGNING
fnox_profile="$(git config --get ci.fnox-profile || echo signing)"
# the Mac's credentials (tool/sign.sh; Windows' come through fnox exec as they are)
sign_vars_macos=(MACOS_CERTIFICATE_P12_BASE64 MACOS_CERTIFICATE_PASSWORD MACOS_SIGNING_IDENTITY MACOS_NOTARY_APPLE_ID MACOS_NOTARY_TEAM_ID MACOS_NOTARY_PASSWORD)
if [ "$signing" = true ]; then
  # shellcheck source=/dev/null # (this PC's fnox: the age key unlocked for each call)
  . "$HOME/.config/fnox/fnox.bash"
fi
# shellcheck disable=SC2329 # run by ci_job
signed() { # <job> <command...>: the app and release jobs with SIGNING and the credentials from fnox, when asked
  local j="$1"
  shift
  case "$signing:$j" in
  true:app-* | true:release-*) fnox -P "$fnox_profile" --no-defaults exec -- env SIGNING=true "$@" ;;
  *) "$@" ;;
  esac
}

# shellcheck disable=SC2329 # run by ci_mac
ci_mac_stdin() { # <job>: the Mac script's first lines: gh's token, the signing credentials, the firmware
  local token
  token="$(gh auth token)"
  # each `read` takes the line after its own: the token after the first, then the credentials
  echo 'IFS= read -r GH_TOKEN'
  echo "$token"
  # shellcheck disable=SC2016 # the Mac's
  echo 'while IFS= read -r l && [ "$l" != __end__ ]; do export "${l?}"; done'
  case "$signing:$1" in
  true:app-* | true:release-*)
    # shellcheck disable=SC2016 # fnox's bash's
    fnox -P "$fnox_profile" --no-defaults exec -- bash -c 'for v in "$@"; do printf "%s=%s\n" "$v" "${!v:-}"; done' _ "${sign_vars_macos[@]}"
    echo SIGNING=true
    ;;
  esac
  echo __end__
  echo 'export GH_TOKEN'
  printf 'export FIRMWARE_TAG=%q FIRMWARE_COMMIT=%q FIRMWARE_ZIP=%q FIRMWARE_SOURCE=%q\n' \
    "${FIRMWARE_TAG:-}" "${FIRMWARE_COMMIT:-}" "${FIRMWARE_ZIP_MAC:-}" "${FIRMWARE_SOURCE_MAC:-}"
}

# shellcheck disable=SC2329 # run by ci_job
linux_job() { # <script>: the script in the slot's clone, in the Linux image
  local image path
  # the runner's OS with what the app job installs, built once per Dockerfile; on the lane's CPUs
  image="$name-ci-linux:$(git rev-parse HEAD:ci/linux.Dockerfile | cut -c1-12)"
  docker image inspect "$image" > /dev/null 2>&1 || docker build -t "$image" - < ci/linux.Dockerfile
  path="$(pwd -W 2> /dev/null || pwd)"
  # cargo's registry and git checkouts in volumes of the slot's own (cargo's lock on them is in
  # the container: two containers must not share them)
  # target/ in a volume of the slot's own too: on the PC's folder (Docker Desktop's file sharing)
  # the builds' writes and links were slow, and cargo, its timestamps off, built the dependencies
  # again each run. Only the screenshots (target/screens: the tests' output) on the PC's folder
  mkdir -p target/screens
  # shellcheck disable=SC2086 # (its label and its lane's CPUs, split on spaces)
  MSYS_NO_PATHCONV=1 docker run --rm $CI_DOCKER_ARGS -e JOBS -e CI=true \
    -v "$name-ci-cargo-${slot##*/}:/opt/cargo/registry" -v "$name-ci-cargo-git-${slot##*/}:/opt/cargo/git" \
    -v "$path:/src" -v "$name-ci-target-${slot##*/}:/src/target" -v "$path/target/screens:/src/target/screens" \
    -w /src "$image" "$1"
}

# (in ci_init's order: the longest first)
ci_job app-macos mac ci/app.sh
ci_job app-linux linux linux_job ci/app.sh
ci_job app-windows windows signed app-windows bash ci/app.sh
ci_job release-macos mac ci/release_build.sh
ci_job release-windows windows signed release-windows bash ci/release_build.sh
ci_job virtual-macos mac ci/virtual.sh
ci_job virtual-windows windows bash ci/virtual.sh
wait
ci_summary
