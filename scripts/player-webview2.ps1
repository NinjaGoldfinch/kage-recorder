#Requires -Version 7
<#
.SYNOPSIS
  Plays a recording in the app's own WebView2 window and checks the player.

.DESCRIPTION
  Starts a devtools build with WebView2's debugging port open
  (KAGE_WEBVIEW2_DEBUG_PORT) and runs scripts/player-webview2.mjs against it.

  **It stops every running `kage` and `kage-dev` process**, before and after, so
  a run by hand stops an installed Kage too.

  The binary has to carry its own frontend and the devtools identifier:

      $env:KAGE_DEVTOOLS = '1'
      npm run tauri build -- --debug --no-bundle --features devtools --config src-tauri/tauri.devtools.conf.json
      pwsh scripts/player-webview2.ps1

  Run from the repository root.

.PARAMETER Exe
  The binary to start, with no arguments.

.PARAMETER Folder
  Where the logs, the page's console and the screenshots go.

.PARAMETER TimeoutSeconds
  The longest the driver may run. Shorter than the CI step's own limit, so that
  a hang is still reported and cleaned up.
#>
[CmdletBinding()]
param(
    [string]$Exe = "src-tauri/target/debug/kage-dev.exe",
    [string]$Folder = (Join-Path $env:TEMP "kage-player"),
    [int]$TimeoutSeconds = 180
)

$ErrorActionPreference = 'Stop'
$clock = [Diagnostics.Stopwatch]::StartNew()

if (-not (Test-Path $Exe)) { throw "no binary at $Exe" }
$Folder = (New-Item -ItemType Directory -Force $Folder).FullName

function Stop-Kage {
    Get-Process kage, kage-dev -EA SilentlyContinue | Stop-Process -Force -EA SilentlyContinue
}

$logDir = Join-Path $env:APPDATA "gg.kagerec.devtools\logs"
$logs = 'ui-devtools.log', 'daemon-devtools.log'
Stop-Kage
foreach ($name in $logs) { Remove-Item (Join-Path $logDir $name) -Force -EA SilentlyContinue }
# An earlier run's answers in the same folder would pass for this one's.
foreach ($name in $logs + 'diagnosis.json', 'page.png', 'desktop.png') {
    Remove-Item (Join-Path $Folder $name) -Force -EA SilentlyContinue
}

$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$listener.Start()
$port = $listener.LocalEndpoint.Port
$listener.Stop()

$failure = $null
try {
    # In the corner, because a pointer over the player's controls keeps them drawn
    # and the idle check would then prove nothing.
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    [Windows.Forms.Cursor]::Position = [Drawing.Point]::new(0, 0)

    $env:KAGE_WEBVIEW2_DEBUG_PORT = "$port"
    $app = Start-Process -FilePath $Exe -PassThru -NoNewWindow `
        -RedirectStandardOutput (Join-Path $Folder 'app-stdout.txt') `
        -RedirectStandardError (Join-Path $Folder 'app-stderr.txt')
    # Read now, or ExitCode is empty once the process has gone.
    $null = $app.Handle

    # Not redirected, so that each line reaches the job's log as it is written.
    $driver = Start-Process -FilePath node -PassThru -NoNewWindow -ArgumentList @(
        'scripts/player-webview2.mjs', $port, $app.Id, "`"$Folder`"")
    # Read now, or ExitCode is empty once the process has gone.
    $null = $driver.Handle
    if (-not $driver.WaitForExit($TimeoutSeconds * 1000)) {
        Stop-Process -Id $driver.Id -Force -EA SilentlyContinue
        $failure = "the driver did not finish in $TimeoutSeconds seconds"
    } elseif ($driver.ExitCode -ne 0) {
        $failure = "the driver exited with code $($driver.ExitCode)"
    }
    if ($app.HasExited) { $failure = "$failure; the app exited with code $($app.ExitCode)" }
} catch {
    $failure = "$_"
} finally {
    if ($failure) {
        # The whole desktop, which covers a window that could not be reached.
        try {
            Add-Type -AssemblyName System.Windows.Forms, System.Drawing
            $area = [Windows.Forms.SystemInformation]::VirtualScreen
            $bitmap = [Drawing.Bitmap]::new($area.Width, $area.Height)
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            $graphics.CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size)
            $bitmap.Save((Join-Path $Folder 'desktop.png'))
            $graphics.Dispose()
            $bitmap.Dispose()
        } catch {
            Write-Host "no desktop screenshot: $_"
        }
    }
    $env:KAGE_WEBVIEW2_DEBUG_PORT = $null
    Stop-Kage
    foreach ($name in $logs) {
        Copy-Item (Join-Path $logDir $name) $Folder -EA SilentlyContinue
    }
}

if ($failure) {
    # Last, because a failed job hands back only the end of its log.
    $diagnosis = $null
    $file = Join-Path $Folder 'diagnosis.json'
    if (Test-Path $file) { $diagnosis = Get-Content $file -Raw | ConvertFrom-Json }
    foreach ($name in $logs) {
        Write-Host "--- $name (end) ---"
        Get-Content (Join-Path $Folder $name) -Tail 30 -EA SilentlyContinue
    }
    Write-Host "--- the player check ---"
    Write-Host "failed: $($diagnosis.failed ?? $failure)"
    Write-Host "addresses seen: $($diagnosis.addresses -join ', ')"
    Write-Host "WebView2: $($diagnosis.version ?? 'unknown')"
    foreach ($line in $diagnosis.errors) { Write-Host "page error: $line" }
    Write-Host "took $([int]$clock.Elapsed.TotalSeconds) s; complete logs are in $Folder"
    throw "the player check failed: $failure"
}
Write-Host "The player check passed in $([int]$clock.Elapsed.TotalSeconds) s"
