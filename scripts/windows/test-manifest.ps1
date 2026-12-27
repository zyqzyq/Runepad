# Synthetic package checks. Does not access the Store account, install or sign.
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$temp = Join-Path $root ("target/manifest-test/" + [guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($temp) | Out-Null
$new = Join-Path $temp 'new.xml'
$old = Join-Path $temp 'old.xml'
$scriptPath = Join-Path $PSScriptRoot 'write-manifest.ps1'
$publisher = 'CN=Runepad Upgrade Test'
& $scriptPath -Destination $new -Publisher $publisher
[xml]$baseline = Get-Content -LiteralPath $new -Raw

function Assert-DesktopManifest([xml]$Manifest) {
    $app = $Manifest.Package.Applications.Application
    $capabilities = $Manifest.Package.Capabilities.SelectNodes('*')
    $identity = $Manifest.Package.Identity
    $target = $Manifest.Package.Dependencies.TargetDeviceFamily
    $class = $app.SelectSingleNode(".//*[local-name()='Class']")
    $verb = $app.SelectSingleNode(".//*[local-name()='Verb' and @Clsid]")
    if ($identity.Name -cne 'zyqzyq.Runepad' -or $identity.Publisher -cne $publisher -or
        $identity.ProcessorArchitecture -cne 'x64' -or $identity.ResourceId -or
        $Manifest.Package.Properties.PublisherDisplayName -cne 'zyqzyq' -or
        $app.Id -cne 'Runepad' -or $app.Executable -cne 'Runepad.exe' -or
        $target.Name -cne 'Windows.Desktop' -or $target.MinVersion -cne '10.0.22000.0' -or
        $class.Id -cne '2CFA7747-B52C-4A23-94FB-4D7A847CFB6E' -or $class.Path -cne 'runepad_context_menu.dll' -or
        $verb.Clsid -cne $class.Id -or $verb.Id -cne 'OpenWithRunepad') {
        throw 'Unexpected v0.6.4 desktop or Explorer identity.'
    }
    if ($app.EntryPoint -cne 'Windows.FullTrustApplication' -or $capabilities.Count -ne 1 -or
        $capabilities[0].NamespaceURI -cne 'http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities' -or
        $capabilities[0].LocalName -cne 'Capability' -or $capabilities[0].GetAttribute('Name') -cne 'runFullTrust') {
        throw 'The desktop app must request only runFullTrust.'
    }
    $association = $app.SelectSingleNode(".//*[@Category='windows.fileTypeAssociation']/*[local-name()='FileTypeAssociation']")
    $extensions = $association.SelectNodes(".//*[local-name()='FileType']").InnerText | Sort-Object
    $expected = 'txt log md markdown json jsonc js jsx ts tsx css html htm xml yaml yml toml ini cfg conf rs py java c cpp h hpp cs go sh ps1 sql csv tsv'.Split(' ') | Sort-Object
    if ($association.Name -cne 'runepad-text' -or $association.Parameters -cne '"%1"' -or
        ($extensions -join ' ') -cne ('.' + ($expected -join ' .')) -or
        $association.SelectSingleNode(".//*[local-name()='Verb' and @Id='OpenWithRunepad']").Parameters -cne '--open-with-runepad "%1"') {
        throw 'Unexpected Runepad file associations or open arguments.'
    }
}

function Assert-UpgradeRejected([string]$Reason, [switch]$Development, [switch]$Legacy) {
    try {
        & $scriptPath -Destination $new -Publisher $publisher -Store:(!$Development) -PreviousManifest $old -LegacyStoreVersion:$Legacy
    } catch {
        if ($_.Exception.Message -notlike "*$Reason*") { throw }
        return
    }
    throw "Accepted an invalid upgrade: $Reason."
}

Assert-DesktopManifest $baseline
$packageVersion = $baseline.Package.Identity.Version
$baseline.Save($old)
Assert-UpgradeRejected 'higher package version' -Development
$baseline.Package.Identity.Version = '0.6.4.0'
$baseline.Save($old)
Assert-UpgradeRejected 'requires -Store' -Legacy -Development
Assert-UpgradeRejected 'previous package at or above' -Legacy
& $scriptPath -Destination $new -Publisher $publisher -PreviousManifest $old
& $scriptPath -Destination $new -Publisher $publisher -Store -PreviousManifest $old
[xml]$candidate = Get-Content -LiteralPath $new -Raw
Assert-DesktopManifest $candidate
if ($candidate.Package.Identity.Version -cne $packageVersion) {
    throw "Expected Store version $packageVersion, got $($candidate.Package.Identity.Version)."
}
$candidate.Save($old)
Assert-UpgradeRejected 'higher package version'
$baseline.Package.Identity.Version = '65535.0.0.0'
$baseline.Save($old)
Assert-UpgradeRejected 'higher package version'
$baseline.Package.Identity.Version = '0.6.4.0'
# A previous package may have requested an extra capability. Dropping it
# must not change the upgrade identity or carry it into the Store manifest.
$legacy = $baseline.Package.Capabilities.SelectSingleNode('*').Clone()
$legacy.SetAttribute('Name', 'allowElevation')
[void]$baseline.Package.Capabilities.AppendChild($legacy)
$baseline.Save($old)
& $scriptPath -Destination $new -Publisher $publisher -Store -PreviousManifest $old
Assert-DesktopManifest ([xml](Get-Content -LiteralPath $new -Raw))
foreach ($field in 'Name','Publisher','ProcessorArchitecture','ResourceId') {
    $changed = $baseline.Clone()
    $changed.Package.Identity.SetAttribute($field, 'different')
    $changed.Save($old)
    Assert-UpgradeRejected $field
}
$changed = $baseline.Clone()
$changed.Package.Properties.PublisherDisplayName = 'different'
$changed.Save($old)
Assert-UpgradeRejected 'PublisherDisplayName'
$baseline.Package.Applications.Application.Id = 'different'
$baseline.Save($old)
Assert-UpgradeRejected 'application ID'

# Exercise a fixed pair of releases independently of the checkout's version.
# Keep the synthetic Cargo project isolated from the real package and lock.
$fixture = Join-Path $temp 'scripts/windows'
$packaging = Join-Path $temp 'packaging/windows'
[void][IO.Directory]::CreateDirectory($fixture)
[void][IO.Directory]::CreateDirectory($packaging)
Copy-Item -LiteralPath $scriptPath -Destination $fixture
$scriptPath = Join-Path $fixture 'write-manifest.ps1'
[xml]$template = Get-Content -Raw -LiteralPath "$root/packaging/windows/Package.appxmanifest"
$template.Package.Identity.Version = '0.7.1.0'
$template.Save((Join-Path $packaging 'Package.appxmanifest'))
@'
[workspace]
[package]
name = "runepad"
version = "0.7.1"
edition = "2021"
[[bin]]
name = "runepad"
path = "main.rs"
'@ | Set-Content -Encoding ascii -LiteralPath "$temp/Cargo.toml"
$extension = Join-Path $packaging 'shell-ext'
[void][IO.Directory]::CreateDirectory($extension)
$extensionManifest = @'
[workspace]
[package]
name = "runepad_context_menu"
version = "0.7.0"
edition = "2021"
[lib]
path = "lib.rs"
'@
$extensionManifest | Set-Content -Encoding ascii -LiteralPath "$extension/Cargo.toml"
$candidate.Package.Identity.Version = '0.7.0.0'
$candidate.Save($old)
Assert-UpgradeRejected 'Explorer extension version differs' -Development
Assert-UpgradeRejected 'Explorer extension version differs'
$candidate.Package.Identity.Version = '1.7.0.0'
$candidate.Save($old)
Assert-UpgradeRejected 'Explorer extension version differs' -Legacy
$extensionManifest.Replace('0.7.0', '0.7.1') | Set-Content -Encoding ascii -LiteralPath "$extension/Cargo.toml"
Assert-UpgradeRejected 'higher package version'
& $scriptPath -Destination $new -Publisher $publisher -Store -PreviousManifest $old -LegacyStoreVersion
[xml]$next = Get-Content -LiteralPath $new -Raw
Assert-DesktopManifest $next
if ($next.Package.Identity.Version -cne '1.7.1.0') { throw 'Legacy Store upgrade version mismatch.' }
$next.Save($old)
Assert-UpgradeRejected 'higher package version' -Legacy
$next.Package.Identity.Version = '1.8.0.0'
$next.Save($old)
Assert-UpgradeRejected 'higher package version' -Legacy
$candidate.Package.Identity.Name = 'other'
$candidate.Save($old)
Assert-UpgradeRejected 'Name' -Legacy
Write-Output 'MSIX version, capability, file association and upgrade checks passed.'
