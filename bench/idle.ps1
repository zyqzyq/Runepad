#requires -Version 7.2
<#
Compare two isolated GPUI builds without activating the editor driver.
Leave the windows untouched. Each opens one empty tab without the editor driver.
summary.json contains metrics only. Keep the raw per-app sample.json files local.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Compare,
    [Parameter(Mandatory)][string]$Gpui,
    [Parameter(Mandatory)][string]$Out
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Windows performance counters are required.' }
. (Join-Path $PSScriptRoot 'common.ps1')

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
    if (!$image.Contains($Marker)) {
        throw "Requires a binary with the isolation marker $Marker."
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
    $info.Environment['RUNEPAD_GPUI_HOME'] = $dir
    $info.Environment['RUNEPAD_HOME'] = $dir
    $null = $info.Environment.Remove('RUNEPAD_LEGACY_DIR')
    Write-Host "$App"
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
        $windowMs=$watch.Elapsed.TotalMilliseconds
        Start-Sleep -Milliseconds 2500
        $before = Get-BenchSample $process
        $frequency = [Diagnostics.Stopwatch]::Frequency
        $spent = 1000 * ([Diagnostics.Stopwatch]::GetTimestamp() - $before.ticks) / $frequency
        Start-Sleep -Milliseconds ([Math]::Max(1, [int](3000 - $spent)))
        $after = Get-BenchSample $process
        $row = [ordered]@{ app = $App; case = 'blank'; settleSeconds = 2.5; mainWindowMs = $windowMs }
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
            if ($process.ExitCode -ne 0) { throw "$App exit code: $($process.ExitCode)" }
        } finally { $process.Dispose() }
    }
    $session = [IO.File]::ReadAllText((Join-Path $dir 'session.json')) | ConvertFrom-Json -AsHashtable
    $tab = $session.tabs[0]
    if ($session.tabs.Count -ne 1 -or $tab.filepath -or $tab.isDirty -or $tab.content -or
        $tab.doc.path -or $null -ne $tab.draft) {
        throw "$App did not close with a single clean blank tab."
    }
    if (!$row.stablePids) { Write-Warning "$App process tree changed. CPU and GPU rates unavailable." }
    return [pscustomobject]$row
}

$other = Resolve-IdleExecutable $Compare 'RUNEPAD_GPUI_HOME'
$gpuiExe = Resolve-IdleExecutable $Gpui 'RUNEPAD_GPUI_HOME'
Get-CimInstance Win32_Process -Filter "ProcessId = $PID" -Property ProcessId | Out-Null
$rows = @(
    foreach ($i in 1..3) {
        if ($i%2) {Invoke-IdleSample "Compare-$i" $other}
        Invoke-IdleSample "GPUI-$i" $gpuiExe
        if (!($i%2)) {Invoke-IdleSample "Compare-$i" $other}
    }
)
$rows | Export-Csv -NoTypeInformation -LiteralPath (Join-Path $Out 'summary.csv')
$rows | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Out 'summary.json')
$rows
