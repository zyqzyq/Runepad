#requires -Version 7.2
[CmdletBinding(DefaultParameterSetName = 'Check')]
param(
    [string]$Exe = (Join-Path $PSScriptRoot '../../target/release/runepad.exe'),
    [Parameter(ParameterSetName = 'Check')][switch]$CheckOnly,
    [Parameter(ParameterSetName = 'Run')][switch]$Interactive
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Test-SaveState($State, [string]$File, [byte[]]$Bytes, [string]$Disk, $Draft, [string]$Baseline) {
    if ($State.version -ne 1 -or $State.tabs.Count -ne 1 -or $State.layout.active -ne 0) { return $false }
    $tab = $State.tabs[0]
    $path = [string]$tab.doc.path
    if ($path.StartsWith('\\?\')) { $path = $path.Substring(4) }
    if ($path -ne $File -or !$tab.Contains('draft') -or $tab.draft -cne $Draft -or
        $tab.doc.fingerprint -cnotmatch '^[0-9a-f]{64}$' -or
        ($Baseline -and $tab.doc.fingerprint -cne $Baseline)) { return $false }
    return [Convert]::ToHexString($Bytes) -ceq [Convert]::ToHexString([Text.Encoding]::UTF8.GetBytes($Disk))
}

# Keep the default mode usable without a Windows desktop or a built binary.
if (!$Interactive) {
    $file = 'C:\synthetic\窗口验收.txt'
    $hash = 'b' * 64
    $tab = @{ doc = @{ path = '\\?\' + $file; fingerprint = $hash }; draft = '1fixture' }
    $state = @{ version = 1; layout = @{ active = 0 }; tabs = @($tab) }
    $bytes = [Text.Encoding]::UTF8.GetBytes('fixture')
    $saved = [Text.Encoding]::UTF8.GetBytes('1fixture')
    $checks = [ordered]@{
        retainedDraft = Test-SaveState $state $file $bytes 'fixture' '1fixture' $hash
        wrongPath = !(Test-SaveState $state 'other.txt' $bytes 'fixture' '1fixture' $hash)
        wrongBaseline = !(Test-SaveState $state $file $bytes 'fixture' '1fixture' ('a' * 64))
        unexpectedWrite = !(Test-SaveState $state $file $saved 'fixture' '1fixture' $hash)
        staleDraft = !(Test-SaveState $state $file $bytes 'fixture' '21fixture' $hash)
    }
    $tab.draft = $null
    $checks.falseSuccess = !(Test-SaveState $state $file $bytes 'fixture' '1fixture' $hash)
    $checks.cleanSave = Test-SaveState $state $file $saved '1fixture' $null ''
    $tab.draft = ''
    $checks.emptyDraft = !(Test-SaveState $state $file $saved '1fixture' $null '')
    $tab.Remove('draft')
    $checks.missingDraft = !(Test-SaveState $state $file $saved '1fixture' $null '')
    foreach ($name in $checks.Keys) {
        if (!$checks[$name]) { throw "Failed self-check $name" }
    }
    [ordered]@{ mode = 'CheckOnly'; syntheticChecks = $checks.Count; interactiveRun = $false } | ConvertTo-Json
    return
}

. (Join-Path $PSScriptRoot 'desktop-fixture.ps1')
if ([Console]::IsInputRedirected) { throw 'Interactive verification requires an attached console.' }

function Set-FixtureReadOnly($Fixture, [bool]$Value) {
    $file = [IO.FileInfo]::new($Fixture.File)
    if ($file.FullName -ne (Join-Path $Fixture.Root '窗口验收.txt') -or !$file.Exists -or
        (($file.Attributes -bor $file.Directory.Attributes) -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Expected the original isolated test document.'
    }
    $file.IsReadOnly = $Value
    $file.Refresh()
    if ($file.IsReadOnly -ne $Value) { throw 'Could not set the read-only attribute.' }
}

function Confirm-SaveStep([string]$Instruction) {
    Write-Host $Instruction
    Write-Host '完成且观察一致后回到终端按 Enter，结果不符请按 Esc 停止。'
    while ($true) {
        switch ([Console]::ReadKey($true).Key) {
            'Enter' { return }
            'Escape' { throw 'Manual verification stopped.' }
        }
    }
}

function Wait-SaveState($Fixture, $Child, [string]$File, [string]$Disk, $Draft, [string]$Baseline, [string]$Label) {
    $title = [IO.Path]::GetFileName($File) + ' — Runepad'
    if ($null -ne $Draft) { $title = '• ' + $title }
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while ($timer.Elapsed.TotalSeconds -lt 12) {
        $Child.Refresh()
        if ($Child.HasExited) { throw 'The isolated window closed unexpectedly.' }
        try {
            $state = [IO.File]::ReadAllText($Fixture.Session) | ConvertFrom-Json -AsHashtable
            $bytes = [IO.File]::ReadAllBytes($File)
            if ($Child.MainWindowTitle -ceq $title -and
                (Test-SaveState $state $File $bytes $Disk $Draft $Baseline)) {
                Assert-DesktopCase $Fixture $true $Label
                return $state.tabs[0].doc.fingerprint
            }
        } catch [IO.IOException] {
            # The document and its checkpoint are replaced separately.
        }
        Start-Sleep -Milliseconds 120
    }
    throw "Could not verify $Label"
}

$fixture = New-RunepadFixture $Exe
$file = $fixture.File
$copy = Join-Path $fixture.Root '副本.txt'
Write-Host "只操作本轮合成文件 $file"
try {
    Set-FixtureReadOnly $fixture $true
    $app = Start-RunepadFixture $fixture -OpenFile
    $baseline = Wait-SaveState $fixture $app $file 'fixture' $null '' 'Original loaded'

    Confirm-SaveStep 'Ctrl+Home 输入半角 1，按 Ctrl+S。确认提示只读或权限不足，选择「继续编辑」，仍有未保存标记。'
    $null = Wait-SaveState $fixture $app $file 'fixture' '1fixture' $baseline 'Keep Editing preserves the draft'
    Confirm-SaveStep 'Ctrl+Home 输入半角 2，按 Ctrl+S。选「重试」，仍无法保存时选「另存为」，取消文件选择。确认正文为 21fixture，仍未保存。'
    $null = Wait-SaveState $fixture $app $file 'fixture' '21fixture' $baseline 'Failed retry and cancelled Save As keep later edits'
    $closed = Close-RunepadFixture $fixture $app
    Assert-DesktopCase $fixture (Test-SaveState $closed $file ([IO.File]::ReadAllBytes($file)) 'fixture' '21fixture' $baseline) 'Draft survives exit'
    $app = Start-RunepadFixture $fixture
    $null = Wait-SaveState $fixture $app $file 'fixture' '21fixture' $baseline 'Restart restores the dirty tab'

    Confirm-SaveStep '确认重启后正文为 21fixture。按 Ctrl+S，保留权限提示框，先不要点按钮。'
    Set-FixtureReadOnly $fixture $false
    Confirm-SaveStep '已取消合成文件的只读属性。现在选择「重试」，确认保存成功，未保存标记消失。'
    $updated = Wait-SaveState $fixture $app $file '21fixture' $null '' 'Retry saves the recovered draft'
    Assert-DesktopCase $fixture ($updated -cne $baseline) 'Retry updates the fingerprint'

    Set-FixtureReadOnly $fixture $true
    Confirm-SaveStep "Ctrl+Home 输入半角 3，按 Ctrl+S，选择「另存为」。只保存到以下新路径并确认标签已切换到副本。`n$copy"
    $copied = Wait-SaveState $fixture $app $copy '321fixture' $null '' 'Save As switches to a clean copy'
    Assert-DesktopCase $fixture ($copied -cne $updated) 'Save As updates the fingerprint'
    $closed = Close-RunepadFixture $fixture $app
    Assert-DesktopCase $fixture (Test-SaveState $closed $copy ([IO.File]::ReadAllBytes($copy)) '321fixture' $null $copied) 'Copy survives exit'
    Assert-DesktopCase $fixture ([Convert]::ToHexString([IO.File]::ReadAllBytes($file)) -ceq
        [Convert]::ToHexString([Text.Encoding]::UTF8.GetBytes('21fixture'))) 'Save As leaves the original unchanged'
} finally {
    try { Stop-RunepadFixture $fixture } finally { Set-FixtureReadOnly $fixture $false }
}
Complete-RunepadFixture $fixture
