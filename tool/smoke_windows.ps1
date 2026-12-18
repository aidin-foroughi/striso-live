# The smoke run of the Windows release build: Virtual, no USB, the window out of sight; it must log
# "smoke: ok" and quit by itself with exit code 0, and the audio library must load next to it.
#   -AppHome   the app's home for the run (its settings and log), default $env:RUNNER_TEMP\striso-live-smoke
#   -NoAudio  --no-audio: the audio library is not loaded (a PC someone uses: its devices are never
#             touched); checks instead that striso_audio.dll sits next to the program
param([string]$Exe = 'build\windows\x64\runner\Release\StrisoLive.exe', [string]$AppHome = "$env:RUNNER_TEMP\striso-live-smoke", [switch]$NoAudio)
$ErrorActionPreference = 'Stop'
$env:STRISO_LIVE_HOME = $AppHome
$appArgs = @('--smoke=5', '--no-usb', '--virtual')
if ($NoAudio) { $appArgs += '--no-audio' }
$p = Start-Process -FilePath $Exe -ArgumentList $appArgs -PassThru
if (-not $p.WaitForExit(60000)) { $p.Kill(); throw 'smoke run did not quit' }
$log = Join-Path $AppHome 'logs\striso-live.log'
Get-Content $log
if ($p.ExitCode -ne 0) { throw "smoke run exit code $($p.ExitCode)" }
if (-not (Select-String -Path $log -Pattern 'smoke: ok')) { throw 'no smoke line' }
if ($NoAudio) {
  if (-not (Test-Path (Join-Path (Split-Path $Exe) 'striso_audio.dll'))) { throw 'no striso_audio.dll next to the program' }
} elseif (-not (Select-String -Path $log -Pattern 'audio: engine striso_audio')) { throw 'striso_audio.dll did not load' }
