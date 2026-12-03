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

$asset = if ($Variant -eq 'cli') { "yoke-cli-$version-x86_64-pc-windows-msvc.zip" } else { "Yoke_${version}_x64-setup.exe" }
$repo = Split-Path -Parent $PSScriptRoot
$stage = Join-Path ([IO.Path]::GetTempPath()) "yoke-package-$([guid]::NewGuid())"
New-Item -ItemType Directory -Path $stage | Out-Null
$stagedAsset = Join-Path $stage $asset
try {
    if ($Variant -eq 'cli') {
        $archive = [IO.Compression.ZipFile]::Open($stagedAsset, [IO.Compression.ZipArchiveMode]::Create)
        try {
            [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive, $binaryPath, 'yoke.exe', [IO.Compression.CompressionLevel]::Optimal
            ) | Out-Null
            foreach ($notice in @('LICENSE', 'THIRD-PARTY-NOTICES')) {
                [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                    $archive, (Join-Path $repo $notice), $notice, [IO.Compression.CompressionLevel]::Optimal
                ) | Out-Null
            }
        } finally {
            $archive.Dispose()
        }
    } else {
        $compiler = Get-Command ISCC.exe -CommandType Application -ErrorAction SilentlyContinue
        $compilerPath = if ($compiler) { $compiler.Source } else { Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe' }
        if (-not (Test-Path -LiteralPath $compilerPath -PathType Leaf)) {
            throw 'Install Inno Setup 6.3 or later to package the Windows desktop app.'
        }
        $setup = Join-Path $PSScriptRoot 'windows/yoke.iss'
        $outputName = [IO.Path]::GetFileNameWithoutExtension($asset)
        & $compilerPath /Qp "/DYokeVersion=$version" "/DYokeBinary=$binaryPath" "/O$stage" "/F$outputName" $setup
        if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed with exit code $LASTEXITCODE." }
    }
    New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
    $destination = Join-Path (Resolve-Path -LiteralPath $OutputDirectory).Path $asset
    Move-Item -LiteralPath $stagedAsset -Destination $destination -Force
    $hash = (Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$destination.sha256", "$hash  $asset`n", [Text.UTF8Encoding]::new($false))
    $destination
    "$destination.sha256"
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
