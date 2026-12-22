#requires -Version 7.2
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Exe)
. (Join-Path $PSScriptRoot 'desktop-fixture.ps1')

function Write-TestGeometry($Child) {
    $outer = [RunepadDesktop]::Bounds($Child)
    $inner = [RunepadDesktop]::Client($Child)
    Write-Verbose "Origin $($outer.Left), $($outer.Top), outer $($outer.Width)x$($outer.Height), client $($inner.Width)x$($inner.Height)"
}

$context = [RunepadDesktop]::SetThreadDpiAwarenessContext([IntPtr](-4))
if (!$context) { throw 'Per-monitor DPI awareness unavailable.' }
$test = New-RunepadFixture $Exe
try {
    $screens = [RunepadDesktop]::Screens()
    $primary = $screens | Where-Object Primary | Select-Object -First 1
    $second = $screens | Where-Object { $_.Dpi -ne $primary.Dpi } | Select-Object -First 1
    if (!$second) { throw 'Requires two active monitors with different scaling. No settings changed.' }
    $app = Start-RunepadFixture $test -OpenFile
    $geometryFailures = 0
    foreach ($screen in $primary,$second,$primary) {
        $scale = $screen.Dpi / 96.0
        # A deliberately odd physical size exercises integer conversion.
        $width = [int][Math]::Min($screen.Work.Width - 48, [int](735 * $scale))
        $height = [int][Math]::Min($screen.Work.Height - 48, [int](505 * $scale))
        if ($width -lt 400 * $scale -or $height -lt 300 * $scale) { throw 'Work area too small.' }
        [RunepadDesktop]::Move($app, $screen, $width, $height)
        Start-Sleep -Milliseconds 450
        Assert-DesktopCase $test ([RunepadDesktop]::On($app,$screen)) 'Physical monitor and effective window DPI agree after move'
        # Complete the resize after the WM_DPICHANGED suggested bounds.
        [RunepadDesktop]::Move($app, $screen, $width, $height)
        Start-Sleep -Milliseconds 300
        $before = [RunepadDesktop]::Bounds($app)
        $client = [RunepadDesktop]::Client($app)
        Write-TestGeometry $app
        $state = Close-RunepadFixture $test $app
        $saved = $state.layout.window
        Write-Verbose "Saved logical bounds $($saved.x), $($saved.y), $($saved.width)x$($saved.height)"
        $dw = $saved.width * $scale - $client.Width
        $dh = $saved.height * $scale - $client.Height
        Write-Verbose "Saved client size deviations (px): $dw, $dh"
        if ([Math]::Abs($dw) -gt 2 -or [Math]::Abs($dh) -gt 2) { $geometryFailures++ }
        Assert-DesktopCase $test (!$saved.maximized -and !$saved.physical) 'Normal geometry stored in logical units'
        $app = Start-RunepadFixture $test
        $after = [RunepadDesktop]::Bounds($app)
        Write-TestGeometry $app
        $delta = $before.Delta($after)
        Write-Verbose "Normal restart max deviation: $delta px"
        if ($delta -gt 3) { $geometryFailures++ }
        Assert-DesktopCase $test ([RunepadDesktop]::On($app,$screen)) 'Normal restart returns to the same display'
        [RunepadDesktop]::Maximize($app, $true)
        Start-Sleep -Milliseconds 550
        Assert-DesktopCase $test ([RunepadDesktop]::Maximized($app) -and [RunepadDesktop]::On($app,$screen)) 'Maximized on requested display'
        $state = Close-RunepadFixture $test $app
        $saved = $state.layout.window
        Write-Verbose "Maximized logical bounds $($saved.x), $($saved.y), $($saved.width)x$($saved.height)"
        Assert-DesktopCase $test ($state.layout.window.maximized) 'Maximized state recorded'
        $app = Start-RunepadFixture $test
        Assert-DesktopCase $test ([RunepadDesktop]::Maximized($app) -and [RunepadDesktop]::On($app,$screen)) 'Maximized restart stays on target display'
        [RunepadDesktop]::Maximize($app, $false)
        Start-Sleep -Milliseconds 500
        $restored = [RunepadDesktop]::Bounds($app)
        Write-TestGeometry $app
        $delta = $before.Delta($restored)
        Write-Verbose "Maximize / restart / restore max deviation: $delta px"
        if ($delta -gt 3) { $geometryFailures++ }
        Assert-DesktopCase $test (![RunepadDesktop]::Maximized($app) -and [RunepadDesktop]::On($app,$screen)) 'Restored on requested display'
    }
    $state = Close-RunepadFixture $test $app
    Assert-DesktopCase $test ($state.tabs.Count -eq 1 -and $null -eq $state.tabs[0].draft -and
        [IO.File]::ReadAllText($test.File) -ceq 'fixture') 'Document unchanged after all display transitions'
    Assert-DesktopCase $test ($geometryFailures -eq 0) 'Client size and restored bounds stay within rounding tolerance'
    Complete-RunepadFixture $test
} finally {
    Stop-RunepadFixture $test
    [void][RunepadDesktop]::SetThreadDpiAwarenessContext($context)
}
