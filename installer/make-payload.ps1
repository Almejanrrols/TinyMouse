[CmdletBinding()]
param()

# Genera installer/payload.7z comprimiendo el contenido de installer/payload.
# Esa carpeta es la fuente del paquete: todo lo que contiene se incrusta en
# TinyMouse-Setup.exe y se extrae directamente en install-location (los
# archivos quedan en la raiz del destino, sin la carpeta "payload").

$ErrorActionPreference = 'Stop'
$payloadDir = Join-Path $PSScriptRoot 'payload'
$archive = Join-Path $PSScriptRoot 'payload.7z'

function Find-SevenZip {
    foreach ($name in @('7z', '7za')) {
        $command = Get-Command $name -ErrorAction SilentlyContinue
        if ($command) { return $command.Source }
    }
    $candidates = @()
    if ($env:ProgramFiles) { $candidates += Join-Path $env:ProgramFiles '7-Zip\7z.exe' }
    if (${env:ProgramFiles(x86)}) { $candidates += Join-Path ${env:ProgramFiles(x86)} '7-Zip\7z.exe' }
    if ($env:SystemRoot) { $candidates += Join-Path $env:SystemRoot 'System32\7z.exe' }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    throw 'No se encontro 7z.exe. Instala 7-Zip para generar installer/payload.7z.'
}

if (-not (Test-Path -LiteralPath $payloadDir -PathType Container)) {
    throw "No se encontro la carpeta $payloadDir."
}

$entries = @(Get-ChildItem -LiteralPath $payloadDir -Force | ForEach-Object { $_.Name } | Sort-Object)
if ($entries.Count -eq 0) {
    throw "La carpeta $payloadDir esta vacia."
}

$sevenZip = Find-SevenZip
if (Test-Path -LiteralPath $archive) { Remove-Item -LiteralPath $archive -Force }

Push-Location -LiteralPath $payloadDir
try {
    & $sevenZip a -t7z -m0=lzma2 -mx=9 -bd -bso0 -bsp0 $archive @entries
    if ($LASTEXITCODE -ne 0) { throw "7-Zip termino con codigo $LASTEXITCODE" }
} finally {
    Pop-Location
}

Write-Host "Paquete generado: $archive ($($entries.Count) archivos: $($entries -join ', '))"
