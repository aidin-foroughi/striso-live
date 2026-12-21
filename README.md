# Striso Live (desktop)

The live companion for the Striso board as a desktop app for Windows and macOS (Linux builds
too), in Rust on [GPUI](https://github.com/zed-industries/gpui).

## Install

**macOS** (Apple silicon and Intel), in Terminal:

```
curl -fsSL https://raw.githubusercontent.com/aidin-foroughi/striso-live/main/install-mac.sh | bash
```

**Windows** (x64), in PowerShell:

```
irm https://raw.githubusercontent.com/aidin-foroughi/striso-live/main/install-windows.ps1 | iex
```

Both download the latest release, check its SHA-256, close a running copy, install (macOS:
`/Applications`, or `~/Applications` when that needs sudo; Windows:
`%LOCALAPPDATA%\Programs\Striso Live` with a Start menu shortcut, no admin) and start the app. Run
them again to update.

Or download by hand from the [Releases page](https://github.com/aidin-foroughi/striso-live/releases/latest):
`StrisoLive-<version>-macos.dmg` (open it, drag Striso Live to Applications),
`StrisoLive-<version>-macos.zip`, `StrisoLive-<version>-windows-x64.msi` (per-user installer) or
`StrisoLive-<version>-windows-x64.zip` (portable). `SHA256SUMS.txt` has the checksums. Each has
`THIRD-PARTY-NOTICES.txt`: the software it includes and their licences.

**The builds are not signed.** On macOS the app is signed ad hoc only, so a downloaded copy is
refused on the first double-click: right-click it, choose **Open**, then **Open** again, or run
`xattr -dr com.apple.quarantine "/Applications/Striso Live.app"` (the install script does this).
On Windows SmartScreen may say *Windows protected your PC*: click **More info**, then **Run
anyway**.

The firmware, its build and flash tools are in
[striso-control-firmware](https://github.com/aidin-foroughi/striso-control-firmware) (`tools/`).
**Striso Live needs firmware v2.2.4-338-93 or newer** (`MIN_FIRMWARE`): one that reports its key
layout, settings layout, state and hero knobs (StcG, StcX, StcY, Stcy, StcH). With an older firmware the app connects, reads
the version and stops with *This Striso needs a firmware update* (the version it found, Copy
version, Play Virtual); there is no fallback for older firmware. Virtual loads `striso_virtual`
builds of C API 2, with the same firmware requirement. What changed is in `CHANGELOG.md`.

It shows the playing on the real key layout (pressure, tilt, strikes, motion), browses voices and
presets, edits the live parameters (voice and effects) with undo, mutate and a morph pad, keeps
your own sounds, names chords with roman numerals and a progression strip, highlights scales,
shows what every key does in the Striso's settings mode, and evens out the keys (touch settings,
key equalizer with a live pressure meter and Suggest) and saves those to the board.

USB goes straight to the Striso's console with nusb (WinUSB on Windows, IOKit on macOS, usbfs on
Linux; no browser, no libusb).

## Run it

### Windows

1. Unzip `StrisoLive-<version>-windows-x64.zip` anywhere and run `Striso Live\StrisoLive.exe`.
2. The build is not signed, so SmartScreen may say *Windows protected your PC*: click
   **More info**, then **Run anyway**. Windows remembers it for this file.
3. Plug in the Striso: it connects by itself. Without one, **Play Virtual**: the Striso firmware
   on this computer: it opens the chooser of firmware builds (see Testing without the hardware).

The installer (`StrisoLive-<version>-windows-x64.msi`) installs per user without admin rights
(`%LOCALAPPDATA%\Programs\Striso Live`, a Start menu entry, an entry in Settings > Apps; a newer
version replaces the older one) and gets the same SmartScreen warning. The Flutter 1.3 release's
installer (`windows-setup.exe`) must be uninstalled first; the `.msi` says so.

The Striso's USB interface 2 must use the WinUSB driver (the board asks for it itself; if
Connect says there is no usable driver, the Zadig tool can set WinUSB for *Striso, interface 2*).

### macOS

1. Open `StrisoLive-<version>-macos.dmg` and drag **Striso Live** to Applications (or unzip
   `StrisoLive-<version>-macos.zip` and move **Striso Live.app** there).
2. The app is signed ad hoc only, so Gatekeeper refuses a double-click the first time:
   right-click the app, choose **Open**, then **Open** again. Or in Terminal:
   `xattr -dr com.apple.quarantine "/Applications/Striso Live.app"`.
