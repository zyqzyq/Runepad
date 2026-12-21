#requires -Version 7.2
<#
Run from pwsh on an interactive Windows desktop. Supply instrumented binaries.
Each invocation needs a new output directory. Results include per-run app.json,
sample.json (process and GPU counters), session files, and a flat summary.csv.
Reading the binaries and generating fixtures warms the cache. These are process
starts, not cold-boot measurements. No input is sent to any desktop window.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Tauri,
    [Parameter(Mandatory)][string]$Gpui,
    [Parameter(Mandatory)][string]$Out,
    [ValidateRange(1, 100)][int]$Rounds = 3,
    [string[]]$Cases = @('blank', '1', '5', '10', 'tabs32', 'restore32')
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Windows performance counters are required.' }
$appId = 'com.zyqzyq.runepad.measure'
$measure = Join-Path ([Environment]::GetFolderPath('ApplicationData')) $appId
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
$sessionNames = @('session.json', 'session.preview.json')

function Resolve-BenchExecutable([string]$File, [string]$Marker) {
    $path = (Resolve-Path -LiteralPath $File).Path
    $image = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($path))
    if (!$image.Contains($Marker) -or !$image.Contains('RUNEPAD_BENCH_RESULT')) {
        throw "Missing benchmark or isolation marker in $path. Refusing to start."
    }
    return $path
}

. (Join-Path $PSScriptRoot 'common.ps1')

function Invoke-BenchRun([string]$App, [string]$Case, [int]$Round, [string]$Group, [string[]]$Inputs) {
    $runDir = Join-Path $Group $Case
    [IO.Directory]::CreateDirectory($runDir) | Out-Null
    $result = Join-Path $runDir 'app.json'
    $info = [Diagnostics.ProcessStartInfo]::new($binaries[$App])
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $runDir
    $info.Environment['RUNEPAD_BENCH_RESULT'] = $result
    $info.Environment['RUNEPAD_GPUI_HOME'] = Join-Path $Group 'gpui-home'
    if ($App -eq 'Tauri') {
        Assert-EmptyMeasureDirectory
        if ($Case -eq 'restore32') {
            foreach ($name in $sessionNames) {
                $seed = Join-Path $Group "tabs32/$name"
                if (!(Test-Path -LiteralPath $seed)) { throw "Missing seed: $seed" }
            }
            foreach ($name in $sessionNames) {
                $seed = Join-Path $Group "tabs32/$name"
                [IO.File]::Copy($seed, (Join-Path $measure $name))
            }
        }
    }
    if ($Case -ne 'restore32') {
        foreach ($file in $Inputs) { $info.ArgumentList.Add($file) }
    }
    Write-Host "Round $Round  $App  $Case"
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = $info
    $watch = [Diagnostics.Stopwatch]::new()
    $epoch = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    $watch.Start()
    if (!$process.Start()) { throw "Could not start $App" }
    try {
        do {
            $process.Refresh()
            if ($process.HasExited) { throw "$App exited before the window appeared." }
            if ($process.MainWindowHandle -ne [IntPtr]::Zero) { break }
            if ($watch.Elapsed.TotalSeconds -ge 45) { throw "$App window timed out." }
            [Threading.Thread]::Sleep(10)
        } while ($true)
        $windowMs = [Math]::Round($watch.Elapsed.TotalMilliseconds, 2)
        $report = $null
        while (!$report) {
            if ($process.HasExited) { throw "$App exited before reporting." }
            if ($watch.Elapsed.TotalSeconds -ge 120) { throw "Missing or incomplete report: $result" }
            if ([IO.File]::Exists($result)) {
                try { $report = [IO.File]::ReadAllText($result) | ConvertFrom-Json -AsHashtable }
                catch { $report = $null } # writer may still be flushing
            }
            if (!$report) { [Threading.Thread]::Sleep(10) }
        }
        $reportMs = [Math]::Round($watch.Elapsed.TotalMilliseconds, 2)
        Start-Sleep -Milliseconds 2500
        $before = Get-BenchSample $process
        $spent = 1000 * ([Diagnostics.Stopwatch]::GetTimestamp() - $before.ticks) / [Diagnostics.Stopwatch]::Frequency
        Start-Sleep -Milliseconds ([Math]::Max(1, [int](3000 - $spent)))
        $after = Get-BenchSample $process
        $expectedChars = if ($Inputs.Count) { (Get-Item -LiteralPath $Inputs[0]).Length } else { 0 }
        $expectedTabs = [Math]::Max(1, $Inputs.Count)
        if (!$report.error -and (($null -ne $report.chars -and $report.chars -ne $expectedChars) -or
            ($null -ne $report.tabs -and $report.tabs -ne $expectedTabs))) {
            $report.error = "Expected $expectedTabs tab(s), $expectedChars ASCII characters in the active editor."
        }
        $row = [ordered]@{
            round = $Round; app = $App; case = $Case; pid = $process.Id
            startEpochMs = $epoch; mainWindowMs = $windowMs
            readyMs = if ($report.readyEpochMs) { $report.readyEpochMs - $epoch }
            firstEndMs = if ($report.firstEndEpochMs) { $report.firstEndEpochMs - $epoch }
            reportMs = $reportMs; chars = $report.chars; tabs = $report.tabs
            error = $report.error
        }
        $row += Get-IdleMetrics $before $after
        $sample = @{ summary = $row; before = $before; after = $after; stopwatchFrequency = [Diagnostics.Stopwatch]::Frequency }
        $sample | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath (Join-Path $runDir 'sample.json')
        [pscustomobject]$row | Export-Csv -LiteralPath (Join-Path $Out 'summary.csv') -Append -NoTypeInformation
    } finally {
        try {
            if (!$process.HasExited) {
                $process.Refresh()
                if (!$process.CloseMainWindow() -or !$process.WaitForExit(30000)) {
                    throw "Window did not close. Process $($process.Id) left running. No files moved."
                }
            }
            if ($App -eq 'Tauri') { Save-BenchSession $runDir $Inputs $epoch }
            else {
                $state = Join-Path $Group 'gpui-home/session.json'
                if (Test-Path -LiteralPath $state) {
                    [IO.File]::Copy($state, (Join-Path $runDir 'session.json'))
                }
            }
            if ($process.ExitCode -ne 0) { throw "$App exit code: $($process.ExitCode)" }
        } finally { $process.Dispose() }
    }
    if ($report.error) { Write-Warning "$App $Case instrumentation: $($report.error)" }
}

