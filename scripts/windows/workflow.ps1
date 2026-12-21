#requires -Version 7.2
# Integration test for the normal Windows binary. No UI automation, clipboard,
# installed profile or interactive document is used. All paths are synthetic.
[CmdletBinding()]
param(
    [string]$Exe = (Join-Path $PSScriptRoot '../../target/release/runepad.exe'),
    [switch]$CrashRecovery
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Windows only.' }
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$image = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($Exe))
if (!$image.Contains('RUNEPAD_HOME') -or !$image.Contains('RUNEPAD_LEGACY_DIR')) {
    throw 'Expected a normal GPUI Release build with profile isolation and legacy import.'
}
$image = $null
$root = Join-Path ([IO.Path]::GetTempPath()) ('runepad-workflow-' + [guid]::NewGuid().ToString('N'))
$legacy = Join-Path $root '旧版'
$profileDir = Join-Path $root '新会话'
$files = Join-Path $root '工作 目录'
foreach ($dir in $legacy,$profileDir,$files) { [void][IO.Directory]::CreateDirectory($dir) }
$session = Join-Path $profileDir 'session.json'
$children = [Collections.Generic.List[Diagnostics.Process]]::new()
$checks = [Collections.Generic.List[string]]::new()
Write-Host "Isolated fixtures and results retained in $root"

function Assert-Workflow([bool]$Passed, [string]$Description) {
    if (!$Passed) { throw "Failed: $Description" }
    $checks.Add($Description)
}

function Start-IsolatedRunepad([string[]]$Paths = @()) {
    $info = [Diagnostics.ProcessStartInfo]::new($Exe)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $files
    foreach ($name in @($info.Environment.Keys)) {
        if ($name -like 'RUNEPAD_*') { [void]$info.Environment.Remove($name) }
    }
    $info.Environment['RUNEPAD_HOME'] = $profileDir
    $info.Environment['RUNEPAD_GPUI_HOME'] = $profileDir
    $info.Environment['RUNEPAD_LEGACY_DIR'] = $legacy
    foreach ($path in $Paths) { $info.ArgumentList.Add($path) }
    $child = [Diagnostics.Process]::Start($info)
    $children.Add($child)
    return $child
}

function Wait-RunepadState([Diagnostics.Process]$Child, [string]$Description, [scriptblock]$Condition) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        $Child.Refresh()
        if ($Child.HasExited) { throw "Exited during $Description with code $($Child.ExitCode)." }
        if ($Child.MainWindowHandle -ne [IntPtr]::Zero -and [IO.File]::Exists($session)) {
            try { $state = [IO.File]::ReadAllText($session) | ConvertFrom-Json }
            catch [IO.IOException] { Start-Sleep -Milliseconds 50; continue }
            if (& $Condition $state $Child.MainWindowTitle) {
                $checks.Add($Description)
                return $state
            }
        }
        Start-Sleep -Milliseconds 60
    } while ($timer.Elapsed.TotalSeconds -lt 25)
    throw "Timeout during $Description. Inspect the isolated session at $session."
}

function Close-IsolatedRunepad([Diagnostics.Process]$Child) {
    $Child.Refresh()
    if ($Child.HasExited -or !$Child.CloseMainWindow() -or !$Child.WaitForExit(15000)) {
        throw 'Could not verify a normal window close.'
    }
    Assert-Workflow ($Child.ExitCode -eq 0) 'Normal window close with exit code zero'
}

function Confirm-Drafts($State) {
    Assert-Workflow ($State.tabs[0].draft -ceq $draft -and $State.tabs[0].doc.encoding -ceq 'UTF-16 BE') 'Untitled Unicode draft and encoding recovered'
    Assert-Workflow ($null -ne $State.tabs[1].draft -and $State.tabs[1].draft -ceq '' -and
        $State.tabs[1].doc.eol -ceq 'CRLF' -and $State.tabs[1].doc.fingerprint -cmatch '^[0-9a-f]{64}$') 'Intentionally empty draft and verified file identity recovered'
    Assert-Workflow ($State.tabs[2].draft -ceq $updated -and $State.tabs[2].doc.encoding -ceq 'UTF-16 LE') 'Deleted file retained as a draft with reloaded content'
    Assert-Workflow ($State.tabs[3].draft -ceq 'v0.6.4 draft' -and $null -eq $State.tabs[3].doc.fingerprint) 'Timestamp-only legacy draft retained without a write permit'
}

