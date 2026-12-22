#requires -Version 7.2
# Exercise only processes and synthetic documents created in this run.
# No injected keystrokes, clipboard access, profile discovery or elevation.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Exe)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Requires an interactive Windows desktop.' }
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase
if (!('RunepadTestAnswer' -as [type])) {
    # Some Windows UIA providers expose MessageBox buttons as panes with
    # no Invoke pattern. Limit the fallback to this child and IDYES/IDNO.
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class RunepadTestAnswer {
    [DllImport("user32.dll")] private static extern IntPtr GetDlgItem(IntPtr parent, int id);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] private static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    public static bool Click(IntPtr parent, int id, uint expectedPid) {
        if (id != 6 && id != 7) return false;
        var button = GetDlgItem(parent, id);
        uint pid;
        return button != IntPtr.Zero && GetWindowThreadProcessId(button, out pid) != 0 &&
            pid == expectedPid && PostMessageW(button, 0x00F5, IntPtr.Zero, IntPtr.Zero);
    }
}
'@
}
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$image = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($Exe))
if (!$image.Contains('RUNEPAD_HOME') -or $image.Contains('RUNEPAD_BENCH_RESULT')) {
    throw 'Use an ordinary Release build with isolated profile support.'
}
$image = $null
$root = Join-Path ([IO.Path]::GetTempPath()) ('runepad-safety-' + [guid]::NewGuid().ToString('N'))
$profileDir = Join-Path $root '隔离会话'
$folder = Join-Path $root (('长路径与空格 0123456789/' * 15).TrimEnd('/'))
$null = [IO.Directory]::CreateDirectory($profileDir)
$null = [IO.Directory]::CreateDirectory($folder)
$document = Join-Path $folder '只读 文档.txt'
$main = Join-Path $profileDir 'session.json'
$previous = Join-Path $profileDir 'session.previous.json'
$body = "保留已加载内容🙂`nlast line"
[IO.File]::WriteAllText($document, $body)
$originalHash = (Get-FileHash -LiteralPath $document).Hash
$children = [Collections.Generic.List[Diagnostics.Process]]::new()
$checks = [Collections.Generic.List[string]]::new()
Write-Host "Isolated test directory: $root"

function Assert-Safety([bool]$OK, [string]$Name) {
    if (!$OK) { throw "Failed: $Name" }
    $checks.Add($Name)
}

function Start-SafetyWindow([switch]$WithFile) {
    $info = [Diagnostics.ProcessStartInfo]::new($Exe)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $root
    foreach ($key in @($info.Environment.Keys)) {
        if ($key -like 'RUNEPAD_*') { $null = $info.Environment.Remove($key) }
    }
    $info.Environment['RUNEPAD_HOME'] = $profileDir
    $info.Environment['RUNEPAD_GPUI_HOME'] = $profileDir
    if ($WithFile) { $info.ArgumentList.Add($document) }
    $child = [Diagnostics.Process]::Start($info)
    $children.Add($child)
    return $child
}

function Wait-SafetyState([Diagnostics.Process]$Child, [string]$Name, [scriptblock]$Matches) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while ($timer.Elapsed.TotalSeconds -lt 25) {
        $Child.Refresh()
        if ($Child.HasExited) { throw "Exited during $Name" }
        if ($Child.MainWindowHandle -ne [IntPtr]::Zero -and $Child.MainWindowTitle.Contains('文档.txt')) {
            try { $state = [IO.File]::ReadAllText($main) | ConvertFrom-Json -AsHashtable }
            catch [IO.IOException] { Start-Sleep -Milliseconds 80; continue }
            if (& $Matches $state) {
                $checks.Add($Name)
                return $state
            }
        }
        Start-Sleep -Milliseconds 80
    }
    throw "Timeout: $Name"
}

function Test-SafetyDrafts($State) {
    if ($State.tabs.Count -ne 101 -or $State.layout.active -ne 100) { return $false }
    foreach ($i in 0..99) {
        if ($null -eq $State.tabs[$i].draft -or $State.tabs[$i].draft -cne $seed.tabs[$i].draft) {
            return $false
        }
    }
    return $true
}

function Select-RecoveryAnswer([Diagnostics.Process]$Child, [ValidateSet('6','7')][string]$ButtonId) {
    # Win32 IDYES/IDNO. Bind to the exact child PID and verify that the
    # displayed question actually identifies our synthetic checkpoint.
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while ($timer.Elapsed.TotalSeconds -lt 15) {
        $Child.Refresh()
        if ($Child.HasExited) { throw 'Recovery process exited before prompting.' }
        if ($Child.MainWindowHandle -ne [IntPtr]::Zero) {
            $window = [System.Windows.Automation.AutomationElement]::FromHandle($Child.MainWindowHandle)
            if ($window.Current.ProcessId -ne $Child.Id -or $window.Current.ClassName -ne '#32770') {
                throw 'Unexpected recovery dialog owner or class.'
            }
            $nodes = $window.FindAll([System.Windows.Automation.TreeScope]::Descendants,
                [System.Windows.Automation.Condition]::TrueCondition)
            $verified = $false
            $button = $null
            foreach ($node in $nodes) {
                if ($node.Current.Name.Contains($previous) -and
                    $node.Current.Name.Contains('previous checkpoint')) { $verified = $true }
                if ($node.Current.ProcessId -eq $Child.Id -and $node.Current.AutomationId -eq $ButtonId) {
                    $button = $node
                }
            }
            if ($verified -and $button) {
                $invoke = $null
                if ($button.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$invoke)) {
                    $invoke.Invoke()
                } elseif (![RunepadTestAnswer]::Click($Child.MainWindowHandle, [int]$ButtonId, $Child.Id)) {
                    throw 'Cannot invoke the requested test dialog button.'
                }
                return
            }
        }
        Start-Sleep -Milliseconds 100
    }
    throw 'Could not identify the isolated recovery prompt and requested button.'
}

