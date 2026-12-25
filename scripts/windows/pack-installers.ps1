# Builds both v0.6.4 installer formats without installing or signing either one.
param(
    [string]$Exe = 'target/release/runepad.exe',
    [string]$OutputDir = 'dist',
    [string]$WixBin = $(if ($env:WIX) { Join-Path $env:WIX 'bin' }),
    [string]$MakeNsis = 'makensis.exe'
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$windows = Join-Path $root 'packaging/windows'
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$OutputDir = [IO.Path]::GetFullPath($OutputDir, $PWD.Path)
$metadata = cargo metadata --locked --no-deps --format-version 1 --manifest-path "$root/Cargo.toml" | ConvertFrom-Json
if ($LASTEXITCODE) { throw 'Cannot read Cargo metadata.' }
$version = ($metadata.packages | Where-Object name -eq runepad).version
$info = (Get-Item -LiteralPath $Exe).VersionInfo
if ($version -notmatch '^\d+\.\d+\.\d+$' -or $info.ProductVersion -ne $version -or $info.ProductName -cne 'Runepad') {
    throw 'Build the matching Runepad release before packaging.'
}
$reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Exe))
try {
    $reader.BaseStream.Position = 0x3c
    $reader.BaseStream.Position = $reader.ReadUInt32()
    if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) { throw 'Expected an x64 executable.' }
} finally { $reader.Dispose() }

$stage = Join-Path $metadata.target_directory ("installers/" + [guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($stage) | Out-Null
# Both installers must contain the same bytes, even if another build starts.
$hash = (Get-FileHash -LiteralPath $Exe).Hash
Copy-Item -LiteralPath $Exe -Destination "$stage/runepad.exe"
$Exe = Join-Path $stage 'runepad.exe'
if ((Get-FileHash -LiteralPath $Exe).Hash -ne $hash) { throw 'Executable changed during staging.' }
$nsis = Join-Path $windows 'installer.nsi'
$extensions = Get-Content -LiteralPath $nsis | ForEach-Object {
    if ($_ -match '^\s*!insertmacro \$\{action\} ([a-z0-9]+)$') { $Matches[1] }
}
if (($extensions | Sort-Object -Unique).Count -ne 36) { throw 'Review file associations.' }
$license = Get-Content -LiteralPath "$root/LICENSE" -Raw
$license = $license.Replace('\','\\').Replace('{','\{').Replace('}','\}') -replace '\r?\n', '\par '
[IO.File]::WriteAllText("$stage/LICENSE.rtf", "{\rtf1\ansi $license}")
$candle = if ($WixBin) { Join-Path $WixBin 'candle.exe' } else { 'candle.exe' }
$light = if ($WixBin) { Join-Path $WixBin 'light.exe' } else { 'light.exe' }
$msi = "$stage/Runepad-$version-windows-x64.msi"
$setup = "$stage/Runepad-$version-windows-x64-setup.exe"
& $candle -nologo -arch x64 "-dVersion=$version" "-dExe=$Exe" "-dIcon=$root/packaging/icons/icon.ico" `
    "-dLicense=$root/LICENSE" "-dLicenseRtf=$stage/LICENSE.rtf" "-dExtensions=$($extensions -join ';')" `
    -out "$stage/installer.wixobj" "$windows/installer.wxs"
if ($LASTEXITCODE) { throw 'WiX compilation failed.' }
& $light -nologo -ext WixUIExtension -cultures:en-us -out $msi "$stage/installer.wixobj"
if ($LASTEXITCODE) { throw 'WiX linking failed.' }
# Inspect the linked MSI in read-only mode. Do not run the installer.
$db = (New-Object -ComObject WindowsInstaller.Installer).OpenDatabase($msi, 0)
function Read-RunepadMsiField([string]$Query) {
    $view = $db.OpenView($Query)
    try {
        [void]$view.Execute()
        $row = $view.Fetch()
        if (!$row) { throw "Missing MSI field for $Query" }
        $row.StringData(1)
    } finally { [void]$view.Close() }
}
$upgradeCode = Read-RunepadMsiField "SELECT UpgradeCode FROM Upgrade WHERE ActionProperty='WIX_UPGRADE_DETECTED'"
$maxVersion = Read-RunepadMsiField "SELECT VersionMax FROM Upgrade WHERE ActionProperty='WIX_UPGRADE_DETECTED'"
$appSize = Read-RunepadMsiField 'SELECT FileSize FROM File WHERE File=''RunepadExe'''
if ($upgradeCode -ne '{27C94636-C55D-52CA-AE3C-5DAA45D60DA1}' -or $maxVersion -ne $version -or
    [long]$appSize -ne (Get-Item -LiteralPath $Exe).Length) {
    throw 'Unexpected MSI upgrade identity, version or executable.'
}
if ((Get-Content -LiteralPath $nsis) -notcontains "!define MSI_UPGRADE_CODE `"$upgradeCode`"") {
    throw 'NSIS must detect the same UpgradeCode as the linked MSI.'
}
& $MakeNsis /WX "/DRUNEPAD_EXE=$Exe" "/DRUNEPAD_OUT=$setup" $nsis
if ($LASTEXITCODE) { throw 'NSIS compilation failed.' }
if ((Get-Item -LiteralPath $setup).VersionInfo.ProductVersion -ne $version) { throw 'Unexpected NSIS version.' }
[IO.Directory]::CreateDirectory($OutputDir) | Out-Null
Copy-Item -LiteralPath $msi,$setup -Destination $OutputDir
[pscustomobject]@{ ExeSHA256=$hash; MSI=(Split-Path -Leaf $msi); NSIS=(Split-Path -Leaf $setup) }