$original = Join-Path $files '清空草稿.txt'
$unverified = Join-Path $files '旧版本地稿.txt'
$watched = Join-Path $files '被监听文件.txt'
$first = Join-Path $files '转发 A.txt'
$second = Join-Path $files '转发 B.md'
$last = Join-Path $files '重启后.txt'
$draft = "中文草稿🌲`n第二行"
$updated = "外部修订📝`n最后一行"
foreach ($path in $original,$unverified,$first,$second,$last) { [IO.File]::WriteAllText($path,'original') }
[IO.File]::WriteAllBytes($watched, [byte[]](0x63,0x61,0x66,0xe9))
$originalHash = (Get-FileHash -LiteralPath $original).Hash
$seed = @{
    version = 2
    activeIndex = 3
    windowState = @{ x = 40; y = 40; width = 920; height = 610; maximized = $true }
    theme = 'dark'
    sidebarWidth = 276
    tabs = @(
        @{ isNew = $true; isDirty = $true; content = $draft; encoding = 'UTF-16 BE'; lineEnding = 'LF' }
        @{ filepath = $original; isDirty = $true; content = ''; encoding = 'UTF-8'; lineEnding = 'CRLF'; diskFingerprint = $originalHash.ToLowerInvariant() }
        @{ filepath = $watched; isDirty = $false; encoding = 'Windows-1252'; lineEnding = 'LF' }
        @{ filepath = $unverified; isDirty = $true; content = 'v0.6.4 draft'; encoding = 'UTF-8'; lineEnding = 'LF'
           diskModifiedMs = ([DateTimeOffset][IO.File]::GetLastWriteTimeUtc($unverified)).ToUnixTimeMilliseconds() }
    )
}
$preferences = @{
    'runepad:settings' = @{ editorFontSize = 17; editorFontFamily = 'Consolas'; locale = 'en-US'; editorSyntaxTheme = 'nord' }
    'runepad:recent-files' = @($null, $original, $original, 42)
}
$legacyHashes = @{}
foreach ($entry in @{
    'session.json' = $seed
    'session.preview.json' = @{ version = 2; tabs = @() }
    'local-storage.json' = $preferences
}.GetEnumerator()) {
    $path = Join-Path $legacy $entry.Key
    [IO.File]::WriteAllText($path, ($entry.Value | ConvertTo-Json -Compress -Depth 8))
    $legacyHashes[$entry.Key] = (Get-FileHash -LiteralPath $path).Hash
}

