param(
    [Parameter(Mandatory)][string]$Destination,
    [string]$Publisher,
    [switch]$Store,
    [ValidateSet("x64","arm64")][string]$Architecture = "x64"
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
if ($Store -and !$Publisher) {
    $Publisher = $env:RUNEPAD_MSIX_PUBLISHER
    if (!$Publisher -and (Test-Path -LiteralPath "$root/.env")) {
        $line = Get-Content -LiteralPath "$root/.env" | Where-Object { $_ -match '^(export )?RUNEPAD_MSIX_PUBLISHER=' } | Select-Object -First 1
        if ($line) { $Publisher = ($line -split '=', 2)[1].Trim().Trim('"').Trim("'") }
    }
}
if ($Store -and (!$Publisher -or $Publisher -eq "CN=Runepad Dev")) {
    throw "Specify the Partner Center Publisher with -Publisher or RUNEPAD_MSIX_PUBLISHER."
}
if (!$Publisher) { $Publisher = "CN=Runepad Dev" }
[xml]$manifest = Get-Content -LiteralPath "$root/packaging/windows/Package.appxmanifest" -Raw
$metadata = cargo metadata --locked --no-deps --format-version 1 --manifest-path "$root/Cargo.toml" | ConvertFrom-Json
if ($LASTEXITCODE) { throw "Cannot read package version." }
$version = ($metadata.packages | Where-Object name -eq runepad).version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "A numeric Runepad version is required." }
$manifest.Package.Identity.Publisher = $Publisher
$manifest.Package.Identity.ProcessorArchitecture = $Architecture
$manifest.Package.Identity.Version = "$version.0"
$manifest.Save($Destination)
