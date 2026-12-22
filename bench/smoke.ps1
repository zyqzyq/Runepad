#requires -Version 7.2
param([Parameter(Mandatory)][string]$Gpui)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$exe = (Resolve-Path -LiteralPath $Gpui).Path
if (![Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($exe)).Contains('RUNEPAD_GPUI_SMOKE')) {
    throw 'Requires an isolated build with --features bench.'
}
$homeDir = Join-Path ([IO.Path]::GetTempPath()) ('runepad-smoke-' + [Guid]::NewGuid().ToString('N'))
$result = Join-Path $homeDir 'checks.json'
$info = [Diagnostics.ProcessStartInfo]::new($exe)
$info.UseShellExecute = $false
$info.Environment['RUNEPAD_GPUI_HOME'] = $homeDir
$info.Environment['RUNEPAD_HOME'] = $homeDir
$null = $info.Environment.Remove('RUNEPAD_LEGACY_DIR')
$info.Environment['RUNEPAD_BENCH_RESULT'] = $result
$info.Environment['RUNEPAD_GPUI_SMOKE'] = '1'
$process = [Diagnostics.Process]::Start($info)
$watch = [Diagnostics.Stopwatch]::StartNew()
try {
    while (!(Test-Path -LiteralPath $result)) {
        if ($process.HasExited -or $watch.Elapsed.TotalSeconds -gt 45) { throw 'Smoke probe failed to report.' }
        Start-Sleep -Milliseconds 100
    }
    $checks = Get-Content -LiteralPath $result -Raw | ConvertFrom-Json -AsHashtable
    $checks | ConvertTo-Json
    foreach ($key in 'preedit','blockedClose','blockedNewTab','commit','backgroundDraft','switch','undo','redo','replace','twoDirty','flush','snapshot','fold') {
        if ($checks[$key] -ne $true) { throw "Failed check: $key" }
    }
} finally {
    if (!$process.HasExited) {
        $process.Refresh()
        if (!(Close-BenchWindow $process) -or !$process.WaitForExit(10000)) { throw "Unable to close test process $($process.Id)" }
    }
    $code=$process.ExitCode
    $process.Dispose()
    if ($code -ne 0) { throw "Application exit code $code" }
    Write-Host "Isolated test profile: $homeDir"
}
