#requires -Version 7.2
# Stress only the target process. Never attach to an existing Runepad window.
param(
    [Parameter(Mandatory)][string]$Exe,
    [ValidateRange(1,500)][int]$Rounds = 20,
    [ValidateRange(0,10)][int]$MiB = 5,
    [ValidateRange(20,2000)][int]$ProbeMs = 180
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase
$Exe = (Resolve-Path -LiteralPath $Exe).Path
if (![Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($Exe)).Contains("RUNEPAD_GPUI_HOME")) {
    throw "Refusing a binary without isolated GPUI profile support."
}

$root = Join-Path ([IO.Path]::GetTempPath()) ("runepad-uia-" + [guid]::NewGuid().ToString("N"))
[IO.Directory]::CreateDirectory($root) | Out-Null
$sample = Join-Path $root "中文 UIA.txt"
$line = ("Runepad 0123456789 abcdef ").PadRight(63) + [char]10
[IO.File]::WriteAllText($sample, ($line * ($MiB * 16384)))
Write-Host "Isolated profile and results: $root"

# A separate runspace keeps calling providers while the main thread closes
# the window. ElementNotAvailable is expected when the provider goes away.
$probe = {
    param([IntPtr]$Handle, [int]$Owner, $State)
    $ErrorActionPreference = "Stop"
    try {
        $element = [System.Windows.Automation.AutomationElement]::FromHandle($Handle)
        if ($element.Current.ProcessId -ne $Owner) { throw "Window owner mismatch." }
        $watch = [Diagnostics.Stopwatch]::StartNew()
        while (!$State.Stop -and $watch.Elapsed.TotalSeconds -lt 15) {
            try {
                $null = $element.Current.BoundingRectangle
                $State.RootReads++
                $child = [System.Windows.Automation.TreeWalker]::RawViewWalker.GetFirstChild($element)
                if ($null -ne $child) {
                    $null = $child.Current.BoundingRectangle
                    $State.ChildReads++
                }
                $State.Ready = $true
            } catch {
                if ($State.Closing) { break }
                $State.LastError = $_.Exception.Message
            }
            [Threading.Thread]::Sleep(2)
        }
    } catch { $State.LastError = $_.Exception.Message }
}

$results = @()
for ($i = 1; $i -le $Rounds; $i++) {
    $profile = Join-Path $root "round-$i"
    [IO.Directory]::CreateDirectory($profile) | Out-Null
    $session = Join-Path $profile "session.json"
    $marker = "未保存的草稿 $i 📝"
    $seed = @{
        version = 1
        layout = @{}
        tabs = @(@{
            doc = @{ path = $null; encoding = "UTF-8"; eol = "LF"; fingerprint = $null }
            draft = $marker
            position = @(0,0)
        })
    }
    [IO.File]::WriteAllText($session, ($seed | ConvertTo-Json -Depth 8 -Compress))
    $info = [Diagnostics.ProcessStartInfo]::new($Exe)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $profile
    foreach ($name in @($info.Environment.Keys)) {
        if ($name -like "RUNEPAD_*") { [void]$info.Environment.Remove($name) }
    }
    $info.Environment["RUNEPAD_HOME"] = $profile
    $info.Environment["RUNEPAD_GPUI_HOME"] = $profile
    $info.ArgumentList.Add($sample)
    $process = [Diagnostics.Process]::Start($info)
    $state = [hashtable]::Synchronized(@{ Stop=$false; Ready=$false; Closing=$false; RootReads=0; ChildReads=0 })
    $shell = [PowerShell]::Create()
    $job = $null
    try {
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            $process.Refresh()
            if ($process.HasExited) { break }
            $handle = $process.MainWindowHandle
            if ($handle -ne [IntPtr]::Zero -and $process.MainWindowTitle.Contains("中文 UIA.txt")) { break }
            Start-Sleep -Milliseconds 20
        } while ($timer.Elapsed.TotalSeconds -lt 20)
        if (!$process.HasExited) {
            if ($handle -eq [IntPtr]::Zero) { throw "No main window for isolated process $($process.Id)." }
            $null = $shell.AddScript($probe.ToString()).AddArgument($handle).AddArgument($process.Id).AddArgument($state)
            $job = $shell.BeginInvoke()
            $timer.Restart()
            while (!$state.Ready -and !$job.IsCompleted -and $timer.Elapsed.TotalSeconds -lt 5) {
                Start-Sleep -Milliseconds 10
            }
            Start-Sleep -Milliseconds $ProbeMs
            $state.Closing = $true
            $process.Refresh()
            if (!$process.HasExited -and $process.MainWindowHandle -eq $handle) {
                $null = $process.CloseMainWindow()
            }
            if (!$process.WaitForExit(12000)) {
                throw "Isolated process $($process.Id) did not close. Profile retained at $profile."
            }
        }
        $state.Stop = $true
        if ($job) { $null = $shell.EndInvoke($job) }
        $recovered = $false
        try {
            $saved = Get-Content -Raw -LiteralPath $session | ConvertFrom-Json
            $recovered = ($saved.tabs.Count -eq 2 -and $saved.tabs[0].draft -ceq $marker -and
                          $saved.tabs[1].doc.path.EndsWith("中文 UIA.txt"))
        } catch { $state.LastError = $_.Exception.Message }
        $row = [pscustomobject]@{
            Round = $i
            ExitCode = $process.ExitCode
            RootReads = $state.RootReads
            ChildReads = $state.ChildReads
            SessionOK = $recovered
            LastError = $state.LastError
            Passed = $process.ExitCode -eq 0 -and $state.Ready -and $recovered
        }
        $results += $row
        $results | ConvertTo-Json -AsArray | Set-Content -LiteralPath "$root/results.json"
        $row
    } finally {
        $state.Stop = $true
        $shell.Dispose()
        $process.Dispose()
    }
}
$passed = @($results | Where-Object Passed).Count
Write-Host "$passed/$Rounds passed. UIA checks cover root bounds. Check ChildReads for descendant coverage."
if ($passed -lt $Rounds) { throw "Some UIA close trials failed." }