3. The audio engine is inside the app (`Contents/Frameworks/libstriso_audio.dylib`). The app is not sandboxed: it needs USB and it writes the settings to
   the Striso's update drive in /Volumes.
4. The first time Through PC or Record opens the Striso's input, macOS asks whether Striso Live
   may use audio input (the input counts as a microphone). If you said no: System Settings ›
   Privacy & Security › Microphone, Striso Live on. The ad hoc signature changes with every
   update, so macOS may ask again after one.

### Good to know

- **One program at a time.** Only one program can hold the Striso's interface. If Connect says
  the board is busy, close the other program: a `striso` tool session (the firmware
  repository's board tool) or a flash tool.
- **Connects by itself** when the Striso is on USB: right away at start, 4 s after it is plugged
  in or comes back from a reboot (so a flash tool gets it first), retrying a busy board for 30 s;
  never after you clicked Disconnect (then only the **Striso** segment or **Connect Striso**
  brings it back). **Stop** (Virtual) ends Virtual and leaves the Striso alone.
- **What plays** is the header's **Striso | Virtual** control; the one button next to the status
  ends it (Disconnect, Stop, Cancel). A problem (no Striso, busy, no driver, a build that does not
  load…) shows under the header and on the board with the button that fixes it. The flows are in
  `docs/flows.md`.
- **Your data** lives in `%APPDATA%\Striso Live` (Windows) or
  `~/Library/Application Support/Striso Live` (macOS): `settings.json` (preferences, your sounds,
  morph corners), `logs/striso-live.log` (also in the console drawer) and `backups/` (the board's
  previous settings, saved before every Save to Striso).
- **Errors** never open a native dialog: they go to the console drawer and the log file.

### Through PC and Record

Firmware with USB audio (the board shows up as the input **Striso Synth**: UAC2, 48 kHz stereo,
24 bit) plays its synth through the computer's speakers or interface, no DAW needed. The
headphone jack keeps working at the same time.

- **Through PC** (header, while the Striso plays; off until you turn it on, then remembered): hear the Striso on this computer: its USB audio plays through the computer. Without a Striso session nothing is opened, whatever the toggle says; Virtual has no Through PC (it plays to the output itself). The
  Striso's input plays to the default output, or the one chosen in Setup › Audio. The pip next to
  the toggle is the input level (red at full scale, red when the input is gone, accent while it
  looks); a click opens Setup.
- **Setup › Audio**: input (automatic finds the Striso by its USB IDs VID 0xF055 / PID 0x57C0, else
  by a name with "Striso" in it, never by a stored endpoint id; or pick any input), output, buffer,
  the latency, dropouts, gain (−40 to +6 dB, −6 dB at first), the input meter and the status. On
  Windows: **Exclusive input** (on: the Striso's own 24-bit samples at the device's shortest period;
  off: shared, 10 ms) and **Exclusive output** (on by default for wired outputs: the lowest latency,
  nothing else plays to that output meanwhile; shared with a quiet note when another program holds
  it; Bluetooth outputs always shared; off: always shared). macOS has no exclusive mode.
- **Buffer: Auto (recommended)** or 64 / 128 / 256 / 512 frames per period. Auto starts at 256 on an
  output it does not know, tries a step smaller after 20 s without a dropout (at a quiet moment:
  a change reopens the devices), steps back at the first output-side dropout, and remembers per
  output (its WASAPI endpoint id or Core Audio UID, and the share mode) what played cleanly and
  what did not. It never asks for less than the device's minimum period (Windows reports it; on
  the development PC every USB device's minimum is 3 ms, 144 frames).
- **Latency**: the total through the computer and, under it, its parts: input (half the input's
  wake-up interval and the stream latency the system reports), ring (the passthrough's ring and
  resampler), output (its buffer and the reported stream latency; Core Audio: device + stream
  latency + safety offset), USB (the board's ring before each packet, as it reports it).
- **Dropouts**: how many in the last minute, and where: the board (its ring ran dry, a frame the
  host skipped, a packet not ready: its own counters, console `StcU`, read every 2 s), the input
  (late, or the ring full), the output (late beyond what its buffer bridges, or the ring empty).
  Every dropout is in the console and the log with its time and cause; once a minute the log has
  the callback timing of both devices.
- **Striso buffer** (firmware with `Stct`): the board's own buffer before USB: Auto (the smallest
  that keeps the board at 0 underruns, from 96 frames) or 72 / 96 / 120 / 144. The app sets it on
  every connection.
- A Bluetooth output gets one line, in Setup › Audio and under the header while it plays: "Bluetooth output adds ~200–300 ms; pick a wired output for playing". The latency figure includes what the output device reports for its stream (WASAPI's stream latency; Core Audio's device and stream latency).
- **Record** (Setup › Audio): the Striso's input to a WAV file, 48 kHz stereo, 24 bit when the
  Striso sends 24 (else 16, or 32-bit float), in `Documents\Striso Live Recordings` with a
  timestamped name (`Striso 2026-10-23 14.02.11.wav`). The header shows the time while it records
  (a click stops); Show in folder when it is done. It records with Through PC off too.
- A board that restarts (a firmware update, Save to Striso) or is replugged comes back by itself;
  a recording ends with a note when the input goes away. Firmware without USB audio: Setup says
  so.
- The audio runs in a small native library (`striso_audio`, on ioquay: WASAPI / Core Audio) on
  its own threads; the app only sets it up and reads levels, counters and the event log (no lock
  the audio callbacks take, no allocation in them). Drift between the Striso's clock and the
  output's is corrected continuously (a resampler steered by the buffer's fill: a few ppm,
  inaudible), so it never clicks or drifts away. The ring's target follows what the devices do:
  the longest wait for the input and the output's biggest take over the last half minute
  (measured in bursts, not callbacks), plus a margin that grows at an underrun and shrinks after
  stable playing.
