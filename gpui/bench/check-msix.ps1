# Offline x64 packaging rehearsal only. Requires Windows SDK MakeAppx + cached
# dependencies from cargo fetch --locked --manifest-path src-tauri/shell-ext/Cargo.toml.
# No production identity, signing, installation, registry writes or uploads.
[CmdletBinding(DefaultParameterSetName = 'Package')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Package')]
    [string]$Exe,
    [Parameter(ParameterSetName = 'Package')]
    [string]$TauriExe,
    [Parameter(Mandatory, ParameterSetName = 'Prepare')]
    [switch]$BuildShellOnly,
    [string]$RepoRoot,
    [string]$BuildRoot = (Join-Path ([IO.Path]::GetTempPath()) 'runepad-gpui-msix')
)
$ErrorActionPreference = 'Stop'
if (!$RepoRoot) {
    $RepoRoot = git -C $PSScriptRoot rev-parse --show-toplevel
    if ($LASTEXITCODE -ne 0) { throw 'Specify -RepoRoot with the Runepad checkout.' }
}
$tauri = Join-Path (Resolve-Path -LiteralPath $RepoRoot).Path 'src-tauri'
$BuildRoot = [IO.Path]::GetFullPath($BuildRoot)
$work = Join-Path $BuildRoot ([guid]::NewGuid().ToString('N'))
$shell = Join-Path $work 'shell-ext'
$target = Join-Path $BuildRoot 'target'
$layout = Join-Path $work 'layout'
$assets = Join-Path $layout 'Assets'
$sdk = Get-Item "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\MakeAppx.exe" |
    Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
if (!$sdk) { throw 'Windows SDK x64 MakeAppx.exe not found.' }
if (!$BuildShellOnly) {
    $inputExe = Get-Item -LiteralPath $Exe
    if ($inputExe.Name -ne 'runepad-gpui.exe') { throw 'Expected runepad-gpui.exe' }
    $reader = [IO.BinaryReader]::new($inputExe.OpenRead())
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'Expected an x64 Windows executable.'
        }
    } finally { $reader.Dispose() }
}

# The factory in the original DLL compares the requested CLSID at runtime.
# Update its private source copy and both declarations together.
[xml]$manifest = [IO.File]::ReadAllText((Join-Path $tauri 'windows/msix/Package.appxmanifest'))
$app = $manifest.Package.Applications.Application
$class = $app.SelectSingleNode(".//*[local-name()='Class']")
$verb = $app.SelectSingleNode(".//*[@Clsid]")
if ($class.Id -ne $verb.Clsid -or $class.Path -ne 'runepad_context_menu.dll' -or $app.Executable -ne 'Runepad.exe') {
    throw 'Review the current shell extension and executable layout.'
}
$testId = '236FCA96-60BE-4EC0-B639-38077F1958D6'
$oldRustId = $class.Id.ToLowerInvariant().Replace('-', '_')
$newRustId = $testId.ToLowerInvariant().Replace('-', '_')
[IO.Directory]::CreateDirectory((Join-Path $shell 'src')) | Out-Null
foreach ($file in 'Cargo.toml','Cargo.lock') {
    Copy-Item -LiteralPath (Join-Path $tauri "shell-ext/$file") -Destination $shell
}
$rust = [IO.File]::ReadAllText((Join-Path $tauri 'shell-ext/src/lib.rs'))
if (!$rust.Contains("0x$oldRustId")) { throw 'Shell extension CLSID mismatch.' }
$rust = $rust.Replace($oldRustId, $newRustId).Replace('Runepad', 'Runepad GPUI Check').Replace('Runepad GPUI Check.exe', 'Runepad.exe')
[IO.File]::WriteAllText((Join-Path $shell 'src/lib.rs'), $rust, [Text.UTF8Encoding]::new($false))
cargo build --locked --offline --release --target x86_64-pc-windows-msvc --target-dir $target --manifest-path (Join-Path $shell 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'Offline Rust shell extension build failed.' }
$dll = Get-Item -LiteralPath (Join-Path $target 'x86_64-pc-windows-msvc/release/runepad_context_menu.dll')
if ($BuildShellOnly) { return $dll.FullName }