$selected = foreach ($name in ($Cases -split ',')) {
    switch -Regex ($name.Trim()) {
        '^(blank|restore32)$' { $name.Trim().ToLowerInvariant() }
        '^(1|5|10)(Mi?B)?$' { $Matches[1] }
        '^(tabs32|32tabs|32)$' { 'tabs32' }
        default { throw "Unknown case: $name" }
    }
}
if (!$selected) { throw 'Choose at least one case.' }
if ($selected -contains 'restore32') { $selected = @($selected) + 'tabs32' }
if (Test-Path -LiteralPath $Out) { throw "Choose a new output directory: $Out" }
foreach ($folder in @('ApplicationData', 'LocalApplicationData')) {
    $protected = Join-Path ([Environment]::GetFolderPath($folder)) 'com.zyqzyq.runepad'
    if ($Out.StartsWith($protected, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Choose an output directory outside the app profiles.'
    }
}
$binaries = @{
    Tauri = Resolve-BenchExecutable $Tauri $appId
    GPUI = Resolve-BenchExecutable $Gpui 'RUNEPAD_GPUI_HOME'
}
Assert-EmptyMeasureDirectory
Get-CimInstance Win32_Process -Filter "ProcessId = $PID" -Property ProcessId | Out-Null
$fixtures = Join-Path $Out 'fixtures'
[IO.Directory]::CreateDirectory($fixtures) | Out-Null
$line = 'Runepad 0123456789 abcdef '.PadRight(63) + [char]10
$inputs = @{ blank = @(); tabs32 = @() }
foreach ($size in '1', '5', '10') {
    $path = Join-Path $fixtures "$size-MiB.txt"
    [IO.File]::WriteAllText($path, ($line * ([int]$size * 1MB / 64)), [Text.Encoding]::ASCII)
    $inputs[$size] = @($path)
}
foreach ($index in 1..32) {
    $path = Join-Path $fixtures ('tab-{0:D2}.txt' -f $index)
    [IO.File]::WriteAllText($path, ($line * 256), [Text.Encoding]::ASCII)
    $inputs.tabs32 += $path
}
foreach ($round in 1..$Rounds) {
    $order = $round
    foreach ($case in 'blank', '1', '5', '10', 'tabs32') {
        if ($case -notin $selected) { continue }
        $apps = if ($order++ % 2) { 'Tauri', 'GPUI' } else { 'GPUI', 'Tauri' }
        foreach ($app in $apps) {
            $group = Join-Path $Out "r$round-$app-$case"
            Invoke-BenchRun $app $case $round $group $inputs[$case]
            if ($case -eq 'tabs32' -and $selected -contains 'restore32') {
                Invoke-BenchRun $app 'restore32' $round $group $inputs[$case]
            }
        }
    }
}
Write-Host "Results: $(Join-Path $Out 'summary.csv')"
