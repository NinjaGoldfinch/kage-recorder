#Requires -Version 7
<#
.SYNOPSIS
    Proves on Windows that the window process ends when no recorder is running,
    on Quit and on closing the window, and that no recorder is left.

.DESCRIPTION
    Run by `smoke-ui.ps1` after its own checks, in a process of its own: that
    script runs in Windows PowerShell, and `window-state.ps1` needs PowerShell 7.

    A library problem is how there is no recorder: the library's `user_version`
    is set to a number from a future build, so every daemon exits with the code
    for that and changes nothing. `user_version` and `closeAction` are put back
    afterwards.

    The binary is a plain `cargo build`, so it loads its page from
    http://localhost:1420. Nothing would hear Quit without it, so the page is
    served by vite for these checks.

    It edits the library, so it is for the devtools build only.

.PARAMETER Exe
    The devtools binary.

.PARAMETER TimeoutSeconds
    How long each step of a check is given.

.PARAMETER PageTimeoutSeconds
    How long vite is given to answer.
#>
[CmdletBinding()]
param(
    [string]$Exe = "src-tauri/target/debug/kage.exe",
    [int]$TimeoutSeconds = 45,
    [int]$PageTimeoutSeconds = 120
)

$ErrorActionPreference = 'Stop'
$failures = @()
function Note($m) { Write-Host "  $m" }
function Fail($m) { $script:failures += $m; Write-Host "  FAIL: $m" }

$root = Split-Path $PSScriptRoot
$data = Join-Path $env:APPDATA 'gg.kagerec.devtools'
$library = Join-Path $data 'library.sqlite3'
$uiLog = Join-Path $data 'logs\ui-devtools.log'
$exePath = (Resolve-Path $Exe).Path
$page = 'http://localhost:1420/'

function Wait-Until([scriptblock]$Condition, [int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        if (& $Condition) { return $true }
        Start-Sleep -Milliseconds 250
    }
    return [bool](& $Condition)
}

function Stop-Kage {
    Get-Process kage -EA SilentlyContinue | Stop-Process -Force -EA SilentlyContinue
    if (-not (Wait-Until { -not (Get-Process kage -EA SilentlyContinue) } $TimeoutSeconds)) {
        throw "a kage process would not end"
    }
}

# --- the library ------------------------------------------------------------
# Only ever touched with no kage process running.

function Get-Library {
    $js = @'
const { DatabaseSync } = require('node:sqlite');
const db = new DatabaseSync(process.argv[1]);
const { user_version } = db.prepare('PRAGMA user_version').get();
const row = db.prepare("SELECT value FROM settings_kv WHERE key = 'closeAction'").get();
process.stdout.write(JSON.stringify({ version: user_version, closeAction: row ? row.value : null }));
'@
    $out = node --no-warnings -e $js $library
    if ($LASTEXITCODE -ne 0) { throw "could not read the library" }
    return $out | ConvertFrom-Json
}

# `closeAction` is stored as a bare word. `$null` deletes the row.
function Set-Library([int]$Version, $CloseAction) {
    $js = @'
const { DatabaseSync } = require('node:sqlite');
const [file, version, action] = process.argv.slice(1);
const db = new DatabaseSync(file);
db.exec('PRAGMA user_version = ' + Number(version));
if (action === '-') {
  db.prepare("DELETE FROM settings_kv WHERE key = 'closeAction'").run();
} else {
  db.prepare("INSERT OR REPLACE INTO settings_kv (key, value) VALUES ('closeAction', ?)").run(action);
}
db.close();
'@
    $action = if ($null -eq $CloseAction) { '-' } else { $CloseAction }
    node --no-warnings -e $js $library $Version $action
    if ($LASTEXITCODE -ne 0) { throw "could not write the library" }
}

# --- the window -------------------------------------------------------------

# 'hidden', 'minimised' or 'normal', or `$null` with no window to speak of.
function Get-WindowState($Process) {
    try {
        return (& "$PSScriptRoot/window-state.ps1" -ProcessId $Process.Id).Split(' ')[0]
    } catch {
        return $null
    }
}

function Close-Window($Process) {
    try {
        [void](& "$PSScriptRoot/window-state.ps1" -ProcessId $Process.Id -Close)
    } catch {
        # Not there yet, or already gone.
    }
}

function Get-UiLog { [string](Get-Content $uiLog -Raw -EA SilentlyContinue) }