- Real time on Windows: the device threads are TIME_CRITICAL and in MMCSS "Pro Audio" at
  AVRT_PRIORITY_CRITICAL, exclusive streams are event driven, `timeBeginPeriod(1)` is held while a
  device is open and the process opts out of power throttling. On macOS Core Audio's own
  real-time IO thread runs the callbacks.

**Volume.** The Striso's synth is a full-level signal; Through PC starts at −6 dB, but turn the
computer down before the first try.

### Save to Striso

Writes the touch settings and key factors into the board's settings (preset 1, loaded at
power-on). The app puts the board into its update mode, lets go of it, then: uses only a drive
whose `INFO_UF2.TXT` names the Striso (and only when there is exactly one), backs up its
`CONFIG.UF2`, writes the config the firmware built before it went (Stcc: its settings with the
touch settings, key factors and voice keys it plays now; the same bytes `striso
save-touch` writes) as `NEWCFG.UF2`, after checking that its blocks all lie inside the config area
0x08020000-0x08040000, waits for the restart, reconnects and reads the values back. The app builds
no config itself.

### Layout

- **Play**: the engine row (the Striso's voice-key colours), this engine's presets and your
  sounds; the board with key, scale (66 scales in groups, searchable, with degree formulas) and
  labels; the chord, roman numeral, progression and key; the hero knobs of the voice and the
  effect amounts, as the firmware names them for the voice it plays (StcH; a name the board does
  not list shows as an error).
- **Sound**: every voice and effect parameter, undo/redo, Reset, Mutate, A/B, Save sound, Copy as
  C; My sounds; the morph pad (closed until you open it).
- **Setup**: Sensitivity, Key equalizer or Settings keys on the big board; Save to Striso (Save to
  Virtual in Virtual); Audio (Through PC, devices, Record); motion; the firmware that plays.
- **Stage mode** (F or F11, Esc leaves): only the board and the chord, larger.
- After a reconnect, if the board lost your edits (a restart, Save to Striso), a toast offers to
  restore the edited sound.

### Keys

`1`-`8` engines, `[` `]` previous/next preset, `Ctrl+1/2/3` tabs, `Ctrl+Z`/`Ctrl+Y` undo/redo,
`Ctrl+S` save the sound, `M` mutate, `B` (hold) A/B, `F`/`F11` stage, `` ` `` console, `S`
settings keys, `?` all of these. Knobs: drag (Shift: fine), scroll, arrow keys; double-click
resets; Alt+click locks against Mutate.

### Command line

| flag | |
|---|---|
| `--virtual` | start Virtual |
| `--virtual-lib=<path>` | the firmware build Virtual runs: a `striso_virtual.dll` / `.dylib` / `.so` built from any firmware branch (default: the one chosen in Setup, `$STRISO_VIRTUAL_LIB`, else the newest in the firmware folder) |
| `--no-usb` | never touch USB |
| `--fake-save[=ok\|fail]` | Save to Striso runs every step except the drive |
| `--hidden` | no window at all: the controller alone (smoke runs; no display needed, no Dock icon) |
| `--offscreen` | the window, out of sight and not focused (`tool/window_alive.ps1`) |
| `--smoke=<s>` | log a line and quit after s seconds |
| `--no-audio` | no Through PC or Record (the audio library is not loaded) |
| `--board-smoke[=<s>]` | the real board's check, unattended, in seconds: no window and no audio; waits for the Striso on USB to connect (at most s seconds, default 20), prints the connect time and its steps, the firmware, the voice, preset, parameter and engine-slot counts and the console's round trips (20 × `Stcy`), then disconnects and quits: exit 0, or 1 with the reason. It changes nothing on the board and leaves the app's settings alone |

PowerShell: `& '.\Striso Live\StrisoLive.exe' --board-smoke | Out-Host; $LASTEXITCODE` (the pipe
makes the shell wait for the app, a GUI program, and shows its lines); macOS:
`"Striso Live.app/Contents/MacOS/Striso Live" --board-smoke; echo $?`.

`STRISO_LIVE_HOME` moves the data folder (tests, smoke runs).

`pwsh tool/window_alive.ps1` (Windows) starts the built app out of sight and fails if its window
stops answering while it is resized and hit-tested, if the frame is not what the app's own title
bar needs, or if it does not close on WM_CLOSE. CI runs it after the smoke run.

## Build

Rust (the toolchain pinned in `rust-toolchain.toml`; rustup installs it), CMake and a C compiler
for the native audio library (Visual Studio 2022's C++ tools on Windows; on macOS the Command Line
Tools are enough: no Xcode). The audio library builds on ioquay, a submodule: clone with
`git clone --recursive`, or run `git submodule update --init --recursive` in a clone. From the
repository root:

```
cmake -S native/striso_audio -B build/striso_audio            # Windows; macOS: sh native/striso_audio/build_macos.sh --selftest
cmake --build build/striso_audio --config Release -j 4
cargo test --workspace --release -j 4                         # the crates, the controller, the screens (STRISO_AUDIO_LIB: the native library's test build)
cargo build --release -p striso-live                          # target/release/StrisoLive(.exe)
tool/notices.sh                                               # target/THIRD-PARTY-NOTICES.txt (the bundle's; below)
tool/package.sh windows-x64                                   # build/app/Striso Live/, dist/StrisoLive-<version>-windows-x64.zip and .msi
tool/package.sh macos-universal                               # from target/universal/StrisoLive (ci/app.sh joins arm64 and x86_64): Striso Live.app, zip, dmg
```

**The installers.** Windows: an `.msi` (WiX 5, `tool/installer.wxs`), per user without admin
rights; `msiexec /i StrisoLive-<v>-windows-x64.msi ALLUSERS=1` installs it for every user in
Program Files instead. It is an MSI rather than an MSIX because an MSIX installs only when signed
by a certificate the PC trusts (no installer could ship before the certificate exists; an MSI
installs unsigned, with SmartScreen's warning, and is signed by the same step later), and because
an MSIX app runs in a container that redirects its writes under `%LOCALAPPDATA%` (the settings,
Virtual's firmware builds and module store) and that loading Virtual's downloaded library would
have to be fitted to. It replaces 1.3's Inno Setup installer. WiX stays at 5.0.2: from 6 on its
binaries come under the Open Source Maintenance Fee's terms (a fee for revenue-making users).
macOS: a `.dmg` with the universal app and a link to Applications; the `.zip` has the same app.

**Third-party licences.** `tool/notices.sh` writes `target/THIRD-PARTY-NOTICES.txt` from
`Cargo.lock` with cargo-about (its release binary, pinned): every crate the app links on any
platform it ships for, its licence and the licence's text, then what is not a crate
(`tool/licences/notices.hbs`: GPUI, ioquay, miniaudio, the MIDI SDK, the C++ runtime) and Inter's
licence. A crate whose licence cannot be read, or is not one `tool/licences/about.toml` accepts,
fails it and the job "app" with it: a new licence goes into `about.toml` only once it is known to
be fine to ship.

**Signing.** `tool/sign.sh`, run by `tool/package.sh`, is written in and off: `SIGNING=true` turns
it on, and then every credential below must be in the environment (it stops and names the missing
ones). `ci/local.sh` takes them from fnox (`SIGNING=true ci/local.sh release-windows
release-macos`; the profile `git config ci.fnox-profile`, default `signing`; the Mac's jobs get them
over ssh's stdin); the release workflow from the repository's secrets of the same names (and
`SIGNING: "true"` in `release.yml`). Until then macOS signs ad hoc, with the hardened runtime and the
entitlements, so every build runs as a signed one will.

- Windows (Authenticode through Azure Artifact Signing: a certificate's key must live in an HSM now,
  so no `.pfx` can be had): `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET` (an app
  registration with the "Artifact Signing Certificate Profile Signer" role on the profile),
  `WINDOWS_SIGNING_ENDPOINT` (the account's region, e.g. `https://eus.codesigning.azure.net`),
  `WINDOWS_SIGNING_ACCOUNT`, `WINDOWS_SIGNING_PROFILE`. The binaries are signed, then the `.msi`.
- macOS (Developer ID, the hardened runtime, notarized, stapled): `MACOS_CERTIFICATE_P12_BASE64`,
  `MACOS_CERTIFICATE_PASSWORD` (the "Developer ID Application" certificate with its key, as .p12),
  `MACOS_SIGNING_IDENTITY` (`Developer ID Application: <name> (<team id>)`),
  `MACOS_NOTARY_APPLE_ID`, `MACOS_NOTARY_TEAM_ID`, `MACOS_NOTARY_PASSWORD` (an app-specific
  password). The app is signed, then the `.dmg`, which is notarized; the `.dmg` and the app are
  stapled, and the `.zip` is made from the stapled app.

`ci/app.sh` is the whole job: the native library and its self-test, rustfmt, clippy, the tests, the
bench's simulation, the licences, the build, its bundle, archives and installer (opened as the OS
would), a smoke run. The workspace:

