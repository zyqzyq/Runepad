#requires -Version 7.2
<#
Use the regular GPUI release binary and the original three-round run.ps1 output.
Only the copied profile is launched. Keep the window untouched. summary.json
contains no filenames, paths, process identifiers or document text.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Gpui,
    [Parameter(Mandatory)][string]$Runs,
    [Parameter(Mandatory)][string]$Out
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Requires Windows desktop window titles.' }
$exe = (Resolve-Path -LiteralPath $Gpui).Path
$image = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($exe))
if (!$image.Contains('RUNEPAD_GPUI_HOME') -or $image.Contains('RUNEPAD_BENCH_RESULT')) {
    throw 'Use the ordinary GPUI release binary without the bench feature.'
}
$Runs = (Resolve-Path -LiteralPath $Runs).Path
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
if (Test-Path -LiteralPath $Out) { throw 'Choose a new output directory.' }
$production = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Runepad-GPUI'
if ($Out.StartsWith($production, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Choose an output directory outside the user profile of the editor.'
}

function Test-RecoveryDraft([string]$File, [string]$Fixture, [string]$Expected) {
    if (![IO.File]::Exists($File)) { return $false }
    $state = [IO.File]::ReadAllText($File) | ConvertFrom-Json -AsHashtable
    if ($state.version -ne 1 -or $state.tabs.Count -ne 1 -or
        $state.layout.active -ne 0 -or $state.layout.root) { return $false }
    $tab = $state.tabs[0]
    $target = $tab.doc.path -replace '^\\\\\?\\', ''
    return $target -eq $Fixture -and $tab.doc.encoding -eq 'UTF-8' -and $tab.doc.eol -eq 'LF' -and
        [string]::Equals($tab.draft, $Expected, [StringComparison]::Ordinal)
}

# Verify the source fixture byte-for-byte independently of the editor snapshots.
$fixture = [IO.Path]::GetFullPath((Join-Path $Runs 'fixtures/10-MiB.txt'))
$line = 'Runepad 0123456789 abcdef '.PadRight(63) + [char]10
$text = $line * (10MB / 64)
$digest = [Security.Cryptography.SHA256]::HashData([Text.Encoding]::ASCII.GetBytes($text))
$originalHash = [Convert]::ToHexString($digest)
$originalTime = [IO.File]::GetLastWriteTimeUtc($fixture)
if ((Get-FileHash -LiteralPath $fixture -Algorithm SHA256).Hash -ne $originalHash) {
    throw 'The original 10 MiB fixture differs from the benchmark generator.'
}
$expected = ('x' * 21) + $text
$checks = foreach ($round in 1..3) {
    $gpuiDir = Join-Path $Runs "r$round-GPUI-10/10"
    $tauriDir = Join-Path $Runs "r$round-Tauri-10/10"
    foreach ($dir in $gpuiDir, $tauriDir) {
        # A missing test directory is not evidence of a missing session.
        $app = [IO.File]::ReadAllText((Join-Path $dir 'app.json')) | ConvertFrom-Json -AsHashtable
        if ($app.error -or $app.chars -ne 10MB -or $app.tabs -ne 1 -or
            $null -eq $app.firstEndEpochMs -or $app.editMs.Count -ne 20) {
            throw "Incomplete benchmark in round $round."
        }
    }
    $file = Join-Path $gpuiDir 'session.json'
    [pscustomobject]@{
        round = $round
        gpuiDraftMatches = Test-RecoveryDraft $file $fixture $expected
        gpuiSessionBytes = if ([IO.File]::Exists($file)) { (Get-Item -LiteralPath $file).Length }
        tauriSession = [IO.File]::Exists((Join-Path $tauriDir 'session.json'))
        tauriPreview = [IO.File]::Exists((Join-Path $tauriDir 'session.preview.json'))
    }
}
if (!$checks[0].gpuiDraftMatches) { throw 'Cannot launch an unverified first-round draft.' }

$profileDir = Join-Path $Out 'profile'
[IO.Directory]::CreateDirectory($profileDir) | Out-Null
$seed = Join-Path $Runs 'r1-GPUI-10/10/session.json'
$copy = Join-Path $profileDir 'session.json'
$seedHash = (Get-FileHash -LiteralPath $seed -Algorithm SHA256).Hash
[IO.File]::Copy($seed, $copy)
if (!(Test-RecoveryDraft $copy $fixture $expected)) { throw 'Invalid copied session.' }
$initialTime = [IO.File]::GetLastWriteTimeUtc($copy)
$info = [Diagnostics.ProcessStartInfo]::new($exe)
$info.UseShellExecute = $false
$info.WorkingDirectory = $profileDir
$info.Environment['RUNEPAD_GPUI_HOME'] = $profileDir
$info.Environment.Remove('RUNEPAD_BENCH_RESULT') | Out-Null
$info.Environment.Remove('RUNEPAD_GPUI_SMOKE') | Out-Null
$watch = [Diagnostics.Stopwatch]::StartNew()
$process = [Diagnostics.Process]::Start($info)
$dirtyTitle = $false
try {
    while ($watch.Elapsed.TotalSeconds -lt 45) {
        $process.Refresh()
        if ($process.HasExited) { throw 'Editor exited before restoration.' }
        $title = $process.MainWindowTitle
        if ($title.Contains('10-MiB.txt') -and $title.Contains([char]0x2022)) {
            $dirtyTitle = $true
            break
        }
        [Threading.Thread]::Sleep(20)
    }
    # Make a close-time write distinguishable from an earlier autosave.
    $beforeClose = [IO.File]::GetLastWriteTimeUtc($copy)
} finally {
    try {
        $process.Refresh()
        if ($process.HasExited -or !$process.CloseMainWindow() -or !$process.WaitForExit(30000)) {
            throw 'Could not confirm a normal window close. No process was killed.'
        }
        if ($process.ExitCode -ne 0) { throw 'Editor returned a nonzero exit code.' }
    } finally { $process.Dispose() }
}

$written = [IO.File]::GetLastWriteTimeUtc($copy)
$summary = [ordered]@{
    fixtureBytes = $text.Length
    draftBytes = $expected.Length
    rounds = $checks
    gpuiMatchingDrafts = @($checks | Where-Object gpuiDraftMatches).Count
    tauriSessions = @($checks | Where-Object tauriSession).Count
    tauriPreviews = @($checks | Where-Object tauriPreview).Count
    dirtyTitleObserved = $dirtyTitle
    cleanExit = $true
    sessionRewrittenOnClose = $written -gt $initialTime -and $written -gt $beforeClose
    restoredDraftMatches = Test-RecoveryDraft $copy $fixture $expected
    fullSnapshotByteIdentical = (Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash -eq $seedHash
    sourceSnapshotUnchanged = (Get-FileHash -LiteralPath $seed -Algorithm SHA256).Hash -eq $seedHash
    originalFileUnchanged = [IO.File]::GetLastWriteTimeUtc($fixture) -eq $originalTime -and
        (Get-FileHash -LiteralPath $fixture -Algorithm SHA256).Hash -eq $originalHash
}
$json = $summary | ConvertTo-Json -Depth 5
$json | Set-Content -LiteralPath (Join-Path $Out 'summary.json')
$json
if ($summary.gpuiMatchingDrafts -ne 3 -or !$dirtyTitle -or !$summary.sessionRewrittenOnClose -or
    !$summary.restoredDraftMatches -or !$summary.sourceSnapshotUnchanged -or !$summary.originalFileUnchanged) {
    throw 'Recovery checks failed. Review summary.json.'
}
