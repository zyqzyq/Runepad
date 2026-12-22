#requires -Version 7.2
# The default mode never starts a process or changes permissions.
[CmdletBinding(DefaultParameterSetName = 'Check')]
param(
    [string]$Exe = (Join-Path $PSScriptRoot '../../target/release/runepad.exe'),
    [Parameter(ParameterSetName = 'Check')][switch]$CheckOnly,
    [Parameter(ParameterSetName = 'Run')][switch]$Interactive
)
. (Join-Path $PSScriptRoot 'desktop-fixture.ps1')

function Test-UacState($State, [string]$File, [byte[]]$Bytes, [string]$Disk, $Draft, [string]$Fingerprint) {
    if ($State.version -ne 1 -or $State.tabs.Count -ne 1 -or $State.layout.active -ne 0) { return $false }
    $tab = $State.tabs[0]
    $path = [string]$tab.doc.path
    if ($path.StartsWith('\\?\')) { $path = $path.Substring(4) }
    if ($path -ne $File -or $tab.doc.fingerprint -cnotmatch '^[0-9a-f]{64}$' -or
        ($Fingerprint -and $tab.doc.fingerprint -cne $Fingerprint)) { return $false }
    if (!$tab.Contains('draft') -or $tab.draft -cne $Draft) { return $false }
    return [Convert]::ToHexString($Bytes) -ceq [Convert]::ToHexString([Text.Encoding]::UTF8.GetBytes($Disk))
}

function Test-UacCleanup([datetime]$Before, [datetime]$After, [int]$Remaining) {
    # Requiring fresh directory activity rules out a skipped handoff.
    return $After -gt $Before -and $Remaining -eq 0
}

function Get-UacDraftTitles([string]$File) {
    # Match the dirty restricted window for this fixture only. The same
    # directory cleanup occurs after rejection, so it cannot prove receipt.
    $prefix = '• 管理员窗口 · Administrator — '
    return @(($prefix + $File), ($prefix + '\\?\' + $File))
}

function Test-UacReceiptWindow([string]$File) {
    foreach ($title in (Get-UacDraftTitles $File)) {
        if ([RunepadReceiptWindow]::IsVisible($title)) { return $true }
    }
    return $false
}

function Get-UacReceiptStatus($State, [string]$File, [byte[]]$Bytes, [string]$Fingerprint,
                              [bool]$Clean, [bool]$DraftVisible) {
    # Saving clears the dirty title and the operator may have closed the
    # restricted window already. Exact bytes prove only the write itself.
    if (!$Clean) { return 'Pending' }
    if (Test-UacState $State $File $Bytes '1fixture' '1fixture' $Fingerprint) {
        return 'SavedBeforeCheck'
    }
    if ($DraftVisible -and (Test-UacState $State $File $Bytes 'fixture' '1fixture' $Fingerprint)) {
        return 'Received'
    }
    return 'Pending'
}

function Wait-UacState($Fixture, $Child, [string]$Disk, $Draft, [string]$Fingerprint, [string]$Label,
                       [datetime]$Attempt = [datetime]::MinValue, [switch]$Receipt) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $handoff = Join-Path $Fixture.Profile 'handoff'
    while ($timer.Elapsed.TotalSeconds -lt 12) {
        if ($Child.HasExited) { throw 'The isolated ordinary window closed unexpectedly.' }
        try {
            $state = [IO.File]::ReadAllText($Fixture.Session) | ConvertFrom-Json -AsHashtable
            $bytes = [IO.File]::ReadAllBytes($Fixture.File)
            $clean = $Attempt -eq [datetime]::MinValue -or (
                [IO.Directory]::Exists($handoff) -and
                (Test-UacCleanup $Attempt ([IO.Directory]::GetLastWriteTimeUtc($handoff)) (
                    [IO.Directory]::GetFileSystemEntries($handoff).Length)))
            if ($Receipt) {
                $status = Get-UacReceiptStatus $state $Fixture.File $bytes $Fingerprint $clean (Test-UacReceiptWindow $Fixture.File)
                if ($status -eq 'SavedBeforeCheck') { return $status }
                if ($status -eq 'Received') {
                    Assert-DesktopCase $Fixture $true $Label
                    return $status
                }
            } elseif ($clean -and (Test-UacState $state $Fixture.File $bytes $Disk $Draft $Fingerprint)) {
                Assert-DesktopCase $Fixture $true $Label
                return $state.tabs[0].doc.fingerprint
            }
        } catch [IO.IOException] {
            # The atomic session or document replacement may still be completing.
        }
        Start-Sleep -Milliseconds 120
    }
    if ($Receipt) {
        throw '未能同时核实本次管理员草稿窗口、磁盘内容、普通草稿和移交清理状态。无法确认接收结果，已停止本轮。'
    }
    throw "Could not verify $Label"
}

function Confirm-UacStep([string]$Instruction) {
    Write-Host $Instruction
    Write-Host '完成且观察结果一致，回终端按 Enter。未完成或结果不同请按 Esc 停止。不要在此输入凭据。'
    while ($true) {
        switch ([Console]::ReadKey($true).Key) {
            'Enter' { return }
            'Escape' { throw 'Manual verification stopped.' }
        }
    }
}

function Assert-UacScope($Fixture, [IO.DirectoryInfo]$Target) {
    $temp = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath([IO.Path]::GetTempPath()))
    $root = [IO.DirectoryInfo]::new($Fixture.Root)
    $Target.Refresh()
    if ($root.Parent.FullName -ne $temp -or $root.Name -cnotmatch '^runepad-desktop-[0-9a-f]{32}$' -or
        $Target.FullName -ne (Join-Path $root.FullName 'protected') -or !$Target.Exists -or
        ($root.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        ($Target.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Refusing to change permissions outside the new fixture directory.'
    }
    foreach ($item in $Target.GetFileSystemInfos()) {
        if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item -is [IO.DirectoryInfo]) {
            throw 'Unexpected link or subdirectory in the synthetic destination.'
        }
    }
}

function Set-UacTestAccess($Fixture, [IO.DirectoryInfo]$Target, [Security.Principal.SecurityIdentifier]$User) {
    Assert-UacScope $Fixture $Target
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetAccessRuleProtection($true, $false)
    # No deny ACE. The elevated token must be able to use the Administrators grant.
    foreach ($sid in $User, [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544'),
        [Security.Principal.SecurityIdentifier]::new('S-1-5-18')) {
        $access = if ($sid -eq $User) { 'ReadAndExecute' } else { 'FullControl' }
        $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
            $sid, $access, 'ContainerInherit, ObjectInherit', 'None', 'Allow'))
    }
    [IO.FileSystemAclExtensions]::SetAccessControl($Target, $acl)
}

function Test-UacWriteDenied([string]$Path, [IO.FileMode]$Mode) {
    try {
        $probe = [IO.File]::Open($Path, $Mode, [IO.FileAccess]::Write)
        $probe.Dispose()
        return $false
    } catch [UnauthorizedAccessException] {
        return $true
    }
}

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
if ($identity.IsSystem -or [Security.Principal.WindowsPrincipal]::new($identity).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Use a non-elevated terminal in an ordinary Windows user session.'
}
$volume = [IO.DriveInfo]::new([IO.Path]::GetPathRoot([IO.Path]::GetTempPath()))
if ($volume.DriveType -ne 'Fixed' -or $volume.DriveFormat -ne 'NTFS') {
    throw 'This fixture needs a local NTFS temporary directory.'
}
$binary = (Resolve-Path -LiteralPath $Exe).Path
$image = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($binary))
if (!$image.Contains('RUNEPAD_HOME') -or !$image.Contains('--runepad-elevated-edit') -or
    $image.Contains('RUNEPAD_BENCH_RESULT')) { throw 'Use the ordinary Windows Release executable.' }
$image = $null

if (!$Interactive) {
    $check = [pscustomobject]@{ Checks = [Collections.Generic.List[string]]::new() }
    $file = 'C:\synthetic\窗口验收.txt'
    $fingerprint = 'b' * 64
    $tab = @{ doc = @{ path = '\\?\' + $file; fingerprint = $fingerprint }; draft = $null }
    $state = @{ version = 1; layout = @{ active = 0 }; tabs = @($tab) }
    $clean = $state | ConvertTo-Json -Depth 6 | ConvertFrom-Json -AsHashtable
    $originalBytes = [Text.Encoding]::UTF8.GetBytes('fixture')
    Assert-DesktopCase $check (Test-UacState $clean $file $originalBytes 'fixture' $null '') 'Clean original'
    $tab.draft = '1fixture'
    Assert-DesktopCase $check (Test-UacState $state $file $originalBytes 'fixture' '1fixture' $fingerprint) 'Pending save'
    $bytes = [Text.Encoding]::UTF8.GetBytes('1fixture')
    Assert-DesktopCase $check ((Get-UacReceiptStatus $state $file $bytes $fingerprint $true $false) -eq 'SavedBeforeCheck') 'Saved and window closed'
    Assert-DesktopCase $check ((Get-UacReceiptStatus $state $file $bytes $fingerprint $true $true) -eq 'SavedBeforeCheck') 'Disk wins over stale dirty title'
    Assert-DesktopCase $check ((Get-UacReceiptStatus $state $file $originalBytes $fingerprint $true $true) -eq 'Received') 'Awaiting the administrator save'
    Assert-DesktopCase $check ((Get-UacReceiptStatus $state $file $originalBytes $fingerprint $true $false) -eq 'Pending') 'Cleanup alone cannot prove receipt'
    Assert-DesktopCase $check ((Get-UacReceiptStatus $state $file $bytes $fingerprint $false $false) -eq 'Pending') 'Cleanup still outstanding'
    Assert-DesktopCase $check ((Get-UacReceiptStatus $state $file $bytes ('a' * 64) $true $false) -eq 'Pending') 'Saved bytes alone cannot prove the original baseline'
    $tab.draft = '21fixture'
    Assert-DesktopCase $check (Test-UacState $state $file $bytes '1fixture' '21fixture' $fingerprint) 'Distinct copies'
    Assert-DesktopCase $check (!(Test-UacState $state $file $bytes 'fixture' '21fixture' $fingerprint)) 'Unexpected write'
    Assert-DesktopCase $check (!(Test-UacState $state $file $bytes '1fixture' '1fixture' $fingerprint)) 'Wrong draft'
    Assert-DesktopCase $check (!(Test-UacState $state $file $bytes '1fixture' '21fixture' ('a' * 64))) 'Changed baseline'
    Assert-DesktopCase $check (!(Test-UacState $state 'other.txt' $bytes '1fixture' '21fixture' $fingerprint)) 'Wrong file'
    $time = [datetime]::UtcNow
    Assert-DesktopCase $check ((Test-UacCleanup $time $time.AddSeconds(1) 0) -and
        !(Test-UacCleanup $time $time 0) -and !(Test-UacCleanup $time $time.AddSeconds(1) 1)) 'Handoff evidence'
    $titles = Get-UacDraftTitles $file
    Assert-DesktopCase $check ($titles.Count -eq 2 -and
        $titles -ccontains ('• 管理员窗口 · Administrator — ' + $file) -and
        $titles -ccontains ('• 管理员窗口 · Administrator — \\?\' + $file) -and
        $titles -cnotcontains '• 窗口验收.txt — Runepad') 'Only the exact administrator draft titles match'
    [ordered]@{ mode = 'CheckOnly'; syntheticChecks = $check.Checks.Count; interactiveRun = $false } | ConvertTo-Json
    return
}

if ([Console]::IsInputRedirected) { throw 'Interactive verification requires an attached console.' }
if (!('RunepadReceiptWindow' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class RunepadReceiptWindow {
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr FindWindowW(string className, string title);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    public static bool IsVisible(string title) {
        var h = FindWindowW(null, title);
        return h != IntPtr.Zero && IsWindowVisible(h);
    }
}
'@
}
$fixture = New-RunepadFixture $binary
$dir = [IO.DirectoryInfo]::new((Join-Path $fixture.Root 'protected'))
Write-Host "本轮隔离目录 $($fixture.Root)"
if ($dir.Exists) { throw 'Expected a fresh destination directory.' }
$null = New-Item -ItemType Directory -Path $dir.FullName
Assert-UacScope $fixture $dir
$destination = Join-Path $dir.FullName ([IO.Path]::GetFileName($fixture.File))
[IO.File]::Copy($fixture.File, $destination, $false)
$fixture.File = $destination
$section = [Security.AccessControl.AccessControlSections]::Access
$original = [IO.FileSystemAclExtensions]::GetAccessControl($dir, $section).GetSecurityDescriptorBinaryForm()
$handoff = Join-Path $fixture.Profile 'handoff'
try {
    Set-UacTestAccess $fixture $dir $identity.User
    Assert-DesktopCase $fixture (Test-UacWriteDenied $fixture.File Open) 'Ordinary file write denied'
    Assert-DesktopCase $fixture (Test-UacWriteDenied (Join-Path $dir.FullName 'probe.tmp') CreateNew) 'Ordinary staging denied'
    $app = Start-RunepadFixture $fixture -OpenFile
    $baseline = Wait-UacState $fixture $app 'fixture' $null '' 'Original on disk and clean tab'
    Write-Host "只操作此文件 $destination"
    Confirm-UacStep '在新打开的普通 Runepad 窗口，把光标移到 fixture 的 f 前面（可按 Ctrl+Home），输入半角 1。确认正文是 1fixture，先不要保存。'
    $null = Wait-UacState $fixture $app 'fixture' '1fixture' $baseline 'Ordinary draft checkpointed'

    $before = [IO.Directory]::GetLastWriteTimeUtc($handoff)
    Confirm-UacStep '普通窗口按 Ctrl+S，同意移交。在 Windows UAC 中选择“否”。确认原稿保留，未打开管理员窗口。'
    $null = Wait-UacState $fixture $app 'fixture' '1fixture' $baseline 'After manual UAC cancellation, unchanged original and handoff cleaned' $before
    $before = [IO.Directory]::GetLastWriteTimeUtc($handoff)
    Confirm-UacStep '再次 Ctrl+S 并同意移交。核对程序和当前账户后手动同意 UAC。新管理员窗口出现后，先不要保存或关窗。确认它显示同一目标和 1fixture，普通窗口显示已接收，立即回终端按 Enter。若提示“管理员移交未确认”，关闭错误提示后回终端按 Esc。'
    $receipt = Wait-UacState $fixture $app 'fixture' '1fixture' $baseline 'Administrator draft visible, original unchanged and handoff cleaned' $before -Receipt
    if ($receipt -eq 'SavedBeforeCheck') {
        Write-Warning '已确认目标文件写入 1fixture，普通草稿保留。写入发生在接收检查前，未验证授权后等待保存、取消写入和两窗口后续编辑。请关闭本次已保存的管理员窗口。'
        [ordered]@{ status = $receipt; writeVerified = $true; fullAcceptance = $false } | ConvertTo-Json
        return
    }
    Confirm-UacStep '管理员窗口按 Ctrl+S。在应用内的写入确认框选择“否”，保留两个窗口。'
    $null = Wait-UacState $fixture $app 'fixture' '1fixture' $baseline 'Declined administrator save leaves disk unchanged'
    Confirm-UacStep '回到普通窗口，按 Ctrl+Home，输入半角 2。确认正文是 21fixture。不要保存。'
    $null = Wait-UacState $fixture $app 'fixture' '21fixture' $baseline 'Later edits retained only in the ordinary window'
    Confirm-UacStep '管理员窗口再次按 Ctrl+S，确认目标后选择“是”。在普通窗口的磁盘变更提示中选“是”保留当前内容。关闭已保存的管理员窗口，普通窗口保持打开。'
    $null = Wait-UacState $fixture $app '1fixture' '21fixture' $baseline 'Saved copy and newer draft stay separate'
    $saved = Close-RunepadFixture $fixture $app
    Assert-DesktopCase $fixture (Test-UacState $saved $fixture.File ([IO.File]::ReadAllBytes($fixture.File)) '1fixture' '21fixture' $baseline) 'Draft survives ordinary window exit'
    Assert-DesktopCase $fixture ([IO.Directory]::GetFileSystemEntries($handoff).Length -eq 0) 'No handoff files after exit'
} finally {
    try {
        Stop-RunepadFixture $fixture
    } finally {
        Assert-UacScope $fixture $dir
        $restore = [Security.AccessControl.DirectorySecurity]::new()
        $restore.SetSecurityDescriptorBinaryForm($original, $section)
        [IO.FileSystemAclExtensions]::SetAccessControl($dir, $restore)
        $actual = [IO.FileSystemAclExtensions]::GetAccessControl($dir, $section)
        Assert-DesktopCase $fixture ($actual.GetSecurityDescriptorSddlForm($section) -ceq
            $restore.GetSecurityDescriptorSddlForm($section)) 'Original directory permissions restored'
    }
}
Complete-RunepadFixture $fixture
