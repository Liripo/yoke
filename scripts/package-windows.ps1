#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('cli', 'gui')][string]$Variant,
    [Parameter(Mandatory)][string]$Binary,
    [string]$OutputDirectory = 'dist'
)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'Expected a Windows host.' }

$binaryPath = (Resolve-Path -LiteralPath $Binary).Path
$program = if ($Variant -eq 'cli') { 'yoke' } else { 'yoke-desktop' }
$versionOutput = & $binaryPath --version
if ($LASTEXITCODE -ne 0 -or $versionOutput -notmatch "^$program ([0-9][0-9A-Za-z.+-]*)$") {
    throw "Expected $program <version> from $Binary --version."
}
$version = $Matches[1]

# Read the PE machine type rather than labelling another architecture as x64.
$reader = [IO.BinaryReader]::new([IO.File]::OpenRead($binaryPath))
try {
    $reader.BaseStream.Position = 0x3c
    $reader.BaseStream.Position = $reader.ReadInt32()
    if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
        throw 'Expected an x86_64 Windows PE executable.'
    }
} finally {
    $reader.Dispose()
}

$asset = "yoke-$Variant-$version-x86_64-pc-windows-msvc.zip"
if ($Variant -eq 'gui') { $asset = "yoke-desktop-$version-x86_64-pc-windows-msvc.zip" }
$repo = Split-Path -Parent $PSScriptRoot
$notices = @{
    LICENSE = (Join-Path $repo 'LICENSE')
    'THIRD-PARTY-NOTICES' = (Join-Path $repo 'THIRD-PARTY-NOTICES')
}
if ($Variant -eq 'gui') {
    foreach ($file in @('LICENSE', 'LICENSE-APACHE', 'NOTICE')) {
        $notices["licenses/shadcn-nsh/$file"] = Join-Path $repo "ui/desktop/shadcn/$file"
    }
}
$stage = Join-Path ([IO.Path]::GetTempPath()) ("yoke-package-$([guid]::NewGuid()).zip")
try {
    $archive = [IO.Compression.ZipFile]::Open($stage, [IO.Compression.ZipArchiveMode]::Create)
    try {
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
            $archive, $binaryPath, "$program.exe", [IO.Compression.CompressionLevel]::Optimal
        ) | Out-Null
        foreach ($notice in $notices.GetEnumerator()) {
            [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive, $notice.Value, $notice.Key, [IO.Compression.CompressionLevel]::Optimal
            ) | Out-Null
        }
    } finally {
        $archive.Dispose()
    }
    New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
    $destination = Join-Path (Resolve-Path -LiteralPath $OutputDirectory).Path $asset
    Move-Item -LiteralPath $stage -Destination $destination -Force
    $hash = (Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$destination.sha256", "$hash  $asset`n", [Text.UTF8Encoding]::new($false))
    $destination
    "$destination.sha256"
} finally {
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage }
}
