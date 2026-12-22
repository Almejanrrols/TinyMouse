[CmdletBinding()]
param(
    [switch]$SkipTinyMouseBuild,
    [switch]$SkipTests
)

# Compila TinyMouse, actualiza TinyMouse.exe en installer/payload, regenera
# installer/payload.7z y compila el instalador.
# El resultado queda en dist/TinyMouse-Setup.exe.

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

function Find-Cargo {
    $command = Get-Command cargo -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    $fallback = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (Test-Path $fallback) { return $fallback }
    throw 'No se encontró cargo. Instala Rust o añade cargo al PATH.'
}

$cargo = Find-Cargo
$installerManifest = Join-Path $PSScriptRoot 'Cargo.toml'

if (-not $SkipTinyMouseBuild) {
    & $cargo build --release --locked --manifest-path (Join-Path $root 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw "cargo build de TinyMouse terminó con código $LASTEXITCODE" }
    Copy-Item -LiteralPath (Join-Path $root 'target\release\TinyMouse.exe') -Destination (Join-Path $PSScriptRoot 'payload\TinyMouse.exe') -Force
}

& (Join-Path $PSScriptRoot 'make-payload.ps1')

if (-not $SkipTests) {
    & $cargo test --locked --manifest-path $installerManifest
    if ($LASTEXITCODE -ne 0) { throw "cargo test del instalador terminó con código $LASTEXITCODE" }
}

& $cargo build --release --locked --manifest-path $installerManifest
if ($LASTEXITCODE -ne 0) { throw "cargo build del instalador terminó con código $LASTEXITCODE" }

$dist = Join-Path $root 'dist'
New-Item -ItemType Directory -Path $dist -Force | Out-Null
$setup = Join-Path $PSScriptRoot 'target\release\TinyMouse-Setup.exe'
Copy-Item -LiteralPath $setup -Destination (Join-Path $dist 'TinyMouse-Setup.exe') -Force

Write-Host "Instalador generado: $(Join-Path $dist 'TinyMouse-Setup.exe')"
