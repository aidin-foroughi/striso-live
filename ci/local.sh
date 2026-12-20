#!/usr/bin/env bash
# Runs the jobs of .github/workflows/*.yml on the commit checked out here, before a push: the same
# ci/<job>.sh scripts GitHub runs, each in its own clean clone of the commit.
#   Windows jobs   on this machine, when it is Windows (JOBS=4; the smoke run never opens an audio
#                  device: --no-audio)
#   macOS jobs     on this machine when it is a Mac, else on the Mac named by `git config ci.mac`
#                  (an ssh host): the commit goes there with git push (to a bare repository in
#                  ~/ci-work), never as a copy of files; Rust there is rustup's (~/.cargo/bin); gh
#                  gets this machine's token for the run (stdin)
#   Linux jobs     in Docker on this machine (ci/linux.Dockerfile: the ubuntu-24.04 runner's OS with
#                  what the app job installs), on 4 CPUs of their own (--cpuset-cpus)
# Every job runs at once, each in a clone in `git config ci.work` (default ~/.cache/ci-work)/
# <repo>/<job> (kept between runs, build/ and target/ too; --fresh removes it); submodules come
# from their URLs, as on GitHub. Logs: <ci.work>/logs/<repo>-<commit>/. Uncommitted changes are not
# in the run. A job that this machine cannot run ends SKIPPED (exit 77), which is not a pass: the
# summary says so.
#
# SIGNING=true signs the builds of the app and release jobs (tool/sign.sh) with the credentials from
# fnox (the profile `git config ci.fnox-profile`, default "signing"; the Mac's jobs get them on ssh's
# stdin, never on a command line or in a file); the virtual jobs run unsigned.
#
# Usage: ci/local.sh [--fresh] [<job>...]
#   jobs: app-windows app-macos app-linux virtual-windows virtual-macos (default: these five)
#         release-windows release-macos (the release workflow's builds; by name, or when HEAD is
#         tagged v*); the release job itself publishes, so it runs only on GitHub
#   The virtual jobs take ci/virtual.sh's FIRMWARE_TAG, FIRMWARE_COMMIT, FIRMWARE_ZIP and
#   FIRMWARE_SOURCE (a firmware commit not pushed yet: its local CI's zip and a repository that
#   has it); the Mac's job gets FIRMWARE_ZIP_MAC and FIRMWARE_SOURCE_MAC as those (paths there).
# Exit status: 0 when every job passed.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
url="$(git remote get-url origin 2> /dev/null || echo "$root")"
name="$(basename "${url%.git}")"
commit="$(git rev-parse HEAD)"
fresh=0
if [ "${1:-}" = --fresh ]; then fresh=1; shift; fi
all=(app-windows app-macos app-linux virtual-windows virtual-macos release-windows release-macos)
want=("$@")
if [ ${#want[@]} -eq 0 ]; then
  want=(app-windows app-macos app-linux virtual-windows virtual-macos)
  if git describe --exact-match --tags --match 'v*' HEAD > /dev/null 2>&1; then want+=(release-windows release-macos); fi
fi
for j in "${want[@]}"; do
  case " ${all[*]} " in *" $j "*) ;; *) echo "ci/local.sh: no job $j (jobs: ${all[*]})" >&2; exit 2 ;; esac
done
wants() { case " ${want[*]} " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }

signing="${SIGNING:-false}"
unset SIGNING
fnox_profile="$(git config --get ci.fnox-profile || echo signing)"
# the Mac's credentials (tool/sign.sh; Windows' come through fnox exec as they are)
sign_vars_macos=(MACOS_CERTIFICATE_P12_BASE64 MACOS_CERTIFICATE_PASSWORD MACOS_SIGNING_IDENTITY MACOS_NOTARY_APPLE_ID MACOS_NOTARY_TEAM_ID MACOS_NOTARY_PASSWORD)
if [ "$signing" = true ]; then
  # shellcheck source=/dev/null # (this PC's fnox: the age key unlocked for each call)
  . "$HOME/.config/fnox/fnox.bash"