$identity = $manifest.Package.Identity
$identity.Name = 'Runepad.GPUI.OfflineCheck'
$identity.Publisher = 'CN=Runepad GPUI Offline Check'
$identity.Version = '0.1.0.0'
$identity.ProcessorArchitecture = 'x64'
$manifest.Package.Properties.DisplayName = 'Runepad GPUI Check'
$manifest.Package.Properties.PublisherDisplayName = 'Offline Check'
$app.Id = 'RunepadGPUI'
$app.VisualElements.DisplayName = 'Runepad GPUI Check'
$assoc = $app.SelectSingleNode(".//*[local-name()='FileTypeAssociation']")
$assoc.Name = 'runepad-gpui-check'
$assoc.DisplayName = 'Runepad GPUI Check Text File'
$assoc.SupportedVerbs.Verb.Id = 'OpenWithRunepadGPUICheck'
$assoc.SupportedVerbs.Verb.InnerText = 'Open with Runepad GPUI Check'
$class.ParentNode.SetAttribute('DisplayName', 'Runepad GPUI Check Context Menu')
$class.Id = $testId
$verb.Clsid = $testId
$verb.Id = 'OpenWithRunepadGPUICheck'
[IO.Directory]::CreateDirectory($assets) | Out-Null
$manifest.Save((Join-Path $layout 'AppxManifest.xml'))
Copy-Item -LiteralPath $inputExe.FullName -Destination (Join-Path $layout 'Runepad.exe')
Copy-Item -LiteralPath $dll.FullName -Destination $layout
foreach ($icon in 'StoreLogo.png','Square44x44Logo.png','Square150x150Logo.png','icon.ico') {
    Copy-Item -LiteralPath (Join-Path $tauri "icons/$icon") -Destination $assets
}

function Test-RunepadPackage([string]$App, [string]$LayoutPath) {
    $package = Join-Path $work "Runepad-$App-unsigned.msix"
    $unpack = Join-Path $work "unpacked-$App"
    & $sdk.FullName pack /no /d $LayoutPath /p $package | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'MakeAppx pack failed.' }
    & $sdk.FullName unpack /no /p $package /d $unpack | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'MakeAppx unpack failed.' }
    $items = Get-ChildItem -LiteralPath $LayoutPath -File -Recurse
    foreach ($item in $items) {
        $restored = Join-Path $unpack $item.FullName.Substring($LayoutPath.Length + 1)
        if ((Get-FileHash -LiteralPath $restored).Hash -ne (Get-FileHash -LiteralPath $item.FullName).Hash) {
            throw "MSIX round-trip mismatch for $($item.Name)"
        }
    }
    $executable = Get-Item -LiteralPath (Join-Path $LayoutPath 'Runepad.exe')
    [pscustomobject]@{
        App = $App
        Package = $package
        Bytes = (Get-Item -LiteralPath $package).Length
        ExeBytes = $executable.Length
        ExeSHA256 = (Get-FileHash -LiteralPath $executable.FullName).Hash
        DllBytes = $dll.Length
        Associations = $assoc.SupportedFileTypes.FileType.Count
        VerifiedFiles = $items.Count
        MakeAppx = $sdk.FullName
        TestClsid = $testId
    }
}

Test-RunepadPackage 'GPUI' $layout
if ($TauriExe) {
    # Identical package inputs apart from the executable. This copy is only
    # for size comparison. WebView2 is a system runtime, not part of the MSIX.
    $other = Get-Item -LiteralPath $TauriExe
    $image = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($other.FullName))
    if (!$image.Contains('com.zyqzyq.runepad.bench') -or $image.Contains('RUNEPAD_BENCH_RESULT')) {
        throw 'Supply the isolated -Variant bench Tauri executable.'
    }
    $otherLayout = Join-Path $work 'layout-Tauri'
    Copy-Item -LiteralPath $layout -Destination $otherLayout -Recurse
    Copy-Item -LiteralPath $other.FullName -Destination (Join-Path $otherLayout 'Runepad.exe') -Force
    Test-RunepadPackage 'Tauri' $otherLayout
}
