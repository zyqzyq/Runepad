param(
    [string]$Publisher = "CN=Runepad Dev",
    [string]$OutputDir = "target/msix/certs"
)
$ErrorActionPreference = "Stop"
$dir = [IO.Path]::GetFullPath($OutputDir, $PWD.Path)
[IO.Directory]::CreateDirectory($dir) | Out-Null
$manifest = Join-Path $dir "AppxManifest.xml"
$cert = Join-Path $dir "devcert.pfx"
if (Test-Path -LiteralPath $cert) { throw "Existing certificate retained. Choose a new -OutputDir." }
& "$PSScriptRoot/write-manifest.ps1" -Destination $manifest -Publisher $Publisher
winapp cert generate --manifest $manifest --output $cert --if-exists skip
if ($LASTEXITCODE -or !(Test-Path -LiteralPath $cert)) { throw "Cannot generate development certificate." }
Write-Output $cert
