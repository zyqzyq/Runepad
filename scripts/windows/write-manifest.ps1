param(
    [Parameter(Mandatory)][string]$Destination,
    [string]$Publisher,
    [string]$PreviousManifest,
    [switch]$Store,
    [ValidateSet("x64","arm64")][string]$Architecture = "x64",
    [switch]$LegacyStoreVersion
)
$ErrorActionPreference = "Stop"
if ($LegacyStoreVersion -and (!$Store -or !$PreviousManifest)) {
    throw 'Legacy Store numbering requires -Store and -PreviousManifest.'
}
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$Publisher = ([string]$Publisher).Trim()
if ($Store -and !$Publisher) {
    $Publisher = ([string]$env:RUNEPAD_MSIX_PUBLISHER).Trim()
    if (!$Publisher -and (Test-Path -LiteralPath "$root/.env")) {
        # Older checkouts accepted all three keys in this order. Never
        # expose a private publisher in a development/CI package by default.
        $lines = Get-Content -LiteralPath "$root/.env"
        foreach ($key in 'RUNEPAD_MSIX_PUBLISHER','MSIX_PUBLISHER','PUBLISHER') {
            foreach ($line in $lines) {
                if ($line -match "^\s*(?:export\s+)?$key\s*=\s*(.*)$") {
                    $Publisher = $Matches[1].Trim().Trim('"').Trim("'").Trim()
                    if ($Publisher) { break }
                }
            }
            if ($Publisher) { break }
        }
    }
}
if ($Store -and ($Publisher -notmatch '^CN=\S' -or $Publisher -eq "CN=Runepad Dev")) {
    throw "Specify the Partner Center Publisher with -Publisher or RUNEPAD_MSIX_PUBLISHER."
}
if (!$Publisher) { $Publisher = "CN=Runepad Dev" }
[xml]$manifest = Get-Content -LiteralPath "$root/packaging/windows/Package.appxmanifest" -Raw
$metadata = cargo metadata --locked --no-deps --format-version 1 --manifest-path "$root/Cargo.toml" | ConvertFrom-Json
if ($LASTEXITCODE) { throw "Cannot read package version." }
$version = ($metadata.packages | Where-Object name -eq runepad).version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "A numeric Runepad version is required." }
if ($manifest.Package.Identity.Version -cne "$version.0") {
    throw 'Update the MSIX template to match the Cargo product version.'
}
# Compare product versions before applying any Store numbering offset.
$extension = cargo metadata --locked --no-deps --format-version 1 --manifest-path "$root/packaging/windows/shell-ext/Cargo.toml" | ConvertFrom-Json
if ($LASTEXITCODE) { throw "Cannot read Explorer extension version." }
if (($extension.packages | Where-Object name -eq runepad_context_menu).version -cne $version) {
    throw 'Explorer extension version differs from the Runepad product version.'
}
$product = [version]$version
if ($product.Major -gt 65535 -or $product.Minor -gt 65535 -or $product.Build -gt 65535) {
    throw 'Product version exceeds the MSIX package version range.'
}
$manifest.Package.Identity.Publisher = $Publisher
$manifest.Package.Identity.ProcessorArchitecture = $Architecture
if ($PreviousManifest) {
    # Check the actual installed identity, without storing or logging its CN.
    [xml]$prior = Get-Content -LiteralPath $PreviousManifest -Raw
    $old = $prior.Package.Identity
    $new = $manifest.Package.Identity
    foreach ($field in 'Name','Publisher','ProcessorArchitecture','ResourceId') {
        if ($old.$field -cne $new.$field) { throw "MSIX upgrade mismatch: $field." }
    }
    if ($prior.Package.Properties.PublisherDisplayName -cne $manifest.Package.Properties.PublisherDisplayName) {
        throw 'MSIX upgrade mismatch: PublisherDisplayName.'
    }
    if ($prior.Package.Applications.Application.Id -cne $manifest.Package.Applications.Application.Id) {
        throw 'MSIX upgrade mismatch: application ID.'
    }
    # v0.7.0 could produce Store 1.7.0.0. Only continue that numbering
    # when explicitly requested for a verified installation on that track.
    if ($LegacyStoreVersion) {
        if ([version]$old.Version -lt [version]'1.7.0.0') {
            throw 'Legacy Store numbering requires a previous package at or above 1.7.0.0.'
        }
        if ($product.Major -ge 65535) { throw 'Legacy Store major version out of range.' }
        $new.Version = "$($product.Major + 1).$($product.Minor).$($product.Build).0"
    }
    if (!$old.Version -or [version]$new.Version -le [version]$old.Version) {
        throw 'MSIX upgrade requires a strictly higher package version.'
    }
} elseif ($Store) {
    Write-Warning 'Upgrade not verified. Pass -PreviousManifest with the installed AppxManifest.xml to check publisher, architecture and version.'
}
$manifest.Save($Destination)
