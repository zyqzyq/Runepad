# Shared by Windows desktop regressions. Only address direct child windows
# with a unique synthetic profile. Do not touch an installed Runepad profile.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::UserInteractive) { throw 'Requires an interactive Windows desktop.' }

function New-RunepadFixture([string]$Executable) {
    $binary = (Resolve-Path -LiteralPath $Executable).Path
    $image = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($binary))
    if (!$image.Contains('RUNEPAD_HOME') -or $image.Contains('RUNEPAD_BENCH_RESULT')) {
        throw 'Use the ordinary Runepad Release build.'
    }
    $root = Join-Path ([IO.Path]::GetTempPath()) ('runepad-desktop-' + [guid]::NewGuid().ToString('N'))
    $homeDir = Join-Path $root '测试会话'
    $null = [IO.Directory]::CreateDirectory($homeDir)
    $doc = Join-Path $root '窗口验收.txt'
    [IO.File]::WriteAllText($doc, 'fixture')
    return [pscustomobject]@{
        Binary = $binary; Root = $root; Profile = $homeDir; File = $doc
        Session = Join-Path $homeDir 'session.json'
        Children = [Collections.Generic.List[Diagnostics.Process]]::new()
        Checks = [Collections.Generic.List[string]]::new()
    }
}

function Assert-DesktopCase($Fixture, [bool]$Success, [string]$Label) {
    if (!$Success) { throw "Failed: $Label" }
    $Fixture.Checks.Add($Label)
    Write-Verbose "Passed: $Label"
}

function Start-RunepadFixture($Fixture, [switch]$OpenFile) {
    $info = [Diagnostics.ProcessStartInfo]::new($Fixture.Binary)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $Fixture.Root
    foreach ($name in @($info.Environment.Keys)) {
        if ($name -like 'RUNEPAD_*') { $null = $info.Environment.Remove($name) }
    }
    $info.Environment['RUNEPAD_HOME'] = $Fixture.Profile
    $info.Environment['RUNEPAD_GPUI_HOME'] = $Fixture.Profile
    if ($OpenFile) { $info.ArgumentList.Add($Fixture.File) }
    $child = [Diagnostics.Process]::Start($info)
    $Fixture.Children.Add($child)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while ($timer.Elapsed.TotalSeconds -lt 20) {
        $child.Refresh()
        if ($child.HasExited) { throw 'Test process exited before opening the document.' }
        if ($child.MainWindowHandle -ne [IntPtr]::Zero -and
            $child.MainWindowTitle.Contains([IO.Path]::GetFileName($Fixture.File)) -and
            [IO.File]::Exists($Fixture.Session)) {
            Start-Sleep -Milliseconds 280
            return $child
        }
        Start-Sleep -Milliseconds 80
    }
    throw 'Test window was not ready in time.'
}

function Close-RunepadFixture($Fixture, [Diagnostics.Process]$Child) {
    if (!$Fixture.Children.Contains($Child) -or $Child.HasExited -or !$Child.CloseMainWindow() -or
        !$Child.WaitForExit(12000) -or $Child.ExitCode -ne 0) { throw 'Could not verify normal exit of the test window.' }
    return [IO.File]::ReadAllText($Fixture.Session) | ConvertFrom-Json -AsHashtable
}

function Complete-RunepadFixture($Fixture) {
    $report = [ordered]@{ binarySha256 = (Get-FileHash -LiteralPath $Fixture.Binary).Hash
        passed = $Fixture.Checks.Count; checks = $Fixture.Checks }
    [IO.File]::WriteAllText((Join-Path $Fixture.Root 'results.json'), ($report | ConvertTo-Json))
    $report | ConvertTo-Json
}

function Stop-RunepadFixture($Fixture) {
    foreach ($child in $Fixture.Children) {
        if (!$child.HasExited) {
            $null = $child.CloseMainWindow()
            if (!$child.WaitForExit(4000)) { $child.Kill(); $null = $child.WaitForExit(5000) }
        }
        $child.Dispose()
    }
}

if (!('RunepadDesktop' -as [type])) {
    Add-Type -Path (Join-Path $PSScriptRoot 'desktop-fixture.cs')
}
