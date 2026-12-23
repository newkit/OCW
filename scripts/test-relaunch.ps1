<#
.SYNOPSIS
  Windows: the desktop app stays in the foreground across its restarts
  (spec 3.2 *Launch and restart*; the Windows side of scripts/test-relaunch.sh).

.DESCRIPTION
  Windows has no exec: a restart starts the app again and the old process
  waits for it and exits with its exit code. This starts ocw-desktop.exe as
  a shell would (one process, its exit code awaited) with the hidden
  `--relaunch-test STEPS` and checks:

  - adapter,reset,exit:7 - three starts; the process started here stays
    alive until the last start has ended (it never returns early), every
    later start is a child of the one before, the exit code is 7, nothing
    is left over;
  - reset, then the started process is killed (the kiosk's stop) - the
    restarted app ends with it (job object), no orphan.

  Needs a desktop to open the window on: over SSH run it through
  scripts/win-gui-run.ps1 (the build user's logged-in session).

.EXAMPLE
  scripts\test-relaunch.ps1 -Exe target\debug\ocw-desktop.exe -Out test-output\relaunch-windows
#>
[CmdletBinding()]
param(
    [string]$Exe = "target\debug\ocw-desktop.exe",
    [string]$Out = "test-output\relaunch-windows",
    [int]$TimeoutSec = 600
)
$ErrorActionPreference = "Stop"
# A test run: no sound on a real speaker, no real microphone (spec 11.4).
if ($env:OCW_AUDIO -ne 'on') { $env:OCW_AUDIO = 'off' }
# The app's own empty config, data and activities folders (spec 11.4).
$folders = Join-Path $env:TEMP "ocw-relaunch-$PID"
$env:OCW_CONFIG_DIR = Join-Path $folders 'config'
$env:OCW_DATA_DIR = Join-Path $folders 'data'
$env:OCW_ACTIVITIES_DIR = Join-Path $folders 'Activities\OCW'
New-Item -ItemType Directory -Force -Path $Out, $env:OCW_CONFIG_DIR, $env:OCW_DATA_DIR, $env:OCW_ACTIVITIES_DIR | Out-Null
$exePath = (Resolve-Path $Exe).Path
$name = [IO.Path]::GetFileNameWithoutExtension($exePath)
$fails = New-Object System.Collections.Generic.List[string]
$base = @("--virtual", "--record", "false", "--random-start", "false", "--real-weather", "false", "--window", "1280x720")

function Get-Starts([string]$log) {
    $text = if (Test-Path -LiteralPath $log) { Get-Content -Raw -LiteralPath $log } else { "" }
    @([regex]::Matches("$text", "ocw-desktop: process (\d+), start (\d+)") |
        ForEach-Object { [pscustomobject]@{ Pid = [int]$_.Groups[1].Value; N = [int]$_.Groups[2].Value } })
}

# Get-Process, not CIM: Windows refuses CIM to a non-admin user over SSH.
function Get-AppProcs {
    @(Get-Process -Name $name -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $exePath } |
        ForEach-Object { [pscustomobject]@{ ProcessId = $_.Id } })
}

function Invoke-Scenario([string]$label, [string[]]$appArgs, [int]$expectCode, [int]$expectStarts, [switch]$KillAfterRestart) {
    $log = Join-Path $Out "$label.log"
    $outLog = Join-Path $Out "$label.out.log"
    Remove-Item -LiteralPath $log, $outLog -ErrorAction SilentlyContinue
    Remove-Item Env:\OCW_LAUNCH -ErrorAction SilentlyContinue
    $p = Start-Process -FilePath $exePath -ArgumentList ($base + $appArgs) -NoNewWindow -PassThru `
        -RedirectStandardError $log -RedirectStandardOutput $outLog
    $null = $p.Handle
    $t0 = Get-Date
    $seen = @{}
    $killed = $false
    while (-not $p.HasExited) {
        Start-Sleep -Milliseconds 300
        foreach ($s in (Get-Starts $log)) { $seen[$s.Pid] = $s.N }
        if ($KillAfterRestart -and -not $killed -and $seen.Count -ge 2) {
            Start-Sleep -Seconds 3
            Stop-Process -Id $p.Id -Force
            $killed = $true
        }
        if (((Get-Date) - $t0).TotalSeconds -gt $TimeoutSec) {
            $fails.Add("${label}: timed out"); Stop-Process -Id $p.Id -Force; break
        }
    }
    $p.WaitForExit()
    $endedAt = Get-Date
    Start-Sleep -Seconds 2
    $starts = Get-Starts $log
    $left = @(Get-AppProcs | Where-Object { $seen.ContainsKey([int]$_.ProcessId) -or ($starts | Where-Object Pid -eq ([int]$_.ProcessId)) })
    if ($left.Count -gt 0) {
        $fails.Add("${label}: left running after the started process ended: " + (($left | ForEach-Object ProcessId) -join ", "))
        $left | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    }
    $ns = @($starts | ForEach-Object N)
    if (-not $KillAfterRestart) {
        if (($ns -join ",") -ne ((0..($expectStarts - 1)) -join ",")) { $fails.Add("${label}: starts " + ($ns -join ",") + ", expected $expectStarts") }
        if ($starts.Count -gt 0 -and $starts[0].Pid -ne $p.Id) { $fails.Add("${label}: start 0 is process $($starts[0].Pid), not the started $($p.Id)") }
        if ($p.ExitCode -ne $expectCode) { $fails.Add("${label}: exit code $($p.ExitCode), expected $expectCode") }
    } elseif ($ns.Count -lt 2) {
        $fails.Add("${label}: the restart did not come before the kill (starts " + ($ns -join ",") + ")")
    }
    "{0} {1}: process {2}, starts {3}, exit code {4}, {5:N0} s, log {6}" -f $(if ($fails | Where-Object { $_.StartsWith("${label}:") }) { "FAIL" } else { "ok  " }),
        $label, $p.Id, ($ns -join ","), $p.ExitCode, ($endedAt - $t0).TotalSeconds, $log
}

Invoke-Scenario "adapter-reset-exit7" @("--relaunch-test", "adapter,reset,exit:7") 7 3
Invoke-Scenario "reset-kill" @("--relaunch-test", "reset") 0 2 -KillAfterRestart
Remove-Item -Recurse -Force -LiteralPath $folders -ErrorAction SilentlyContinue
foreach ($f in $fails) { "     $f" }
if ($fails.Count -gt 0) { "relaunch test: $($fails.Count) failure(s)"; exit 1 }
"relaunch test: passed"
exit 0