- `crates/striso-proto`: the board's protocol: the console commands and their replies, the
  stream parser, the client (request queue, each request an error when it has no answer, coalesced
  parameter writes, stream watchdog), what the board reports (its key layout, settings keys,
  voices, presets, tuning, engine-module slots, voice keys, dials, USB audio counters), the save
  flow (the firmware's Stcc to the update drive); and the single-threaded async runtime everything
  above runs on (`rt`: real time, fake time for the tests, GPUI's executor in the app). The
  firmware's board tool builds on it alone. Its tests read the firmware's own replies
  (`tests/fixtures/`, recorded by `crates/striso-virtual/examples/record_fixtures.rs`) and its
  transcripts.
- `crates/live-core`: Striso Live's own logic over it: harmony, the sound's parameters (presets,
  undo, morph, mutation), the key equalizer's maths, the live key state, the settings overlay's
  words, a tuning for people (its name, the quarter-tone notation), the app's folder.
- `crates/striso-usb`: the Striso's console on nusb: a reader thread with 16 bulk IN transfers in
  flight; the UI never waits on USB.
- `crates/striso-virtual`: the firmware compiled for this computer (`striso_virtual`, loaded at run
  time through its C API).
- `crates/striso-audio`: Through PC, Record, Virtual's output and the MIDI inputs, over the native
  library `native/striso_audio` (C: the passthrough with its drift servo and resampler, the WAV
  writer, the `sa_*` API) on ioquay (`native/striso_audio/third_party/ioquay`: Sorbet AI's native
  audio and MIDI library, a submodule pinned by commit). The app ships `striso_audio`; the tests,
  `striso_audio_check` and the install gate use its test build, `striso_audio_testing` (the same
  with the self-test and what tests drive, `include/striso_audio_test.h`, on ioquay's test build). A native library
  because no Rust crate does WASAPI exclusive and Core Audio duplex today, and the audio stays off
  the UI thread.
- `crates/striso-bench`: the bench (below). `crates/live-gen`: the design tokens
  (`design/tokens.json`) as Rust. The parameters' icons and pen are awva's `awva-icons`, and a
  value's text awva's `awva_param::format_value` (a crate with no dependencies), at the awva
  commit Cargo.toml pins.
- `app/`: the app: `controller/` and `session/` (no GPUI: they run on `striso_proto::rt`), `ui/`
  (the screens on GPUI, pinned by commit in `Cargo.toml`), `main.rs`.

Audio engine checks (none of them plays a sound):

```
build\striso_audio\Release\striso_audio_check --selftest <scratch dir>   # passthrough, drift servo, resampler, bursts and late callbacks, the buffer sweep, WAV writer, null-backend sessions
build\striso_audio\Release\striso_audio_check --list                     # the devices: the Striso marked, transport, device periods, ids (opens no stream)
build\striso_audio\Release\striso_audio_check --capture 3 take.wav       # the Striso's input only, at most 5 s: format and level
cargo test -p striso-audio                                               # the state machine, the binding on the null backend
```

Run it from the build: `build\app\Striso Live\StrisoLive.exe` (Windows) or
`open "build/app/Striso Live.app"`; `--virtual --no-usb` without a board.

**Firmware cross-checks.** striso-bench's marker test compares its latency marker with the
firmware's table (`src/usb/usb_audio_core.h`). It looks for a
[striso-control-firmware](https://github.com/aidin-foroughi/striso-control-firmware) checkout in
`$STRISO_FW_DIR`, else in `../striso-control-firmware` next to this repository, and skips with a
message when there is none.

**CI.** `.github/workflows/striso-live.yml` (`ci/app.sh`) runs on Windows, macOS and Linux for every
push to main and every pull request, and uploads the archives and the screenshots as workflow
artifacts. It clones the firmware so the cross-checks run.

**Releases.** Set the version in `Cargo.toml` (the workspace's), add its section to `CHANGELOG.md`, commit, then
push a matching tag: `git tag -a v1.4.0 -m "Striso Live 1.4.0" && git push origin main v1.4.0`.
`.github/workflows/release.yml` tests, builds the Windows zip and installer and the universal macOS
dmg and zip, and publishes a GitHub Release with them, fixed-name copies for the install scripts
(`StrisoLive-macos.zip`, `StrisoLive-windows-x64.zip`, each with a `.sha256`), `SHA256SUMS.txt`
and the version's section of `CHANGELOG.md` as its notes. Run by
hand (Actions, Release, Run workflow) it only builds, as workflow artifacts.

Headless USB check (no window; read-only: V, v, p, f, S, s):

```
cargo run -p striso-usb --bin striso_probe -- probe
cargo run -p striso-usb --bin striso_probe -- connect 1
```

## Testing without the hardware

**Two modes.** **Striso**: the app manages and plays the hardware over its USB console (voices, parameters, settings, tunings, Save to Striso, Through PC). **Virtual**: a standalone soft instrument, the Striso firmware compiled for the computer (the firmware repository's `virtual/`, built as the `striso_virtual` library by `tools/virtual.sh`): the same `synth_control.cpp`, strisy built in and every other engine a module from its module store, the effects, the console protocol and the config store. It holds no USB session with any Striso. The header's **Striso | Virtual** control switches; a switch is a full teardown of one mode, the same as Disconnect, then the start of the other. The architecture is in `docs/architecture.md`.

In Virtual the app talks to the firmware over the same console protocol as to the Striso (`crates/striso-virtual`: `VirtualBoardTransport`), so the lists, voices, live parameters, A/B, touch and key settings, the settings overlay and tunings all act on the virtual instrument. Save writes through its own bootloader drive into its flash, which is kept on this computer (`<data>/virtual/flash.bin`) and boots the next one.
- **Sound**: Virtual plays to the computer's output (Setup › Audio: the output, its buffer (Auto), exclusive mode and gain), whatever Through PC says: it runs on its own real-time thread, a buffer and 2 ms ahead of the output's callback, which only copies what it rendered (`sa_set_source` with `sv_audio_source`) and paces it. Its clock never depends on the output. When the output does not open or stalls, the wall clock paces it, and the status says "No sound: …".
- **Input**: any MIDI or MPE controller the computer sees (the Striso through its USB MIDI port, a LinnStrument, a keyboard), chosen in the header's **Input** menu, and the on-screen board. The bytes go from the MIDI driver's thread (WinMM, CoreMIDI; `striso_audio`'s MIDI inputs) straight into the firmware's own USB-MIDI input (`sv_midi_write`) with nothing of the app's on the path. The app maps nothing: the firmware's MIDI input handles them. The first time Virtual plays, every input there is chosen. Hot-plug: a chosen input that comes back is opened again. A device the system shows twice (Windows: a MIDI 2.0 endpoint and the WinMM port Windows MIDI Services makes for it, matched by the service's own association, never by name; macOS: two sources of one entity) is one input: listed once, opened once, as its MIDI 2.0 view, so no note arrives twice.
- **MIDI 2.0**: a MIDI 2.0 controller's Universal MIDI Packets go, whole and untouched, into the firmware's MIDI 2.0 input (`sv_ump_write`) at their full resolution; the Input menu marks such inputs **MIDI 2.0**. Windows: through Windows MIDI Services, the MIDI 2.0 service in recent Windows 11 (`midisrv`), with its SDK's `Windows.Devices.Midi2.dll` next to the exe (`native/striso_audio/third_party/ioquay`); without the service there is no MIDI 2.0 and MIDI 1.0 goes through WinMM. macOS 11+: CoreMIDI's MIDI 2.0 protocol for sources that declare it.
- **Firmware builds**: the app ships none. A click on **Virtual** in the header opens the build chooser (the one place a build is chosen: Esc leaves things as they were); while Virtual plays the control reads "Virtual · Sax v1 ▾" and reopens it. It lists the builds in the firmware folder (`%APPDATA%\Striso Live\firmware\<build>\striso_virtual.dll`, `~/Library/Application Support/Striso Live/firmware/<build>/libstriso_virtual.dylib`) by the `title` in each folder's `manifest.json`, else by the folder's name, with the commit each reports and "on your Striso" for the one the connected Striso runs. **Choosing a build plays it** and presses the voice key you were on, so the same key plays the new build's sound; **⇄** (header) goes back to the build played before. **Install a release zip…** takes `striso_virtual-<version>-<platform>.zip` (checked against its manifest). A build that cannot load (another C API, not a library, the C++ runtime missing, quarantined on macOS) is listed greyed with the reason; chosen anyway (at start, say) it is a problem with its fix under the header.

**The firmware is the source of truth.** The app shows what the board (real or virtual) reports and reads it again whenever the board's change counter moves (`Stcy`, every 250 ms while connected): the voice, every value, the tuning, the transposition. The settings overlay is the board's own list (`StcX`). A Striso without these commands gets one message: "This Striso needs a firmware update to work with Striso Live (found …)".

**Disconnect** ends the whole session: the console, the stream, every poller, Through PC's devices, the virtual instrument, its output and the MIDI inputs. Nothing runs until Connect (or Play Virtual Striso) again, as the user left it. The status line says what plays and where, e.g. "Virtual Striso (a647e81) → Headphones · input: LinnStrument".

Latency, MIDI key to sound (estimates, not measured): the controller's USB frame (up to 1 ms), the MIDI driver (WinMM about 1–2 ms with a few ms of jitter on the legacy stack; CoreMIDI about 0.5–1 ms), the firmware's MIDI input in its next 32-frame block, the wait for the next output callback (up to one buffer) and the output itself (WASAPI exclusive at 3 ms: about two buffers): roughly 7–12 ms on Windows exclusive, 6–10 ms on Core Audio at a small buffer. A Striso as the controller sends 7-bit channel pressure and CC74 tilt, and 14-bit pitch bend that carries its tuning and the sideways tilt. The native key stream it uses over its console has 14 bits for all of them.

Tests: `cargo test -p striso-virtual` (the client on the virtual board, save, reset and reconnect, real audio, loading and unloading libraries) and the app's (`cargo test -p striso-live`: the controller on it as the USB Striso and as Virtual, its sound on the null output with Through PC off, a dead output, MIDI bytes reaching the firmware, a firmware switch, the board changed behind the app's back; the screens on it). They find the library through `$STRISO_VIRTUAL_LIB` and skip without it; the sound tests also need `$STRISO_AUDIO_LIB` (a striso_audio build). There is no simulation of the firmware in the app: every test that needs a board runs on this library, as Virtual or as the USB Striso. `app/tests/disconnect.rs` checks with fake time that Disconnect leaves no transport, device, MIDI input or timer. CI: `.github/workflows/virtual-board.yml` (`ci/virtual.sh`) takes the library the firmware's CI built for the commit `ci/firmware.pin` names (that green run's `virtual-windows-x64` / `virtual-macos-universal` artifact; the app job's cross-checks read the firmware source at the same commit), or with `FIRMWARE_TAG=<tag>` that release's zip checked against its `SHA256SUMS`; checks its C API version against `crates/striso-virtual`, and runs the tests on Windows and macOS. The app does not ship the virtual board: it is a firmware artifact, loaded at run time.

**Before a push, run `ci/local.sh`:** every CI job on the commit, with the same `ci/<job>.sh` scripts as GitHub (Windows here, macOS on the Mac named by `git config ci.mac`, Linux in Docker).
Jobs from every repository's runs take turns through one queue per machine, a lane each (`ci/local_lib.sh`), so runs at once don't slow each other down. `ci/local.sh --affected [<base>]` runs only the jobs whose inputs changed since `<base>` (default: upstream main), for iterating; the full run is the one before a push.

## Testing without the UI

Latency, dropouts and Through PC are measured electronically by `crates/striso-bench`, a
command-line tool that runs the app's own audio engine (the native `striso_audio`) and its
own Through PC code (`ThroughPc`, `BoardAudioLink`), plus the board's console. It prints a JSON
report (schema `striso-bench/1`, `crates/striso-bench/src/report.rs`) and exits 0 when every check passed.
**Nothing makes a sound.** A real output is only opened to play digital silence, at most 30 s per
run. The engine's silence guard forces every output sample to 0 and counts any that was not; a
run fails if one was. Exclusive output is never taken from a program that is playing to that
output. On a hardware run the bench closes a running Striso Live, which holds the board's console.

How it measures:

- **The marker.** Firmware with `Stcl` (console `Stcl1`) writes a 32-frame pseudo-random burst at
  −20 dBFS over the right channel of its next USB packet (USB only; the jack never has it). It
  replies with the packet's frame number, its ring level and the time from the command's OUT
  packet to the marker's IN transfer (the board's own clock). `Stcl0` is an echo that says how long
  the board held it, so the console's round trip splits into transit.
- **The host's clocks.** The USB worker stamps every transfer on the process's monotonic clock
  (QueryPerformanceCounter). The audio callbacks record timing marks, and the taps carry the input
  as it arrives and the output before its gain (`sa_probe`). The output's own clock
  (`IAudioClock`, or Core Audio's presentation time) says when an output frame plays.
- So the marker's packet on the bus is known on the host clock: sent + console one-way + the
  board's time. Correlation then finds it in the input, and again in the output after the
  resampler, even at gain 0. Every number in the report says whether it was **measured**,
  **reported** (a ring level, a stream latency) or **estimated**.

One line each (`cargo run --release -p striso-bench --bin striso_bench -- <command>`; `--sim` runs any of them without hardware, on
miniaudio's null backend and a simulated board, with deterministic usb-in numbers):

```
striso_bench usb-in                # bus -> capture callback, exclusive and shared, 50 markers each
striso_bench out                   # the output alone, silence: its latency by its own clock, exclusive/shared x 128/256/Auto
striso_bench through --seconds 25  # Through PC at gain 0: end to end and its parts, dropouts by side, Auto, CPU
striso_bench soak --minutes 5      # the same for dropouts
striso_bench targets --targets 72,80,96 --seconds 20   # board ring targets: board underruns
striso_bench stats                 # StcU, the drivers bound to the USB functions (usbaudio2, WinUSB), the MIDI port
striso_bench all --json out.json   # all of the above
```

Through PC runs with the settings in Striso Live's `settings.json` (read, never written).
`--excl-in on|off`, `--excl-out on|off` and `--period N|auto` override them.

Tests:

```
cargo test -p striso-bench                               # marker detection, timestamp alignment, statistics, the report schema
cargo test -p striso-bench --test hardware -- --ignored  # with a Striso: connect < 1 s, usbaudio2 + MIDI, usb-in median < 8 ms, no board underruns, silence
powershell -File tool\hwtest.ps1                    # the whole hardware suite: test-results\hw-<time>.json, .txt, .log
sh tool/hwtest.sh                                   # the same on macOS
```

`test-results/` is gitignored. CI (`ci/app.sh`) runs the bench tests and
a simulated `all` on Windows, macOS and Linux. Measured on the development PC (TBT200 dock,
UAC2 firmware, exclusive in and out at the device minimum, 144 frames): usb-in 2.5 ms median;
Through PC end to end 13.9 ms median (board 2.4, usb-in 2.5, ring 4.3, output 4.6), 0 dropouts
over 3 minutes.

## Layout

- `crates/`, `app/`: the Rust (see Build).
- `native/striso_audio`: the native audio library (C, on ioquay).
- `design/tokens.json`: the design tokens (DESIGN.md); `assets/fonts/Inter.ttf`: Inter (variable),
  SIL Open Font License 1.1 (`assets/fonts/OFL.txt`), compiled into the app so the type is the same
  on Windows and macOS; `assets/icon/`: the app's icon (`tool/make_icons.py`).
- `tool/`: packaging (`package.sh`, `installer.wxs`, `sign.sh`, `notices.sh` and `licences/`,
  `StrisoLive.entitlements`), the install gate
  (`install_gate.sh`, `audio_gate.py`), `window_alive.ps1`; `install-mac.sh`, `install-windows.ps1`:
  the one-line installers. `ci/`: the CI jobs, `ci/local.sh`.
