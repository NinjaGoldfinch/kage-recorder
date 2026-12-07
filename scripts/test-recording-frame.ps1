#Requires -Version 7
<#
.SYNOPSIS
  Extracts one frame and the stream listing from the test recording.

.DESCRIPTION
  The CI `test` job runs this after the gate. The four-track software-encoder
  test (`the_software_encoder_writes_a_four_track_file`) leaves `game-mic.mp4`
  in $KAGE_TEST_RECORDING_DIR; this writes beside it:

    streams.txt  what `ffmpeg -i` says about the file's streams
    frame.png    the frame 2.5 s in (eight vertical colour bars, 320x240)

  It exits 1, with a GitHub `::error::` line, if there is no file, no staged
  ffmpeg, no stream in the listing or no frame.

  This is the job's use of ffmpeg, not the app's: it decodes H.264 and encodes
  a PNG, and never goes through `lib.rs::ffmpeg_command` (docs/licensing.md,
  section 3). ffmpeg runs through System.Diagnostics.Process so that its stderr
  never reaches PowerShell's error stream, where $ErrorActionPreference =
  'Stop' would turn it into a terminating error in Windows PowerShell 5.1.
  ArgumentList is .NET Core only, hence pwsh 7.

.PARAMETER Folder
  Where the test left its file. Defaults to $env:KAGE_TEST_RECORDING_DIR.

.PARAMETER Ffmpeg
  The staged ffmpeg. Defaults to src-tauri/target/ffmpeg/ffmpeg.exe.

.PARAMETER Name
  The file's name in Folder.
#>
[CmdletBinding()]
param(
    [string]$Folder = $env:KAGE_TEST_RECORDING_DIR,
    [string]$Ffmpeg = (Join-Path $PSScriptRoot '../src-tauri/target/ffmpeg/ffmpeg.exe'),
    [string]$Name = 'game-mic.mp4'
)

$ErrorActionPreference = 'Stop'

# Five seconds of the test: 300 frames (`TICKS` in tests.rs) at 60 fps
# (`session::FPS`). 2.5 s is frame 150, the middle.
$FrameAt = '2.5'

function Invoke-Ffmpeg([string[]]$Arguments) {
    $psi = [System.Diagnostics.ProcessStartInfo]::new($Ffmpeg)
    foreach ($a in $Arguments) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardError = $true
    $psi.RedirectStandardOutput = $true
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    # Both pipes are read to the end, so neither can fill and block ffmpeg.
    $out = $p.StandardOutput.ReadToEndAsync()
    $err = $p.StandardError.ReadToEnd()
    $p.WaitForExit()
    [void]$out.GetAwaiter().GetResult()
    [pscustomobject]@{ ExitCode = $p.ExitCode; Text = $err }
}

function Fail([string]$Message) {
    Write-Host "::error::$Message"
    exit 1
}

if ([string]::IsNullOrWhiteSpace($Folder)) {
    throw 'KAGE_TEST_RECORDING_DIR is not set, and no -Folder was given'
}

$file = Join-Path $Folder $Name
if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
    Fail "No recording at ${file}: the four-track software-encoder test (the_software_encoder_writes_a_four_track_file) left none. Either the gate stopped before the Rust tests ran, or the test skipped because this image has no Media Foundation or no software H.264 MFT; the gate's log has its RAN or SKIPPED line."
}
if (-not (Test-Path -LiteralPath $Ffmpeg -PathType Leaf)) {
    Fail "No staged ffmpeg at ${Ffmpeg}: scripts/stage-ffmpeg.ps1 did not leave one."
}

# The listing. With no output file ffmpeg exits non-zero, by design ("At least
# one output file must be specified"), so the exit code is printed, not judged.
$listing = Invoke-Ffmpeg @('-hide_banner', '-i', $file)
$streams = Join-Path $Folder 'streams.txt'
[System.IO.File]::WriteAllText($streams, $listing.Text, [System.Text.UTF8Encoding]::new($false))
Write-Host "ffmpeg -i exited $($listing.ExitCode); its listing of ${file}:"
Write-Host $listing.Text
if ($listing.Text -notmatch 'Stream #0:') {
    Fail "ffmpeg could not read the streams of $file"
}

# Output-side -ss decodes from the start and drops frames up to the time, so
# the frame is exact. -update 1 says the output is one image, not a sequence.
$frame = Join-Path $Folder 'frame.png'
$result = Invoke-Ffmpeg @(
    '-hide_banner', '-v', 'error', '-y', '-i', $file, '-map', '0:v:0',
    '-ss', $FrameAt, '-frames:v', '1', '-update', '1', '-c:v', 'png', $frame)
if ($result.ExitCode -ne 0) {
    Fail "ffmpeg could not extract a frame from $file (exit $($result.ExitCode)): $($result.Text)"
}
# A seek past the end exits 0 and writes nothing.
if (-not (Test-Path -LiteralPath $frame -PathType Leaf) -or (Get-Item -LiteralPath $frame).Length -eq 0) {
    Fail "ffmpeg could not extract a frame from $file (exit 0, no image written): $($result.Text)"
}

# The PNG's size, from its IHDR: big-endian width and height at bytes 16 and 20.
$head = [System.IO.File]::ReadAllBytes($frame)[0..23]
$w = ([int]$head[16] -shl 24) + ([int]$head[17] -shl 16) + ([int]$head[18] -shl 8) + [int]$head[19]
$h = ([int]$head[20] -shl 24) + ([int]$head[21] -shl 16) + ([int]$head[22] -shl 8) + [int]$head[23]
Write-Host "frame.png is ${w}x${h}; it should show eight vertical colour bars at 320x240."
