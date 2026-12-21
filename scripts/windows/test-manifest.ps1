# Synthetic upgrade checks. Does not access the Store account, install or sign.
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

function Assert-UpgradeRejected([string]$Reason) {
    try {
        & $scriptPath -Destination $new -Publisher $publisher -Store -PreviousManifest $old
    } catch {
        if ($_.Exception.Message -notlike "*$Reason*") { throw }
        return
    }
    throw "Accepted an invalid upgrade: $Reason."
}

$baseline.Save($old)
Assert-UpgradeRejected 'higher package version'
$baseline.Package.Identity.Version = '65535.0.0.0'
$baseline.Save($old)
Assert-UpgradeRejected 'higher package version'
$baseline.Package.Identity.Version = '0.0.1.0'
$baseline.Save($old)
& $scriptPath -Destination $new -Publisher $publisher -Store -PreviousManifest $old
foreach ($field in 'Name','Publisher','ProcessorArchitecture','ResourceId') {
    $changed = $baseline.Clone()
    $changed.Package.Identity.SetAttribute($field, 'different')
    $changed.Save($old)
    Assert-UpgradeRejected $field
}
$baseline.Package.Applications.Application.Id = 'different'
$baseline.Save($old)
Assert-UpgradeRejected 'application ID'
Write-Output 'MSIX upgrade manifest checks passed.'