$seed = @{
    version = 1
    layout = @{ active = 99; locale = 'en-US' }
    tabs = @(foreach ($i in 0..99) {
        @{
            doc = @{ path = $null; encoding = 'UTF-8'; eol = 'LF'; fingerprint = $null }
            draft = if ($i -eq 17) { '' } else { "稿件 $i 🙂`n第二行" }
            position = @(0,0)
        }
    })
}
[IO.File]::WriteAllText($main, ($seed | ConvertTo-Json -Compress -Depth 10))
$attributes = [IO.File]::GetAttributes($document)
try {
    [IO.File]::SetAttributes($document, $attributes -bor [IO.FileAttributes]::ReadOnly)
    $app = Start-SafetyWindow -WithFile
    $opened = Wait-SafetyState $app '100 drafts and one long path loaded' {
        param($s)
        (Test-SafetyDrafts $s) -and $null -eq $s.tabs[100].draft -and $s.tabs[100].doc.path.EndsWith($document)
    }
    Assert-Safety ($document.Length -gt 260 -and $opened.layout.active -eq 100) 'Long Unicode path active'
    $busy = [IO.File]::Open($document, 'Open', 'Read', 'None')
    try {
        $lock = [IO.File]::Open($main, 'Open', 'Read', 'None')
        try {
            Assert-Safety ($app.CloseMainWindow() -and !$app.WaitForExit(1500)) 'Blocked checkpoint vetoes close'
        } finally { $lock.Dispose() }
        $null = Wait-SafetyState $app 'Retry preserves unreadable file without more typing' {
            param($s)
            (Test-SafetyDrafts $s) -and $s.tabs[100].draft -ceq $body
        }
    } finally { $busy.Dispose() }
    Assert-Safety ($app.CloseMainWindow() -and $app.WaitForExit(15000) -and $app.ExitCode -eq 0) 'Normal close after retry'

    # Damage only this fixture after recording a known good checkpoint.
    [IO.File]::Copy($main, $previous, $true)
    $goodHash = (Get-FileHash -LiteralPath $previous).Hash
    [IO.File]::WriteAllText($main, '{"version":1,"tabs":[')
    $brokenHash = (Get-FileHash -LiteralPath $main).Hash
    $declined = Start-SafetyWindow
    Select-RecoveryAnswer $declined '7'
    Assert-Safety ($declined.WaitForExit(15000) -and $declined.ExitCode -eq 0 -and
        (Get-FileHash -LiteralPath $main).Hash -eq $brokenHash -and
        (Get-FileHash -LiteralPath $previous).Hash -eq $goodHash) 'Declining recovery leaves both generations intact'
    $accepted = Start-SafetyWindow
    Select-RecoveryAnswer $accepted '6'
    $null = Wait-SafetyState $accepted 'Approved recovery restores 101 drafts including the empty one' {
        param($s)
        (Test-SafetyDrafts $s) -and $s.tabs[100].draft -ceq $body
    }
    Assert-Safety ($accepted.CloseMainWindow() -and $accepted.WaitForExit(15000) -and $accepted.ExitCode -eq 0) 'Recovered workspace closes normally'
    $copies = @(Get-ChildItem -LiteralPath (Join-Path $profileDir 'legacy-backups') -Directory -Filter 'recovery-*')
    Assert-Safety ($copies.Count -eq 1 -and
        (Get-FileHash -LiteralPath (Join-Path $copies[0].FullName 'session.json')).Hash -eq $brokenHash -and
        (Get-FileHash -LiteralPath (Join-Path $copies[0].FullName 'session.previous.json')).Hash -eq $goodHash) 'Original and previous checkpoint backed up byte-for-byte'
    Assert-Safety ((Get-FileHash -LiteralPath $document).Hash -eq $originalHash) 'Read-only document unchanged'
    $report = [ordered]@{ binarySha256 = (Get-FileHash -LiteralPath $Exe).Hash; passed = $checks.Count; checks = $checks }
    [IO.File]::WriteAllText((Join-Path $root 'results.json'), ($report | ConvertTo-Json))
    $report | ConvertTo-Json
} finally {
    foreach ($child in $children) {
        if (!$child.HasExited) {
            $null = $child.CloseMainWindow()
            if (!$child.WaitForExit(5000)) { $child.Kill(); $null = $child.WaitForExit(5000) }
        }
        $child.Dispose()
    }
    [IO.File]::SetAttributes($document, $attributes)
}
