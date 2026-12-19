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
`StrisoLive-<version>-macos.zip`, `StrisoLive-<version>-windows-setup.exe` (per-user installer) or
`StrisoLive-<version>-windows-x64.zip` (portable). `SHA256SUMS.txt` has the checksums.

**The builds are not signed.** On macOS the app is signed ad hoc only, so a downloaded copy is
refused on the first double-click: right-click it, choose **Open**, then **Open** again, or run
`xattr -dr com.apple.quarantine "/Applications/Striso Live.app"` (the install script does this).
On Windows SmartScreen may say *Windows protected your PC*: click **More info**, then **Run
anyway**.

The firmware, its build and flash tools are in
[striso-control-firmware](https://github.com/aidin-foroughi/striso-control-firmware) (`tools/`).
**Striso Live 1.3 needs firmware v2.2.4-231 or newer**: one that reports its settings layout, its
state and its hero knobs (StcX, StcY, Stcy, StcH). With an older firmware the app connects, reads
the version and stops with *This Striso needs a firmware update* (the version it found, Copy
version, Play Virtual); there is no fallback for older firmware. Virtual loads `striso_virtual`
builds of C API 2, with the same firmware requirement. What changed is in `CHANGELOG.md`.

It shows the playing on the real key layout (pressure, tilt, strikes, motion), browses voices and
presets, edits the live parameters (voice and effects) with undo, mutate and a morph pad, keeps
your own sounds, names chords with roman numerals and a progression strip, highlights scales,
shows what every key does in the Striso's settings mode, and evens out the keys (touch settings,
key equalizer with a live pressure meter and Suggest) and saves those to the board.

USB goes straight to the Striso's console with nusb (WinUSB on Windows, IOKit on macOS; no browser,
no WebUSB device chooser, no libusb). (The Flutter app with libusb was live about 0.3 s after it
started talking to the board; the nusb timing is to be measured on the board.)

## Run it

### Windows

1. Unzip `StrisoLive-<version>-windows-x64.zip` anywhere and run `Striso Live\StrisoLive.exe`.
2. The build is not signed, so SmartScreen may say *Windows protected your PC*: click
   **More info**, then **Run anyway**. Windows remembers it for this file.
3. Plug in the Striso: it connects by itself. Without one, **Play Virtual**: the Striso firmware
   on this computer: it opens the chooser of firmware builds (see Testing without the hardware).

The installer (`StrisoLive-<version>-windows-setup.exe`) installs per user without admin rights
and gets the same SmartScreen warning.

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
  the board is busy, close the web app tab, the Electron app or a `tools/striso.py` session
  (the firmware repository's board tool).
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

Firmware with USB audio (the board shows up as the input **Striso Synth**: UAC1, 48 kHz stereo,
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
touch settings, key factors and voice keys it plays now; the same bytes `tools/striso.py
save-touch` writes) as `NEWCFG.UF2`, after checking that its blocks all lie inside the config area
0x08020000-0x08040000, waits for the restart, reconnects and reads the values back. The app builds
no config itself.

### Layout

- `crates/`, `app/`: the Rust (see Build).
- `native/striso_audio`: the native audio library (C, on ioquay).
- `design/tokens.json`: the design tokens (DESIGN.md); `assets/fonts/Inter.ttf`: Inter (variable),
  SIL Open Font License 1.1 (`assets/fonts/OFL.txt`), compiled into the app so the type is the same
  on Windows and macOS; `assets/icon/`: the app's icon (`tool/make_icons.py`).
- `tool/`: packaging (`package.sh`, `installer.iss`, `StrisoLive.entitlements`), the install gate
  (`install_gate.sh`, `audio_gate.py`), `window_alive.ps1`; `install-mac.sh`, `install-windows.ps1`:
  the one-line installers. `ci/`: the CI jobs, `ci/local.sh`.
