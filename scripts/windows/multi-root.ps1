#requires -Version 7.2
# Ordinary Release, generated documents only. Capture only our child HWND.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Exe, [switch]$Menus)
. (Join-Path $PSScriptRoot 'desktop-fixture.ps1')
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class RunepadTreeWindow {
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, int keys, int xy);
}
'@

# Send to the verified fixture HWND only. Never move the desktop cursor.
function Show-TreeMenu($Child, [switch]$Picker) {
    $window = [RunepadDesktop]::Window($Child)
    $scale = [RunepadTreeWindow]::GetDpiForWindow($window) / 96.0
    $width = [RunepadDesktop]::Client($Child).Width / $scale
    if ($width -lt 1040) { throw 'Menu capture requires a wide test window.' }
    if ($Picker) {
        $x = $width / 2; $y = 20; $down = 0x201; $key = 1
    } else {
        $x = 100; $y = 100; $down = 0x204; $key = 2
    }
    $xy = ([int]($y * $scale) -shl 16) -bor [int]($x * $scale)
    foreach ($message in 0x200,$down,($down+1)) {
        $buttons = if ($message -eq $down) { $key } else { 0 }
        if (![RunepadTreeWindow]::PostMessageW($window, $message, $buttons, $xy)) { throw 'Fixture input failed.' }
        Start-Sleep -Milliseconds 80
    }
}

function Save-TreeWindow($Fixture, $Child, [string]$Name) {
    Start-Sleep -Milliseconds 650
    $window = [RunepadDesktop]::Window($Child)
    $area = [RunepadDesktop]::Client($Child)
    $bitmap = [Drawing.Bitmap]::new($area.Width, $area.Height)
    try {
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        $dc = $graphics.GetHdc()
        try {
            if (![RunepadTreeWindow]::PrintWindow($window, $dc, 3)) { throw 'Window capture failed.' }
        } finally {
            $graphics.ReleaseHdc($dc)
            $graphics.Dispose()
        }
        $bitmap.Save((Join-Path $Fixture.Root "$Name.png"), [Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $bitmap.Dispose()
    }
}

$context = [RunepadDesktop]::SetThreadDpiAwarenessContext([IntPtr](-4))
if (!$context) { throw 'Per-monitor DPI awareness unavailable.' }
$test = New-RunepadFixture $Exe
try {
    $paths = foreach ($name in 'Atlas', 'Beacon', '参考资料') {
        $dir = Join-Path $test.Root $name
        $null = [IO.Directory]::CreateDirectory($dir)
        $dir
    }
    $tabs = foreach ($dir in $paths[0..1]) {
        $src = Join-Path $dir 'src'
        $null = [IO.Directory]::CreateDirectory($src)
        $null = [IO.Directory]::CreateDirectory((Join-Path $dir 'docs'))
        $file = Join-Path $src 'index.ts'
        $title = [IO.Path]::GetFileName($dir)
        [IO.File]::WriteAllText((Join-Path $dir 'README.md'), "# $title")
        [IO.File]::WriteAllText((Join-Path $dir 'package.json'), '{}')
        [IO.File]::WriteAllText((Join-Path $src 'types.ts'), 'export type Station = { name: string }')
        [IO.File]::WriteAllText($file, @'
import type { Station } from './types'

export const route = 'PROJECT'

const stations: Station[] = [
    { name: '松林' },
    { name: '观景台' },
    { name: '月亮湾' },
]

// 沿步道依次展示停靠点，起点从 1 开始编号。
export function itinerary(stops = stations): string[] {
    return stops.map((station, index) => {
        const order = String(index + 1).padStart(2, '0')
        return `${order}  ${station.name}`
    })
}

export const preview = itinerary().join('  →  ')
'@.Replace('PROJECT', $title))
        @{ doc = @{path = $file; encoding = 'UTF-8'; eol = 'LF'; fingerprint = $null}
           draft = $null; position = @(0,0) }
    }
    $test.File = $tabs[0].doc.path
    $roots = foreach ($dir in $paths) {
        $closed = $dir -eq $paths[2]
        $expanded = @()
        if (!$closed) { $expanded = @(Join-Path $dir 'src') }
        @{ path = $dir; expanded = $expanded; collapsed = $closed }
    }
    $layout = @{locale = 'zh-CN'; mode = 'Light'; roots = $roots; collapsed = $false
        sidebar_width = 250; active = 0; font_size = 15; line_numbers = $true}
    $initial = @{version = 1; layout = $layout; tabs = $tabs}
    [IO.File]::WriteAllText($test.Session, ($initial | ConvertTo-Json -Depth 10))
    Write-Host "Isolated window captures and results in $($test.Root)"
    $app = Start-RunepadFixture $test
    Save-TreeWindow $test $app 'multi'
    if ($Menus) {
        Show-TreeMenu $app
        Save-TreeWindow $test $app 'menu'
    }
    $saved = Close-RunepadFixture $test $app
    Assert-DesktopCase $test ($saved.layout.roots.Count -eq 3 -and $saved.tabs.Count -eq 2) 'Three folders and both tabs retained'
    Assert-DesktopCase $test ($saved.layout.roots[2].collapsed -and $saved.layout.roots[1].expanded.Count -eq 1) 'Independent root and child expansion'
    Assert-DesktopCase $test ($saved.layout.root -eq $saved.layout.roots[0].path) 'First folder mirrored for old readers'
    $app = Start-RunepadFixture $test
    if ($Menus) {
        Show-TreeMenu $app -Picker
        Save-TreeWindow $test $app 'switcher'
    }
    $again = Close-RunepadFixture $test $app
    Assert-DesktopCase $test (($again.layout.roots | ConvertTo-Json -Depth 6) -eq ($saved.layout.roots | ConvertTo-Json -Depth 6)) 'Round-trip order and expansion'
    $initial.layout.Remove('roots')
    $initial.layout.root = $paths[0]
    $initial.layout.expanded = @(Join-Path $paths[0] 'src')
    $initial.layout.mode = 'Dark'
    [IO.File]::WriteAllText($test.Session, ($initial | ConvertTo-Json -Depth 10))
    $app = Start-RunepadFixture $test
    Save-TreeWindow $test $app 'single'
    $single = Close-RunepadFixture $test $app
    Assert-DesktopCase $test ($single.layout.expanded.Count -eq 1 -and $single.tabs.Count -eq 2) 'Single-root v1 recovery'
    Complete-RunepadFixture $test
} finally {
    Stop-RunepadFixture $test
    $null = [RunepadDesktop]::SetThreadDpiAwarenessContext($context)
}
