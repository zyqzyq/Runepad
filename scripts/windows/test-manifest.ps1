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
    if ($app.EntryPoint -cne 'Windows.FullTrustApplication' -or $capabilities.Count -ne 1 -or
        $capabilities[0].NamespaceURI -cne 'http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities' -or
        $capabilities[0].LocalName -cne 'Capability' -or $capabilities[0].GetAttribute('Name') -cne 'runFullTrust') {
        throw 'The desktop app must request only runFullTrust.'
    }
    $association = $app.SelectSingleNode(".//*[@Category='windows.fileTypeAssociation']/*[local-name()='FileTypeAssociation']")
    if (!$association -or $association.Parameters -cne '"%1"' -or
        $association.SelectNodes(".//*[local-name()='FileType']").Count -ne 34 -or
        $association.SelectSingleNode(".//*[local-name()='Verb' and @Id='OpenWithRunepad']").Parameters -cne '--open-with-runepad "%1"') {
        throw 'Unexpected Runepad file associations or open arguments.'
    }
}

function Assert-UpgradeRejected([string]$Reason) {
    try {
        & $scriptPath -Destination $new -Publisher $publisher -Store -PreviousManifest $old
    } catch {
        if ($_.Exception.Message -notlike "*$Reason*") { throw }
        return
    }
    throw "Accepted an invalid upgrade: $Reason."
}

Assert-DesktopManifest $baseline
$baseline.Save($old)
Assert-UpgradeRejected 'higher package version'
$baseline.Package.Identity.Version = '65535.0.0.0'
$baseline.Save($old)
Assert-UpgradeRejected 'higher package version'
$baseline.Package.Identity.Version = '0.0.1.0'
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
$baseline.Package.Applications.Application.Id = 'different'
$baseline.Save($old)
Assert-UpgradeRejected 'application ID'
Write-Output 'MSIX capability, file association and upgrade checks passed.'
