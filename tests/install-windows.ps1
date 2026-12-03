#Requires -Version 5.1
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Archive)

$ErrorActionPreference = 'Stop'
$archivePath = (Resolve-Path -LiteralPath $Archive).Path
$asset = [IO.Path]::GetFileName($archivePath)
if ($asset -cnotmatch '^yoke-cli-(.+)-x86_64-pc-windows-msvc\.zip$') {
    throw 'Supply a Windows x64 CLI release archive.'
}
$version = $Matches[1]
$checksumPath = (Resolve-Path -LiteralPath "$archivePath.sha256").Path
$assetUrl = "https://github.com/Liripo/yoke/releases/download/v$version/$asset"
$installerPath = Join-Path (Split-Path -Parent $PSScriptRoot) 'scripts/install.ps1'
$installer = [scriptblock]::Create([IO.File]::ReadAllText($installerPath))
$badChecksum = $false

function Invoke-RestMethod {
    param([uri]$Uri, [switch]$UseBasicParsing, [int]$TimeoutSec)
    if ($Uri.AbsoluteUri -cne 'https://api.github.com/repos/Liripo/yoke/releases/latest') {
        throw "Unexpected release endpoint $Uri."
    }
    return @{
        tag_name = "v$version"
        assets = @(
            @{ name = $asset; browser_download_url = $assetUrl }
            @{ name = "$asset.sha256"; browser_download_url = "$assetUrl.sha256" }
        )
    }
}

function Invoke-WebRequest {
    param([uri]$Uri, [switch]$UseBasicParsing, [int]$TimeoutSec, [string]$OutFile)
    if ($Uri.AbsoluteUri -ceq $assetUrl) {
        [IO.File]::Copy($archivePath, $OutFile)
    } elseif ($Uri.AbsoluteUri -ceq "$assetUrl.sha256") {
        if ($badChecksum) {
            [IO.File]::WriteAllText($OutFile, ('0' * 64) + "  $asset`n")
        } else {
            [IO.File]::Copy($checksumPath, $OutFile)
        }
    } else {
        throw "Unexpected download $Uri."
    }
}

$originalLocalAppData = $env:LOCALAPPDATA
$originalProcessPath = $env:Path
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('yoke-install-' + [guid]::NewGuid().ToString('N'))
$environment = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
$originalUserPath = $environment.GetValue('Path', $null, 'DoNotExpandEnvironmentNames')
$originalKind = if ($null -ne $originalUserPath) { $environment.GetValueKind('Path') }
$preservedPath = '%USERPROFILE%\yoke-fixture-tools'
try {
    $environment.SetValue('Path', $preservedPath, 'ExpandString')
    $env:LOCALAPPDATA = $scratch
    $bin = Join-Path $scratch 'Programs\Yoke\bin'
    $binary = Join-Path $bin 'yoke.exe'

    & $installer
    $reportedVersion = & yoke.exe --version
    if ($LASTEXITCODE -ne 0 -or $reportedVersion -cne "yoke $version") {
        throw "Installed command returned unexpected version: $reportedVersion."
    }
    foreach ($notice in @('LICENSE', 'THIRD-PARTY-NOTICES')) {
        if (-not [IO.File]::Exists((Join-Path $bin $notice))) { throw "Missing installed $notice." }
    }
    $firstProcessPath = $env:Path
    if (($firstProcessPath -split ';')[0] -cne $bin) { throw 'Installer did not update this shell PATH.' }
    $installedHash = (Get-FileHash -LiteralPath $binary).Hash

    [IO.File]::WriteAllText($binary, 'Previous installation fixture')
    & $installer
    if ((Get-FileHash -LiteralPath $binary).Hash -cne $installedHash) { throw 'Reinstall did not replace the executable.' }
    if ($env:Path -cne $firstProcessPath -or
        $environment.GetValue('Path', $null, 'DoNotExpandEnvironmentNames') -cne "$bin;$preservedPath" -or
        $environment.GetValueKind('Path') -ne 'ExpandString') {
        throw 'Reinstall duplicated PATH or changed an existing expandable entry.'
    }

    $beforeFailure = (Get-Item -LiteralPath $binary).LastWriteTimeUtc
    $badChecksum = $true
    try {
        & $installer
        throw 'Installer accepted an invalid checksum.'
    } catch {
        if ($_.Exception.Message -notlike 'SHA-256 verification failed*') { throw }
    }
    if ((Get-FileHash -LiteralPath $binary).Hash -cne $installedHash -or
        (Get-Item -LiteralPath $binary).LastWriteTimeUtc -ne $beforeFailure) {
        throw 'A failed checksum modified the existing installation.'
    }
    if (Get-ChildItem -LiteralPath $bin -Force -Filter '.install-*') { throw 'Installer left temporary files.' }
    Write-Host 'Windows CLI installer checks passed.'
} finally {
    $env:LOCALAPPDATA = $originalLocalAppData
    $env:Path = $originalProcessPath
    try {
        if ($null -eq $originalUserPath) {
            $environment.DeleteValue('Path', $false)
        } else {
            $environment.SetValue('Path', $originalUserPath, $originalKind)
        }
    } finally {
        $environment.Dispose()
        if (Test-Path -LiteralPath $scratch) { Remove-Item -LiteralPath $scratch -Recurse -Force }
    }
}
