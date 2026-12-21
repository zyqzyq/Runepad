# Process tree and GPU counters for isolated desktop runs.
function Get-BenchTree([Diagnostics.Process]$Root) {
    $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, CreationDate, Name
    $own = $all | Where-Object ProcessId -eq $Root.Id
    if (!$own -or $Root.HasExited) { throw 'Benchmark process exited during sampling.' }
    $family = @{ $Root.Id = $own }
    do {
        $count = $family.Count
        foreach ($item in $all) {
            $parent = $family[[int]$item.ParentProcessId]
            if ($parent -and !$family.ContainsKey([int]$item.ProcessId) -and
                $item.CreationDate -ge $parent.CreationDate) {
                $family[[int]$item.ProcessId] = $item
            }
        }
    } while ($count -ne $family.Count)

    $processes = @{}
    foreach ($id in $family.Keys) {
        $entry = $family[$id]
        $p = [Diagnostics.Process]::GetProcessById($id)
        try {
            # WMI truncates creation time to microseconds. Do not count recycled IDs.
            if ([Math]::Abs(($p.StartTime - $entry.CreationDate).Ticks) -gt 10) {
                throw "PID changed between snapshots: $id"
            }
            $processes["$id"] = @{
                name = $entry.Name
                parent = $entry.ParentProcessId
                created = $p.StartTime.ToUniversalTime().Ticks
                cpuTicks = $p.TotalProcessorTime.Ticks
                workingSet = $p.WorkingSet64
                privateBytes = $p.PrivateMemorySize64
            }
        } finally { $p.Dispose() }
    }
    return $processes
}

function Get-BenchSample([Diagnostics.Process]$Root) {
    $tree = Get-BenchTree $Root
    $time = [Diagnostics.Stopwatch]::GetTimestamp()
    $gpu = @{ engines = @{}; memory = @{} }
    try {
        $engines = Get-CimInstance Win32_PerfRawData_GPUPerformanceCounters_GPUEngine -Property Name, RunningTime, Timestamp_Sys100NS
        foreach ($e in $engines) {
            if ($e.Name -match '^pid_(\d+)_.*_engtype_3D$' -and $tree.ContainsKey($Matches[1])) {
                $gpu.engines[$e.Name] = @{ busy = $e.RunningTime; time = $e.Timestamp_Sys100NS }
            }
        }
        $mem = Get-CimInstance Win32_PerfRawData_GPUPerformanceCounters_GPUProcessMemory -Property Name, DedicatedUsage, SharedUsage
        foreach ($m in $mem) {
            if ($m.Name -match '^pid_(\d+)_' -and $tree.ContainsKey($Matches[1])) {
                $gpu.memory[$m.Name] = @{ dedicated = $m.DedicatedUsage; shared = $m.SharedUsage }
            }
        }
    } catch { $gpu.error = $_.Exception.Message }
    return @{ ticks = $time; tree = $tree; gpu = $gpu }
}

function Get-IdleMetrics($Before, $After) {
    $elapsed = ($After.ticks - $Before.ticks) / [Diagnostics.Stopwatch]::Frequency
    $stable = $Before.tree.Count -eq $After.tree.Count
    $cpuTicks = $ws = $privateBytes = 0L
    $webview = 0
    foreach ($id in $After.tree.Keys) {
        $a = $Before.tree[$id]
        $b = $After.tree[$id]
        if (!$a -or $a.created -ne $b.created) { $stable = $false }
        $cpuTicks += $b.cpuTicks - $a.cpuTicks
        $ws += $b.workingSet
        $privateBytes += $b.privateBytes
        if ($b.name -eq 'msedgewebview2.exe') { $webview++ }
    }
    # Sum the matched 3D engines. This is not Task Manager's busiest-engine metric.
    # Missing GPU counters and unstable PID sets stay null, never a synthetic zero.
    $a3d = $Before.gpu.engines
    $b3d = $After.gpu.engines
    $busy = $null
    if ($stable -and $a3d.Count -and $a3d.Count -eq $b3d.Count) {
        $busy = 0.0
        foreach ($key in $a3d.Keys) {
            $first = $a3d[$key]
            $last = $b3d[$key]
            if (!$last -or $last.time -le $first.time -or $last.busy -lt $first.busy) {
                $busy = $null
                break
            }
            $busy += 100 * ($last.busy - $first.busy) / ($last.time - $first.time)
        }
    }
    $memory = $After.gpu.memory
    return [ordered]@{
        idleSeconds = [Math]::Round($elapsed, 4)
        stablePids = $stable
        processes = $After.tree.Count
        webviewProcesses = $webview
        cpuMs = if ($stable) { $cpuTicks / 1e4 }
        cpuPctOneCore = if ($stable) { [Math]::Round($cpuTicks / 1e5 / $elapsed, 5) }
        workingSetMiB = [Math]::Round($ws / 1MB, 3)
        privateMiB = [Math]::Round($privateBytes / 1MB, 3)
        gpu3dSumPct = if ($null -ne $busy) { [Math]::Round($busy, 6) }
        dedicatedMiB = if ($memory.Count) { ($memory.Values | Measure-Object -Sum dedicated).Sum / 1MB }
        sharedMiB = if ($memory.Count) { ($memory.Values | Measure-Object -Sum shared).Sum / 1MB }
    }
}