# Starts Kage against the broken library and proves that it is staying open:
# a process that ended by itself would pass what follows.
function Start-Staying {
    Stop-Kage
    if (Test-Path $uiLog) { Remove-Item $uiLog -Force }
    $ui = Start-Process -FilePath $exePath -PassThru -NoNewWindow `
        -RedirectStandardOutput (Join-Path $env:TEMP 'quit-stdout.txt') `
        -RedirectStandardError (Join-Path $env:TEMP 'quit-stderr.txt')
    $null = $ui.Handle # or ExitCode is not kept
    if (-not (Wait-Until { (Get-UiLog) -match 'daemon connection: Library' } $TimeoutSeconds)) {
        throw "the UI never reported the library problem"
    }
    if (-not (Wait-Until { (Get-WindowState $ui) -in 'normal', 'minimised' } $TimeoutSeconds)) {
        throw "the UI showed no window"
    }
    Start-Sleep -Seconds 3
    if ($ui.HasExited -or (Get-WindowState $ui) -notin 'normal', 'minimised') {
        throw "the window did not stay open to show the library problem"
    }
    return $ui
}

function Confirm-Ended($Ui, [string]$Check, [string]$Line) {
    $before = $script:failures.Count
    if (-not $Ui.HasExited) {
        Fail "${Check}: the window process is still running"
        return
    }
    if ($Ui.ExitCode -ne 0) { Fail "${Check}: exit code $($Ui.ExitCode)" }
    $log = Get-UiLog
    if (-not $log.Contains($Line)) { Fail "${Check}: the log does not say '$Line'" }
    if ($log.Contains('no window is visible')) { Fail "${Check}: it ended as a process with no window" }
    if (-not (Wait-Until { -not (Get-Process kage -EA SilentlyContinue) } 5)) {
        Fail "${Check}: a kage process is left"
    }
    if ($script:failures.Count -eq $before) { Note "${Check}: the process ended and nothing is left" }
}

function Test-Answering {
    try {
        [void](Invoke-WebRequest $page -UseBasicParsing -TimeoutSec 5)
        return $true
    } catch {
        return $false
    }
}

Write-Host "Quit, and closing the window, with no recorder"
Stop-Kage
$original = Get-Library
$vite = $null

try {
    # --- Quit ---------------------------------------------------------------
    try {
        Set-Library 999 'quit'
        if (-not (Test-Answering)) {
            $vite = Start-Process -FilePath node -ArgumentList 'node_modules/vite/bin/vite.js' `
                -WorkingDirectory $root -PassThru -NoNewWindow `
                -RedirectStandardOutput (Join-Path $env:TEMP 'vite-stdout.txt') `
                -RedirectStandardError (Join-Path $env:TEMP 'vite-stderr.txt')
            if (-not (Wait-Until { Test-Answering } $PageTimeoutSeconds)) {
                throw "nothing answered at $page"
            }
        }
        $ui = Start-Staying
        # Again and again, because the page may still be loading.
        $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
        while (-not $ui.HasExited -and (Get-Date) -lt $deadline) {
            Close-Window $ui
            [void]$ui.WaitForExit(2000)
        }
        Confirm-Ended $ui 'Quit' 'no recorder is running, so there is nothing to stop'
    } catch {
        Fail "Quit: $_"
    }
    if ($failures.Count -gt 0) {
        Write-Host '--- ui-devtools.log (Quit) ---'; Get-UiLog
    }

    # --- closing the window -------------------------------------------------
    foreach ($case in @(@('close-window', 'CloseWindow'), @('hide', 'Hide'))) {
        $setting, $name = $case
        $before = $failures.Count
        try {
            Stop-Kage
            Set-Library 999 $setting
            $ui = Start-Staying
            Close-Window $ui
            [void]$ui.WaitForExit($TimeoutSeconds * 1000)
            Confirm-Ended $ui "close ($setting)" "the window was closed ($name) after a library problem"
        } catch {
            Fail "close (${setting}): $_"
        }
        if ($failures.Count -gt $before) {
            Write-Host "--- ui-devtools.log ($setting) ---"; Get-UiLog
        }
    }
} finally {
    if ($vite -and -not $vite.HasExited) { taskkill /T /F /PID $vite.Id | Out-Null }
    Stop-Kage
    Set-Library $original.version $original.closeAction
    $now = Get-Library
    if ($now.version -ne $original.version -or $now.closeAction -cne $original.closeAction) {
        Fail "the library was not put back: user_version $($now.version), closeAction '$($now.closeAction)'"
    }
}

if ($failures.Count -gt 0) {
    Write-Host ""
    Write-Host "$($failures.Count) quit check(s) failed: $($failures -join '; ')"
    exit 1
}
Write-Host "With no recorder, Quit and closing the window end Kage."
