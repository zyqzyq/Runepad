#requires -Version 7.2
<#
Use the Tauri -Variant bench build and the ordinary GPUI release binary.
Leave the windows untouched. Each opens one empty tab without the editor driver.
summary.json contains metrics only. Keep the raw per-app sample.json files local.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Tauri,
    [Parameter(Mandatory)][string]$Gpui,
    [Parameter(Mandatory)][string]$Out
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Windows performance counters are required.' }
. (Join-Path $PSScriptRoot 'common.ps1')

$appId = 'com.zyqzyq.runepad.bench'
$measure = Join-Path ([Environment]::GetFolderPath('ApplicationData')) $appId
$sessionNames = @('session.json', 'session.preview.json')
Assert-EmptyMeasureDirectory
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
if (Test-Path -LiteralPath $Out) { throw "Choose a new output directory: $Out" }
foreach ($folder in @('ApplicationData', 'LocalApplicationData')) {
    foreach ($profileName in @('com.zyqzyq.runepad', 'Runepad-GPUI')) {
        $profileRoot = Join-Path ([Environment]::GetFolderPath($folder)) $profileName
        if ($Out.StartsWith($profileRoot, [StringComparison]::OrdinalIgnoreCase)) {
            throw 'Choose an output directory outside the app profiles.'
        }
    }
}

function Resolve-IdleExecutable([string]$File, [string]$Marker) {
    $path = (Resolve-Path -LiteralPath $File).Path
    $image = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($path))
    if (!$image.Contains($Marker) -or $image.Contains('RUNEPAD_BENCH_RESULT')) {
        throw "Requires an uninstrumented binary with the isolation marker $Marker."
    }
    return $path
}

function Invoke-IdleSample([string]$App, [string]$Executable) {
    $dir = Join-Path $Out $App
    [IO.Directory]::CreateDirectory($dir) | Out-Null
    $info = [Diagnostics.ProcessStartInfo]::new($Executable)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $dir
    $info.Environment.Remove('RUNEPAD_BENCH_RESULT') | Out-Null
    $info.Environment.Remove('RUNEPAD_GPUI_SMOKE') | Out-Null
    if ($App -eq 'Tauri') {
        Assert-EmptyMeasureDirectory
    } else {
        $info.Environment['RUNEPAD_GPUI_HOME'] = $dir
    }
    Write-Host "$App  Waiting 10 seconds after window detection, then measuring 30 seconds."
    $epoch = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    $process = [Diagnostics.Process]::Start($info)
    $watch = [Diagnostics.Stopwatch]::StartNew()
    try {
        do {
            $process.Refresh()
            if ($process.HasExited) { throw "$App exited before the window appeared." }
            if ($process.MainWindowHandle -ne [IntPtr]::Zero) { break }
            if ($watch.Elapsed.TotalSeconds -ge 45) { throw "$App window timed out." }
            [Threading.Thread]::Sleep(10)
        } while ($true)
        Start-Sleep -Seconds 10
        $before = Get-BenchSample $process
        $frequency = [Diagnostics.Stopwatch]::Frequency
        $spent = 1000 * ([Diagnostics.Stopwatch]::GetTimestamp() - $before.ticks) / $frequency
        Start-Sleep -Milliseconds ([Math]::Max(1, [int](30000 - $spent)))
        $after = Get-BenchSample $process
        $row = [ordered]@{ app = $App; case = 'blank'; settleSeconds = 10 }
        $row += Get-IdleMetrics $before $after
        $raw = @{ summary = $row; before = $before; after = $after; stopwatchFrequency = $frequency }
        $raw | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath (Join-Path $dir 'sample.json')
    } finally {
        try {
            if (!$process.HasExited) {
                $process.Refresh()
                if (!$process.CloseMainWindow() -or !$process.WaitForExit(30000)) {
                    throw "Could not close $App. No sessions moved and no process killed."
                }
            }
            if ($App -eq 'Tauri') {
                Save-BenchSession -RunDir $dir -Inputs @() -StartEpoch $epoch
            }
            if ($process.ExitCode -ne 0) { throw "$App exit code: $($process.ExitCode)" }
        } finally { $process.Dispose() }
    }
    $session = [IO.File]::ReadAllText((Join-Path $dir 'session.json')) | ConvertFrom-Json -AsHashtable
    $tab = $session.tabs[0]
    if ($session.tabs.Count -ne 1 -or $tab.filepath -or $tab.isDirty -or $tab.content -or
        $tab.doc.path -or $null -ne $tab.draft) {
        throw "$App did not close with a single clean blank tab."
    }
    if ($App -eq 'Tauri' -and !$row.webviewProcesses) { throw 'Incomplete WebView2 process tree.' }
    if (!$row.stablePids) { Write-Warning "$App process tree changed. CPU and GPU rates unavailable." }
    return [pscustomobject]$row
}

$tauriExe = Resolve-IdleExecutable $Tauri $appId
$gpuiExe = Resolve-IdleExecutable $Gpui 'RUNEPAD_GPUI_HOME'
Get-CimInstance Win32_Process -Filter "ProcessId = $PID" -Property ProcessId | Out-Null
$rows = @(
    Invoke-IdleSample 'Tauri' $tauriExe
    Invoke-IdleSample 'GPUI' $gpuiExe
)
$rows | Export-Csv -NoTypeInformation -LiteralPath (Join-Path $Out 'summary.csv')
$rows | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Out 'summary.json')
$rows