try {
    $leader = Start-IsolatedRunepad
    $initial = Wait-RunepadState $leader 'v2 primary imported with a timestamp-only draft active and no spurious conflict dialog' {
        param($s,$title)
        $title.Contains([IO.Path]::GetFileName($unverified)) -and $s.tabs.Count -eq 4 -and
            $s.layout.active -eq 3 -and $null -ne $s.tabs[2].doc.fingerprint
    }
    Assert-Workflow ($initial.layout.mode -ceq 'Dark' -and $initial.layout.sidebar_width -eq 276 -and
        $initial.layout.locale -ceq 'en-US' -and $initial.layout.font_size -eq 17 -and
        $initial.layout.syntax_theme -ceq 'nord' -and $initial.layout.recent.Count -eq 1 -and
        $initial.layout.recent[0] -ceq $original) 'Legacy settings imported despite malformed recent entries'
    Assert-Workflow ($initial.layout.window.maximized -and !$initial.layout.window.physical) 'Maximized legacy window restored in logical coordinates'
    $sender = Start-IsolatedRunepad -Paths @('--open-with-runepad',$first,$second,$second)
    Assert-Workflow ($sender.WaitForExit(18000) -and $sender.ExitCode -eq 0) 'Forwarding process exited successfully'
    $null = Wait-RunepadState $leader 'Unicode paths with spaces forwarded, deduplicated and activated in original window' {
        param($s,$title)
        $s.tabs.Count -eq 6 -and $s.layout.active -eq 5 -and
            $s.tabs[4].doc.path.EndsWith($first) -and $s.tabs[5].doc.path.EndsWith($second) -and
            $title.Contains([IO.Path]::GetFileName($second))
    }

    # An atomic replacement must update a non-active tab without user input.
    $replacement = Join-Path $files 'replacement.tmp'
    [IO.File]::WriteAllText($replacement,"`e[32m中文日志`e[0m")
    [IO.File]::Move($replacement,$watched,$true)
    $null = Wait-RunepadState $leader 'Windows-1252 to BOM-less UTF-8 ANSI log re-detected on external replace' {
        param($s)
        $s.tabs[2].doc.encoding -ceq 'UTF-8' -and $null -eq $s.tabs[2].draft
    }
    [IO.File]::WriteAllText($replacement,$updated.Replace("`n","`r`n"),[Text.Encoding]::Unicode)
    [IO.File]::Move($replacement,$watched,$true)
    $null = Wait-RunepadState $leader 'External replacement reloaded with new encoding, EOL and fingerprint' {
        param($s)
        $tab = $s.tabs[2]
        $null -eq $tab.draft -and $tab.doc.encoding -ceq 'UTF-16 LE' -and $tab.doc.eol -ceq 'CRLF' -and
            $tab.doc.fingerprint -cne $initial.tabs[2].doc.fingerprint
    }
    [IO.File]::Delete($watched)
    $null = Wait-RunepadState $leader 'External deletion triggered an automatic draft checkpoint' {
        param($s)
        $s.tabs[2].draft -ceq $updated
    }
    if ($CrashRecovery) {
        # This Process object was created here, with a unique profile.
        $leader.Kill()
        Assert-Workflow ($leader.WaitForExit(15000) -and $leader.ExitCode -ne 0) 'Forced exit after a confirmed checkpoint'
    } else {
        Close-IsolatedRunepad $leader
    }
    Confirm-Drafts ([IO.File]::ReadAllText($session) | ConvertFrom-Json)

    $restart = Start-IsolatedRunepad -Paths @($last)
    $null = Wait-RunepadState $restart 'Restart restored the session and opened a seventh document' {
        param($s,$title)
        $title.Contains([IO.Path]::GetFileName($last)) -and $s.tabs.Count -eq 7 -and
            $s.layout.active -eq 6 -and $s.tabs[6].doc.path.EndsWith($last)
    }
    Close-IsolatedRunepad $restart
    $closed = [IO.File]::ReadAllText($session) | ConvertFrom-Json
    Confirm-Drafts $closed

    # Seed a separate restart only after verifying the untouched checkpoint.
    # Both ranges are still in bounds after a same-size external rewrite.
    foreach ($i in 4,5) {
        $closed.tabs[$i].position = @(0,1)
        $closed.layout.views[$i].selections = ConvertFrom-Json -NoEnumerate '[[{"start":1,"end":5},true]]'
    }
    [IO.File]::WriteAllText($session, ($closed | ConvertTo-Json -Compress -Depth 20))
    [IO.File]::WriteAllText($first, 'external')
    $viewCheck = Start-IsolatedRunepad
    $null = Wait-RunepadState $viewCheck 'External rewrite recognized during a separate restart' {
        param($s,$title)
        $title.Contains([IO.Path]::GetFileName($last)) -and
            $s.tabs[4].doc.fingerprint -cne $closed.tabs[4].doc.fingerprint
    }
    Close-IsolatedRunepad $viewCheck
    $restored = [IO.File]::ReadAllText($session) | ConvertFrom-Json
    Confirm-Drafts $restored
    $changed = $restored.layout.views[4].selections[0]
    $unchanged = $restored.layout.views[5].selections[0]
    Assert-Workflow ($changed[0].start -eq 0 -and $changed[0].end -eq 0 -and
        $restored.tabs[4].doc.fingerprint -cne $closed.tabs[4].doc.fingerprint -and
        $restored.tabs[4].position[1] -eq 0) 'Restart discarded stale selection and cursor after same-size external rewrite'
    Assert-Workflow ($unchanged[0].start -eq 1 -and $unchanged[0].end -eq 5 -and $unchanged[1] -and
        $restored.tabs[5].doc.fingerprint -ceq $closed.tabs[5].doc.fingerprint) 'Restart preserved reversed selection for unchanged bytes'
    Assert-Workflow ((Get-FileHash -LiteralPath $original).Hash -eq $originalHash -and
        [IO.File]::ReadAllText($unverified) -ceq 'original' -and ![IO.File]::Exists($watched)) 'No draft was written to its original path'
    $backups = @(Get-ChildItem -LiteralPath (Join-Path $profileDir 'legacy-backups') -Directory)
    Assert-Workflow ($backups.Count -eq 1) 'Legacy data imported exactly once'
    foreach ($name in $legacyHashes.Keys) {
        $liveHash = (Get-FileHash -LiteralPath (Join-Path $legacy $name)).Hash
        $backupHash = (Get-FileHash -LiteralPath (Join-Path $backups[0].FullName $name)).Hash
        Assert-Workflow ($liveHash -eq $legacyHashes[$name] -and $backupHash -eq $liveHash) "$name original and backup byte-identical"
    }
    $result = [ordered]@{
        binarySha256 = (Get-FileHash -LiteralPath $Exe).Hash
        forcedExit = [bool]$CrashRecovery
        passed = $checks.Count
        checks = $checks
    } | ConvertTo-Json -Depth 3
    [IO.File]::WriteAllText((Join-Path $root 'results.json'),$result)
    $result
} finally {
    foreach ($child in $children) {
        if (!$child.HasExited) {
            [void]$child.CloseMainWindow()
            if (!$child.WaitForExit(5000)) { $child.Kill(); [void]$child.WaitForExit(5000) }
        }
        $child.Dispose()
    }
}
