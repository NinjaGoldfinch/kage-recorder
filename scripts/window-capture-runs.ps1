#Requires -Version 7
<#
.SYNOPSIS
  Runs the window-capture test several times and counts the passes.

.DESCRIPTION
  CI does not run this: the twenty runs it made on the hosted runner all failed
  at `prepare` (see the test's doc comment). To count again, add a CI step that
  runs it after the gate, or run it on a Windows box. Each run is one
  `cargo test` process, so nothing carries over from one to the next:

    KAGE_TEST_RECORDING_DIR=<Folder>/run-NN
    cargo test --locked --features devtools --tests own_backend_records_a_window -- --ignored --nocapture

  `own_backend_records_a_window` is `#[ignore]`d, so `--ignored` is what runs
  it. The caller sets KAGE_FORCE_SOFTWARE_ENCODER=1, which only a devtools
  build reads, and the test asserts the encoder it got. The capture runs in
  the worker, `kage.exe` beside the test harness, which a `cargo test` that
  includes the integration tests builds with the same features. The runs are
  sequential, and each `cargo test` call builds before it runs anything, so
  two runs never share a half-built `kage.exe`.

  Everything is built once before the first run (`--no-run`), so compiling is
  never part of a counted run. Each run keeps in <Folder>/run-NN:

    test.log     the test's stdout and stderr
    window.mp4   the recording
    streams.txt  what ffmpeg says about its streams
    frame.png    the frame 1.0 s in, the middle of two seconds
    worker-devtools.log
                 the capture worker's log, where `bring_up` says which device it
                 got ("own backend warm: capture on ...") and how frames are
                 converted. The worker never echoes its log to stderr, so
                 test.log does not have those lines; the script sets
                 KAGE_CAPTURE_WORKER_LOG_DIR to the run's folder, which the
                 test's worker inherits. After each run the lines containing
                 `own backend warm:` or `converted` are printed.

  A run is killed, with its process tree, after -TimeoutSeconds. Once
  -BudgetMinutes have passed since the first run began, no more runs start and
  each of the rest is `not run (time budget)`, which is not a pass. After each
  run any `--capture-worker` process still alive (given five seconds to end,
  because the job object that owns it kills it when the test process ends, and
  that is not instant) is killed and counts as a failure: smoke-daemon.ps1
  asserts later that no worker is running.

  It always writes <Folder>/runs.md (run, result, seconds, reason), appends it
  to $GITHUB_STEP_SUMMARY, and prints a `::notice::` line with the count. It
  exits 1 if any run did not pass.

.PARAMETER Runs
  How many runs. Defaults to 20.

.PARAMETER Folder
  Where the runs' folders and runs.md go.

.PARAMETER TimeoutSeconds
  The longest one run may take. Defaults to 60.

.PARAMETER BudgetMinutes
  When to stop starting runs, counted from the first run. Defaults to 14.

.PARAMETER Ffmpeg
  The staged ffmpeg, for the frame. Defaults to src-tauri/target/ffmpeg/ffmpeg.exe.
#>
[CmdletBinding()]
param(
    [int]$Runs = 20,
    [Parameter(Mandatory)][string]$Folder,
    [int]$TimeoutSeconds = 60,
    [int]$BudgetMinutes = 14,
    [string]$Ffmpeg = (Join-Path $PSScriptRoot '../src-tauri/target/ffmpeg/ffmpeg.exe')
)

$ErrorActionPreference = 'Stop'
$srcTauri = (Resolve-Path (Join-Path $PSScriptRoot '../src-tauri')).Path
$frameScript = Join-Path $PSScriptRoot 'test-recording-frame.ps1'
$testName = 'own_backend_records_a_window'
$testArgs = @('test', '--locked', '--features', 'devtools', '--tests', $testName)

New-Item -ItemType Directory -Force -Path $Folder | Out-Null
$results = [System.Collections.Generic.List[object]]::new()

function Write-Summary {
    $passed = @($results | Where-Object { $_.Result -eq 'pass' }).Count
    $lines = [System.Collections.Generic.List[string]]::new()
    $lines.Add('| Run | Result | Seconds | Reason |')
    $lines.Add('|---|---|---|---|')
    foreach ($r in $results) {
        $reason = ([string]$r.Reason -replace '[\r\n|]+', ' ').Trim()
        $lines.Add("| $($r.Run) | $($r.Result) | $($r.Seconds) | $reason |")
    }
    $table = $lines -join "`n"
    [System.IO.File]::WriteAllText((Join-Path $Folder 'runs.md'), $table + "`n", [System.Text.UTF8Encoding]::new($false))
    if ($env:GITHUB_STEP_SUMMARY) {
        $heading = "### Window capture: $passed of $Runs passed on $env:ImageOS $env:ImageVersion"
        Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value "$heading`n`n$table`n"
    }
    Write-Host "::notice title=Window capture::$passed of $Runs passed on $env:ImageOS $env:ImageVersion"
    $passed
}

function Get-Workers {
    @(Get-CimInstance Win32_Process -Filter "Name = 'kage.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -like '*--capture-worker*' })
}

# Anything that goes wrong still writes runs.md and the summary.
$passed = 0
try {
    Write-Host "Image: $env:ImageOS $env:ImageVersion"

    Push-Location $srcTauri
    try {
        Write-Host "cargo $($testArgs -join ' ') --no-run"
        & cargo @testArgs '--no-run'
        if ($LASTEXITCODE -ne 0) { throw "the build before the runs failed (exit $LASTEXITCODE)" }
    } finally { Pop-Location }

    $began = [DateTime]::UtcNow
    for ($n = 1; $n -le $Runs; $n++) {
        $label = '{0:D2}' -f $n
        if (([DateTime]::UtcNow - $began).TotalMinutes -ge $BudgetMinutes) {
            $results.Add([pscustomobject]@{ Run = $label; Result = 'not run (time budget)'; Seconds = 0; Reason = "$BudgetMinutes minutes had passed since run 01 began" })
            continue
        }

        $dir = Join-Path $Folder "run-$label"
        if (Test-Path -LiteralPath $dir) { Remove-Item -LiteralPath $dir -Recurse -Force }
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        $log = Join-Path $dir 'test.log'
        $env:KAGE_TEST_RECORDING_DIR = $dir
        $env:KAGE_CAPTURE_WORKER_LOG_DIR = $dir

        $clock = [System.Diagnostics.Stopwatch]::StartNew()
        $reason = $null
        Write-Host "::group::Run $label"
        try {
            $psi = [System.Diagnostics.ProcessStartInfo]::new('cargo')
            foreach ($a in ($testArgs + @('--', '--ignored', '--nocapture'))) { $psi.ArgumentList.Add($a) }
            $psi.WorkingDirectory = $srcTauri
            $psi.RedirectStandardOutput = $true
            $psi.RedirectStandardError = $true
            $psi.UseShellExecute = $false
            $psi.CreateNoWindow = $true
            $p = [System.Diagnostics.Process]::Start($psi)
            $out = $p.StandardOutput.ReadToEndAsync()
            $err = $p.StandardError.ReadToEndAsync()
            if (-not $p.WaitForExit($TimeoutSeconds * 1000)) {
                & taskkill /T /F /PID $p.Id 2>&1 | Out-Null
                [void]$p.WaitForExit(10000)
                $reason = 'timed out'
            }
            # The pipes close when the tree is gone; do not wait for ever.
            [void][System.Threading.Tasks.Task]::WaitAll(@($out, $err), 10000)
            $text = ''
            if ($out.IsCompleted) { $text += $out.Result }
            if ($err.IsCompleted) { $text += $err.Result }
            [System.IO.File]::WriteAllText($log, $text, [System.Text.UTF8Encoding]::new($false))
            Write-Host $text

            if (-not $reason -and $p.ExitCode -ne 0) {
                $lines = $text -split "`r?`n"
                $at = [array]::FindIndex($lines, [Predicate[string]]{ param($l) $l -match 'panicked at' })
                if ($at -ge 0) {
                    $after = if ($at + 1 -lt $lines.Count) { $lines[$at + 1] } else { '' }
                    $reason = ("$($lines[$at].Trim()) $($after.Trim())").Trim()
                } else {
                    $reason = "cargo test exited $($p.ExitCode) with no panic line"
                }
            }
            if (-not $reason -and $text -notmatch 'RAN the window test') {
                $reason = 'cargo test exited 0 but the test did not report that it ran (it was filtered out?)'
            }
        } catch {
            $reason = "the run itself failed: $($_.Exception.Message)"
        }

        # The worker's own log, which test.log does not have: which device the
        # backend got and how frames were converted.
        $workerLogs = @(Get-ChildItem -LiteralPath $dir -Filter 'worker*.log' -ErrorAction SilentlyContinue)
        if ($workerLogs.Count -eq 0) {
            Write-Host "Run ${label}: no worker log was found in $dir"
        } else {
            foreach ($wl in $workerLogs) {
                Get-Content -LiteralPath $wl.FullName |
                    Where-Object { $_ -match 'own backend warm:|converted' } |
                    ForEach-Object { Write-Host "[$($wl.Name)] $_" }
            }
        }

        # The frame, for a file that exists, whatever the test said. A missing
        # frame is this run's result and does not end the count.
        try {
            & pwsh -NoProfile -File $frameScript -Folder $dir -Name 'window.mp4' -At '1' `
                -Ffmpeg $Ffmpeg `
                -Test 'the window test (own_backend_records_a_window)' `
                -Why 'The test did not get as far as writing the file, or it panicked first.' `
                -Expect 'a flat orange client area (R220 G160 B40) with no title bar; a mouse pointer or a thin capture border on it does not make the frame wrong' *>&1 |
                ForEach-Object { Write-Host $_ }
            if ($LASTEXITCODE -ne 0 -and -not $reason) {
                $reason = "the frame step failed (exit $LASTEXITCODE)"
            }
        } catch {
            if (-not $reason) { $reason = "the frame step threw: $($_.Exception.Message)" }
        }

        # The job object kills the worker when the test process ends, which is
        # not instant: give it five seconds, then kill what is left.
        $deadline = [DateTime]::UtcNow.AddSeconds(5)
        while ((Get-Workers).Count -gt 0 -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 250 }
        $left = Get-Workers
        if ($left.Count -gt 0) {
            foreach ($w in $left) { Stop-Process -Id $w.ProcessId -Force -ErrorAction SilentlyContinue }
            if (-not $reason) { $reason = 'a capture worker was still running five seconds after the test ended (killed)' }
        }
        Write-Host '::endgroup::'

        $clock.Stop()
        $result = if ($reason) { 'FAIL' } else { 'pass' }
        $results.Add([pscustomobject]@{ Run = $label; Result = $result; Seconds = [int]$clock.Elapsed.TotalSeconds; Reason = $reason })
    }
} catch {
    $results.Add([pscustomobject]@{ Run = '-'; Result = 'FAIL'; Seconds = 0; Reason = "the script failed: $($_.Exception.Message)" })
} finally {
    $passed = Write-Summary
}

if ($passed -ne $Runs) { exit 1 }