fi
# shellcheck disable=SC2329 # run by the jobs
signed() { # <job> <command...>: the app and release jobs with SIGNING and the credentials from fnox, when asked
  local j="$1"
  shift
  case "$signing:$j" in
  true:app-* | true:release-*) fnox -P "$fnox_profile" --no-defaults exec -- env SIGNING=true "$@" ;;
  *) "$@" ;;
  esac
}
# shellcheck disable=SC2329 # run by mac_job
sign_lines() { # <job>: the Mac's credentials as NAME=value lines, for ssh's stdin
  case "$signing:$1" in
  true:app-* | true:release-*)
    fnox -P "$fnox_profile" --no-defaults exec -- bash -c 'for v in "$@"; do printf "%s=%s\n" "$v" "${!v:-}"; done' _ "${sign_vars_macos[@]}"
    echo SIGNING=true
    ;;
  esac
}

work="$(git config --get ci.work || echo "$HOME/.cache/ci-work")"
logs="$work/logs/$name-${commit:0:12}"
mkdir -p "$logs"
rm -f "$logs"/*.status
if ! git diff --quiet --ignore-submodules=dirty HEAD --; then
  echo "ci/local.sh: uncommitted changes are not in this run (it tests ${commit:0:12})" >&2
fi
case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) os=windows ;; Darwin) os=macos ;; *) os=linux ;; esac
# Windows' OpenSSH (its agent holds the keys), not Git Bash's
if [ "$os" = windows ]; then ssh_cmd=/c/Windows/System32/OpenSSH/ssh.exe; else ssh_cmd=ssh; fi
trap 'kill 0 2> /dev/null' INT TERM

# the clean clone of the commit for a job: <work>/<repo>/<job>
# shellcheck disable=SC2329 # run by the jobs
sync_clone() { # <clone>
  local c="$1"
  [ "$fresh" = 0 ] || rm -rf "$c"
  [ -d "$c/.git" ] || git clone --quiet --no-checkout "$root" "$c"
  git -C "$c" config core.autocrlf false
  git -C "$c" fetch --quiet --force --tags "$root" "$commit"
  git -C "$c" checkout --quiet --force --detach "$commit"
  git -C "$c" submodule --quiet sync --recursive
  git -C "$c" submodule --quiet update --init --recursive --force
  git -C "$c" clean -ffdxq -e /build -e /target
  git -C "$c" submodule --quiet foreach --recursive git clean -ffdxq
}

# job <name> <command...>: its output in <logs>/<name>.log, result and time in <logs>/<name>.status
job() {
  local j="$1" t0 rc=0
  shift
  wants "$j" || return 0
  t0=$(date +%s)
  echo "  $j: started ($logs/$j.log)"
  # in the background and waited for: set -e stays on in it (a `cmd || rc=$?` would turn it off)
  "$@" > "$logs/$j.log" 2>&1 &
  wait $! || rc=$?
  echo "$rc $(($(date +%s) - t0))" > "$logs/$j.status"
  case "$rc" in 0) echo "  $j: passed" ;; 77) echo "  $j: SKIPPED (see its log)" ;; *) echo "  $j: FAILED (exit $rc)" ;; esac
}

# shellcheck disable=SC2329 # run by job
windows_job() { # <job> <script>
  local c="$work/$name/$1"
  sync_clone "$c"
  (cd "$c" && JOBS=4 signed "$1" bash "$2")
}

# the Linux image: the runner's OS with what the app job installs (built once per Dockerfile)
image="$name-ci-linux:$(git rev-parse "$commit:ci/linux.Dockerfile" 2> /dev/null | cut -c1-12)"
# shellcheck disable=SC2329 # run by job
linux_job() { # <job> <script> <cpus>: the script in the job's clone, in the image
  local c="$work/$name/$1" path
  sync_clone "$c"
  if ! docker image inspect "$image" > /dev/null 2>&1; then
    git show "$commit:ci/linux.Dockerfile" | docker build -t "$image" - > "$logs/image-linux.log" 2>&1 ||
      { echo "the image $image did not build: see $logs/image-linux.log" >&2; return 1; }
  fi
  path="$(cd "$c" && { pwd -W 2> /dev/null || pwd; })"
  # (cargo's registry and git checkouts kept between runs in volumes)
  MSYS_NO_PATHCONV=1 docker run --rm --cpuset-cpus="$3" -e JOBS=4 -e CI=true \
    -v "$name-ci-cargo:/opt/cargo/registry" -v "$name-ci-cargo-git:/opt/cargo/git" -v "$path:/src" -w /src "$image" "$2"
}

# shellcheck disable=SC2329 # run by job
mac_job() { # <job> <script>
  if [ "$os" = macos ]; then
    local c="$work/$name/$1"
    sync_clone "$c"
    (cd "$c" && JOBS=4 "$2")
    return
  fi
  local mac token
  mac="$(git config --get ci.mac)" || { echo "no Mac: set one with git config ci.mac <ssh host>" >&2; return 2; }
  token="$(gh auth token)"
  "$ssh_cmd" -o BatchMode=yes "$mac" "mkdir -p ci-work && { [ -d ci-work/$name.git ] || git init --quiet --bare ci-work/$name.git; }"
  GIT_SSH_COMMAND="$ssh_cmd" git push --quiet --force "$mac:ci-work/$name.git" "$commit:refs/heads/ci/$1" '+refs/tags/*:refs/tags/*'
  # the token is the line after `read`, on stdin: never on a command line or in a file
  # shellcheck disable=SC2087 # expanded here on purpose (names, versions), the rest quoted for the Mac
  # (each `read` takes the line after its own: the token after the first, then the credentials)
  {
    echo 'IFS= read -r GH_TOKEN'
    echo "$token"
    echo 'while IFS= read -r l && [ "$l" != __end__ ]; do export "${l?}"; done'
    sign_lines "$1"
    echo __end__
    cat << EOF
export GH_TOKEN
set -euo pipefail
export PATH="\$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:\$PATH" JOBS=4
export FIRMWARE_TAG="${FIRMWARE_TAG:-}" FIRMWARE_COMMIT="${FIRMWARE_COMMIT:-}" FIRMWARE_ZIP="${FIRMWARE_ZIP_MAC:-}" FIRMWARE_SOURCE="${FIRMWARE_SOURCE_MAC:-}"
c="ci-work/$name/$1"
[ "$fresh" = 0 ] || rm -rf "\$c"
mkdir -p "ci-work/$name"
[ -d "\$c/.git" ] || git clone --quiet --no-checkout "ci-work/$name.git" "\$c"
cd "\$c"
git fetch --quiet --force --tags origin "ci/$1"
git checkout --quiet --force --detach "$commit"
git submodule --quiet sync --recursive
git submodule --quiet update --init --recursive --force
git clean -ffdxq -e /build -e /target
git submodule --quiet foreach --recursive git clean -ffdxq
"$2"
EOF
  } | "$ssh_cmd" -o BatchMode=yes "$mac" bash -s
}

echo "ci/local.sh: ${commit:0:12}, clones in $work/$name"
t_start=$(date +%s)
if [ "$os" = windows ]; then
  job app-windows windows_job app-windows ci/app.sh &
  job virtual-windows windows_job virtual-windows ci/virtual.sh &
  job release-windows windows_job release-windows ci/release_build.sh &
else
  for j in app-windows virtual-windows release-windows; do
    if wants "$j"; then echo "no Windows here: $j not run" > "$logs/$j.log"; echo "2 0" > "$logs/$j.status"; fi
  done
fi
job app-macos mac_job app-macos ci/app.sh &
job app-linux linux_job app-linux ci/app.sh 0-3 &
job virtual-macos mac_job virtual-macos ci/virtual.sh &
job release-macos mac_job release-macos ci/release_build.sh &
wait

echo
printf '%-16s %-8s %s\n' job result time
failed=0
for j in "${all[@]}"; do
  wants "$j" || continue
  read -r rc secs < "$logs/$j.status" || { rc=1 secs=0; }
  case "$rc" in 0) r=passed ;; 77) r=SKIPPED failed=1 ;; *) r=FAILED failed=1 ;; esac
  printf '%-16s %-8s %dm%02ds\n' "$j" "$r" $((secs / 60)) $((secs % 60))
done
total=$(($(date +%s) - t_start))
echo "${commit:0:12}: $([ $failed = 0 ] && echo 'every job passed' || echo 'NOT every job passed') in $((total / 60))m$((total % 60))s; logs in $logs"
exit "$failed"
