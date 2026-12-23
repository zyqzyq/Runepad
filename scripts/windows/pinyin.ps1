#requires -Version 7.2
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Exe, [switch]$RequireCandidateWindow)
. (Join-Path $PSScriptRoot 'desktop-fixture.ps1')
if (!('RunepadPinyin' -as [type])) {
    Add-Type -Path (Join-Path $PSScriptRoot 'pinyin-input.cs')
}

function Read-TestDraft {
    $state = [IO.File]::ReadAllText($test.Session) | ConvertFrom-Json -AsHashtable
    if ($state.tabs.Count -ne 1 -or !$state.tabs[0].doc.path.EndsWith($test.File)) {
        throw 'Unexpected test document.'
    }
    return $state.tabs[0].draft
}

$context = [RunepadDesktop]::SetThreadDpiAwarenessContext([IntPtr](-4))
if (!$context) { throw 'Per-monitor DPI awareness unavailable.' }
$test = New-RunepadFixture $Exe
try {
    $screens = [RunepadDesktop]::Screens()
    $primary = $screens | Where-Object Primary | Select-Object -First 1
    $second = $screens | Where-Object { $_.Dpi -ne $primary.Dpi } | Select-Object -First 1
    $app = Start-RunepadFixture $test -OpenFile
    $h = [RunepadDesktop]::Window($app)
    Write-Host 'Activate the isolated Runepad test window within 45 seconds. Do not type or switch apps during the test.'
    [RunepadPinyin]::Focus($app,$h)
    Write-Verbose "Conversion mode: $([RunepadPinyin]::Mode($h))"
    $expected = $null
    foreach ($screen in @($primary,$second)) {
        if (!$screen) { continue }
        [RunepadDesktop]::Move($app, $screen, 940, 620)
        Start-Sleep -Milliseconds 480
        Assert-DesktopCase $test ([RunepadDesktop]::On($app,$screen)) 'Window has correct effective DPI'
        $prior = [RunepadPinyin]::Candidate($app,$h)
        [RunepadPinyin]::Type($app,$h,'NIHAO')
        Start-Sleep -Milliseconds 1300
        $candidate = [RunepadPinyin]::Candidate($app,$h)
        Assert-DesktopCase $test ((Read-TestDraft) -ceq $expected) 'No uncommitted spelling in checkpoint'
        $selection = if ($screen.Primary) { ' ' } else { '1' }
        [RunepadPinyin]::Type($app,$h,$selection)
        Start-Sleep -Milliseconds 1450
        $expected = if ($expected) { '你好你好fixture' } else { '你好fixture' }
        Assert-DesktopCase $test ((Read-TestDraft) -ceq $expected) 'Pinyin selection commits exactly once'
        if ($prior -ne 'unknown' -or [RunepadPinyin]::Candidate($app,$h) -ne 'unknown' -or
            $candidate -in 'unknown','ambiguous') {
            if ($RequireCandidateWindow) { throw 'Could not identify a distinct candidate window.' }
            Write-Warning 'Candidate position not verified. Check it visually on this display.'
        } else {
            Assert-DesktopCase $test ($candidate -eq 'inside window') 'Candidate popup starts on the target window'
        }
        [RunepadPinyin]::Type($app,$h,'ZHONG')
        Start-Sleep -Milliseconds 420
        [RunepadPinyin]::Type($app,$h,[string][char]27)
        Start-Sleep -Milliseconds 1250
        Assert-DesktopCase $test ((Read-TestDraft) -ceq $expected) 'Escape discards only the new composition'
    }
    # Move into Ctrl+P before the new editor change reaches its debounce
    # deadline. The filter's marked text must not block that checkpoint.
    [RunepadPinyin]::Type($app,$h,'NIHAO ')
    [RunepadPinyin]::OpenSwitcher($app,$h)
    [RunepadPinyin]::Type($app,$h,'ZHONG')
    Start-Sleep -Milliseconds 1300
    $expected = '你好' + $expected
    Assert-DesktopCase $test ((Read-TestDraft) -ceq $expected) 'Checkpoint includes the committed edit during switcher preedit'
    [RunepadPinyin]::Type($app,$h,' ')
    Start-Sleep -Milliseconds 300
    [RunepadPinyin]::Type($app,$h,[string][char]27)
    Start-Sleep -Milliseconds 850
    Assert-DesktopCase $test ((Read-TestDraft) -ceq $expected) 'Committing the filter did not edit the document'
    $state = Close-RunepadFixture $test $app
    Assert-DesktopCase $test ($state.tabs[0].draft -ceq $expected -and
        [IO.File]::ReadAllText($test.File) -ceq 'fixture') 'Final checkpoint contains only committed text and disk is unchanged'
    Complete-RunepadFixture $test
} finally {
    Stop-RunepadFixture $test
    [void][RunepadDesktop]::SetThreadDpiAwarenessContext($context)
}
