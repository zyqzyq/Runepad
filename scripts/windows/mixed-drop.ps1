#requires -Version 7.2
# Manual Explorer drag, automatic verification against the final checkpoint.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Exe)
. (Join-Path $PSScriptRoot 'desktop-fixture.ps1')

function Get-OrdinaryPath([string]$Path) {
    if ($Path.StartsWith('\\?\UNC\')) { return '\\' + $Path.Substring(8) }
    if ($Path.StartsWith('\\?\')) { return $Path.Substring(4) }
    return $Path
}

$test = New-RunepadFixture $Exe
try {
    $source = Join-Path $test.Root ('Runepad-Mixed-' + [guid]::NewGuid().ToString('N').Substring(0,8))
    $existing = Join-Path $test.Root '原目录'
    $null = [IO.Directory]::CreateDirectory($existing)
    $folders = foreach ($name in 'Atlas', '笔记 B') {
        $folder = Join-Path $source $name
        $null = [IO.Directory]::CreateDirectory($folder)
        [IO.File]::WriteAllText((Join-Path $folder 'nested.txt'), 'Not selected')
        $folder
    }
    $files = foreach ($name in 'one.txt', '日志 2.md') {
        $file = Join-Path $source $name
        [IO.File]::WriteAllText($file, "Selected $name")
        $file
    }
    $checksums = Get-ChildItem -LiteralPath $source -Recurse -File | Get-FileHash
    $initial = @{
        version = 1
        layout = @{
            active = 1; locale = 'zh-CN'; root = $existing; collapsed = $false
            window = @{ x = 80; y = 80; width = 1000; height = 660; maximized = $true }
        }
        tabs = @(
            @{ doc = @{ path = $null; encoding = 'UTF-8'; eol = 'LF'; fingerprint = $null }
               draft = 'Keep this draft'; position = @(0,0) }
            @{ doc = @{ path = $test.File; encoding = 'UTF-8'; eol = 'LF'; fingerprint = $null }
               draft = $null; position = @(0,0) }
        )
    }
    [IO.File]::WriteAllText($test.Session, ($initial | ConvertTo-Json -Depth 8))
    $app = Start-RunepadFixture $test
    Write-Host "Isolated drag source: $source"
    Write-Host 'Select all four items in this folder and drag them together into the test editor.'
    Write-Host 'Check both tabs, repeat the drop, then close the test editor window to verify.'
    $open = [Diagnostics.ProcessStartInfo]::new($source)
    $open.UseShellExecute = $true
    $null = [Diagnostics.Process]::Start($open)
    $app.WaitForExit()
    Assert-DesktopCase $test ($app.ExitCode -eq 0) 'Normal exit'
    $state = [IO.File]::ReadAllText($test.Session) | ConvertFrom-Json -AsHashtable
    $roots = @($state.layout.roots | ForEach-Object { Get-OrdinaryPath $_.path })
    Assert-DesktopCase $test ($roots.Count -eq 3 -and $roots[0] -eq $existing -and
        $folders[0] -in $roots -and $folders[1] -in $roots) 'Original root and both selected folders exactly once'
    Assert-DesktopCase $test ($state.tabs.Count -eq 4 -and $state.tabs[0].draft -ceq 'Keep this draft' -and
        (Get-OrdinaryPath $state.tabs[1].doc.path) -eq $test.File) 'Existing draft and tab retained'
    $opened = @($state.tabs[2..3] | ForEach-Object { Get-OrdinaryPath $_.doc.path })
    Assert-DesktopCase $test ($files[0] -in $opened -and $files[1] -in $opened) 'Only the two selected files opened'
    foreach ($entry in $checksums) {
        Assert-DesktopCase $test ((Get-FileHash -LiteralPath $entry.Path).Hash -eq $entry.Hash) 'Source file unchanged'
    }
    Complete-RunepadFixture $test
} finally {
    Stop-RunepadFixture $test
}
