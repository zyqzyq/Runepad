param(
    [string]$Exe,
    [ValidateSet("x64","arm64")][string]$Architecture = "x64",
    [string]$Publisher,
    [string]$PreviousManifest,
    [switch]$Store,
    [switch]$SkipSigning,
    [string]$CertificatePath,
    [string]$OutputDir = "target/msix",
    [switch]$LegacyStoreVersion
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$windows = Join-Path $root "packaging/windows"
$sdk = Get-Item "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\MakeAppx.exe" |
    Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
if (!$sdk) { throw "MakeAppx.exe not found in Windows SDK." }

function Assert-RunepadArchitecture([string]$File) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($File))
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        $machine = if ($Architecture -eq "x64") { 0x8664 } else { 0xaa64 }
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $machine) {
            throw "Expected a Windows $Architecture binary at $File."
        }
    } finally { $reader.Dispose() }
}

# Explicit paths are resolved in the caller's directory.
if ($Exe) { $Exe = (Resolve-Path -LiteralPath $Exe).Path }
if ($CertificatePath) {
    if ($Store -or $SkipSigning) { throw "Specify either unsigned or local certificate signing." }
    $CertificatePath = (Resolve-Path -LiteralPath $CertificatePath).Path
}
$OutputDir = [IO.Path]::GetFullPath($OutputDir, $PWD.Path)
$appManifest = Join-Path $root "Cargo.toml"
$target = if ($env:CARGO_TARGET_DIR) { [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR, $PWD.Path) } else { Join-Path $root "target" }
$triple = if ($Architecture -eq "x64") { "x86_64-pc-windows-msvc" } else { "aarch64-pc-windows-msvc" }
if (!$Exe) {
    $hostTriple = (rustc -vV | Select-String '^host: (.+)$').Matches[0].Groups[1].Value
    $argsList = @("build", "--locked", "--release", "--manifest-path", $appManifest, "--target-dir", $target)
    $Exe = Join-Path $target "release/runepad.exe"
    if ($hostTriple -ne $triple) {
        $argsList += "--target", $triple
        $Exe = Join-Path $target "$triple/release/runepad.exe"
    }
    & cargo @argsList
    if ($LASTEXITCODE) { throw "Editor build failed." }
}
Assert-RunepadArchitecture $Exe

$work = Join-Path $target ("msix-stage/" + [guid]::NewGuid().ToString("N"))
$layout = Join-Path $work "layout"
$assets = Join-Path $layout "Assets"
[IO.Directory]::CreateDirectory($assets) | Out-Null
[IO.Directory]::CreateDirectory($OutputDir) | Out-Null
$manifestPath = Join-Path $layout "AppxManifest.xml"
& "$PSScriptRoot/write-manifest.ps1" -Destination $manifestPath -Publisher $Publisher -Store:$Store -Architecture $Architecture -PreviousManifest $PreviousManifest -LegacyStoreVersion:$LegacyStoreVersion
[xml]$manifest = Get-Content -Raw -LiteralPath $manifestPath
$version = $manifest.Package.Identity.Version
$info = (Get-Item -LiteralPath $Exe).VersionInfo
# The template is checked against Cargo by write-manifest. The Store package
# may use the legacy offset, but the executable must always match the product.
[xml]$template = Get-Content -Raw -LiteralPath "$windows/Package.appxmanifest"
if ($info.ProductName -cne "Runepad" -or "$($info.ProductVersion).0" -cne $template.Package.Identity.Version) {
    throw "Build the matching Runepad release before packaging."
}
$app = $manifest.Package.Applications.Application
$class = $app.SelectSingleNode(".//*[local-name()='Class']")
$verb = $app.SelectSingleNode(".//*[local-name()='Verb' and @Clsid]")
$rustId = "0x" + ($class.Id.ToLowerInvariant() -replace "-", "_")
if ($class.Id -ne $verb.Clsid -or !(Get-Content -Raw -LiteralPath "$windows/shell-ext/src/lib.rs").Contains($rustId)) {
    throw "Explorer command CLSID mismatch."
}
if ($app.Executable -cne "Runepad.exe" -or $manifest.Package.Identity.Name -cne "zyqzyq.Runepad" -or $app.Id -cne "Runepad" -or
    $manifest.Package.Properties.PublisherDisplayName -cne "zyqzyq" -or $class.Id -ne "2CFA7747-B52C-4A23-94FB-4D7A847CFB6E" -or
    $class.Path -cne "runepad_context_menu.dll" -or $app.SelectNodes(".//*[local-name()='FileType']").Count -ne 34) {
    throw "Unexpected Runepad identity or executable."
}
$dllTarget = Join-Path $target "shell-ext"
cargo build --locked --release --manifest-path "$windows/shell-ext/Cargo.toml" --target-dir $dllTarget --target $triple
if ($LASTEXITCODE) { throw "Explorer extension build failed." }
$dll = Join-Path $dllTarget "$triple/release/runepad_context_menu.dll"
Assert-RunepadArchitecture $dll
Copy-Item -LiteralPath $Exe -Destination "$layout/Runepad.exe"
Copy-Item -LiteralPath $dll -Destination $layout
foreach ($name in "StoreLogo.png","Square44x44Logo.png","Square150x150Logo.png","icon.ico") {
    Copy-Item -LiteralPath "$root/packaging/icons/$name" -Destination $assets
}
Copy-Item -LiteralPath "$root/LICENSE" -Destination $layout

$kind = if ($Store) { "store" } elseif ($CertificatePath) { "signed" } else { "unsigned" }
$name = "Runepad-$version-$Architecture-$kind.msix"
$package = Join-Path $work $name
& $sdk.FullName pack /no /d $layout /p $package
if ($LASTEXITCODE) { throw "MakeAppx pack failed." }
if ($CertificatePath) {
    $sign = Join-Path $sdk.DirectoryName "signtool.exe"
    & $sign sign /fd SHA256 /f $CertificatePath $package
    if ($LASTEXITCODE) { throw "SignTool failed." }
}
$unpack = Join-Path $work "unpacked"
& $sdk.FullName unpack /no /p $package /d $unpack
if ($LASTEXITCODE) { throw "MakeAppx unpack failed." }
$inputs = Get-ChildItem -LiteralPath $layout -Recurse -File
foreach ($item in $inputs) {
    $restored = Join-Path $unpack $item.FullName.Substring($layout.Length + 1)
    if ((Get-FileHash -LiteralPath $restored).Hash -ne (Get-FileHash -LiteralPath $item.FullName).Hash) {
        throw "Package mismatch for $($item.Name)"
    }
}
Copy-Item -LiteralPath $package -Destination $OutputDir -Force
[pscustomobject]@{
    Package = Join-Path $OutputDir $name
    ExeSHA256 = (Get-FileHash -LiteralPath $Exe).Hash
    PackageSHA256 = (Get-FileHash -LiteralPath $package).Hash
    PackageBytes = (Get-Item -LiteralPath $package).Length
    Associations = $app.SelectNodes(".//*[local-name()='FileType']").Count
    VerifiedFiles = $inputs.Count
}
