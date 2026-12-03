& {
    $ErrorActionPreference = 'Stop'
    $architecture = if ($env:PROCESSOR_ARCHITEW6432) {
        $env:PROCESSOR_ARCHITEW6432
    } else {
        $env:PROCESSOR_ARCHITECTURE
    }
    if ($env:OS -ne 'Windows_NT' -or $architecture -ne 'AMD64') {
        throw 'This installer requires Windows x64.'
    }
    if ($PSVersionTable.PSVersion -lt [version]'5.1' -or -not $env:LOCALAPPDATA) {
        throw 'This installer requires PowerShell 5.1 or newer and a user profile.'
    }

    function Get-ReleaseAsset([string]$Name) {
        $results = @($release.assets | Where-Object { $_.name -ceq $Name })
        if ($results.Count -ne 1) {
            throw "Expected one release asset named $Name. See $releasePage."
        }
        $url = [uri]$results[0].browser_download_url
        if (-not $url -or -not $url.IsAbsoluteUri -or $url.Scheme -ne 'https' -or
            $url.Host -ne 'github.com' -or -not $url.IsDefaultPort -or
            $url.UserInfo -or $url.Query -or $url.Fragment -or
            [uri]::UnescapeDataString($url.AbsolutePath) -cne "/Liripo/yoke/releases/download/$tag/$Name") {
            throw "Invalid download URL for $Name."
        }
        return $url
    }

    function Update-YokePath([string]$Value, [string]$Directory) {
        $directories = @()
        if ($Value) {
            $directories = @($Value -split ';' | Where-Object {
                [Environment]::ExpandEnvironmentVariables($_.Trim('"')).TrimEnd('\', '/') -ine $Directory
            })
        }
        return (@($Directory) + $directories) -join ';'
    }

    function Update-UserPath([string]$Directory) {
        $environment = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
        try {
            $current = $environment.GetValue('Path', $null, 'DoNotExpandEnvironmentNames')
            $updated = Update-YokePath $current $Directory
            if ($updated -ceq $current) { return }
            $kind = if ($null -eq $current) { 'ExpandString' } else { $environment.GetValueKind('Path') }
            # Preserve references such as %USERPROFILE% and notify running shells of the change.
            if (-not ('Yoke.EnvironmentChange' -as [type])) {
                Add-Type -Namespace Yoke -Name EnvironmentChange -MemberDefinition @'
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern IntPtr SendMessageTimeout(
        IntPtr window, uint message, UIntPtr parameter, string name,
        uint flags, uint milliseconds, out UIntPtr result);
'@
            }
            $environment.SetValue('Path', $updated, $kind)
            $result = [UIntPtr]::Zero
            [Yoke.EnvironmentChange]::SendMessageTimeout(
                [IntPtr]0xffff, 0x001a, [UIntPtr]::Zero, 'Environment', 2, 1000, [ref]$result
            ) | Out-Null
        } finally {
            $environment.Dispose()
        }
    }

    function Install-YokeFile([string]$Source, [string]$Destination) {
        if ([IO.File]::Exists($Destination)) {
            [IO.File]::Replace($Source, $Destination, [NullString]::Value)
        } else {
            [IO.File]::Move($Source, $Destination)
        }
    }

    $releasePage = 'https://github.com/Liripo/yoke/releases'
    $releaseApi = 'https://api.github.com/repos/Liripo/yoke/releases/latest'
    $bin = Join-Path $env:LOCALAPPDATA 'Programs\Yoke\bin'
    $scratch = Join-Path $bin ('.install-' + [guid]::NewGuid().ToString('N'))
    $originalProtocol = [Net.ServicePointManager]::SecurityProtocol
    $isWindowsPowerShell = $PSVersionTable.PSEdition -eq 'Desktop'
    try {
        if ($isWindowsPowerShell) {
            [Net.ServicePointManager]::SecurityProtocol = $originalProtocol -bor [Net.SecurityProtocolType]::Tls12
        }

        $release = Invoke-RestMethod -UseBasicParsing -Uri $releaseApi -TimeoutSec 30
        $tag = [string]$release.tag_name
        if ($tag -cnotmatch '^v([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?)$') {
            throw "Invalid release version. See $releasePage."
        }
        $name = "yoke-cli-$($Matches[1])-x86_64-pc-windows-msvc.zip"
        $zipUrl = Get-ReleaseAsset $name
        $checksumUrl = Get-ReleaseAsset "$name.sha256"

        [IO.Directory]::CreateDirectory($scratch) | Out-Null
        $archive = Join-Path $scratch $name
        $checksum = "$archive.sha256"
        Write-Host "Downloading $name"
        Invoke-WebRequest -UseBasicParsing -Uri $zipUrl -TimeoutSec 600 -OutFile $archive
        Invoke-WebRequest -UseBasicParsing -Uri $checksumUrl -TimeoutSec 30 -OutFile $checksum
        $line = [IO.File]::ReadAllText($checksum).TrimEnd("`r", "`n")
        $expected = [regex]::Match($line, '^([0-9a-fA-F]{64})  ' + [regex]::Escape($name) + '\z')
        if (-not $expected.Success -or $expected.Groups[1].Value -ine (Get-FileHash -LiteralPath $archive).Hash) {
            throw "SHA-256 verification failed for $name."
        }

        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $files = @('LICENSE', 'THIRD-PARTY-NOTICES', 'yoke.exe')
        $zip = [IO.Compression.ZipFile]::OpenRead($archive)
        try {
            foreach ($file in $files) {
                $entries = @($zip.Entries | Where-Object { $_.FullName -ceq $file })
                if ($entries.Count -ne 1) {
                    throw "Expected one $file in $name."
                }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entries[0], (Join-Path $scratch $file))
            }
        } finally {
            $zip.Dispose()
        }

        $reader = [IO.BinaryReader]::new([IO.File]::OpenRead((Join-Path $scratch 'yoke.exe')))
        try {
            if ($reader.BaseStream.Length -lt 64 -or $reader.ReadUInt16() -ne 0x5a4d) {
                throw 'Expected an x86_64 Windows PE executable.'
            }
            $reader.BaseStream.Position = 0x3c
            $offset = $reader.ReadInt32()
            if ($offset -lt 64 -or $offset -gt ($reader.BaseStream.Length - 6)) {
                throw 'Expected an x86_64 Windows PE executable.'
            }
            $reader.BaseStream.Position = $offset
            if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
                throw 'Expected an x86_64 Windows PE executable.'
            }
        } finally {
            $reader.Dispose()
        }

        foreach ($file in $files) {
            Install-YokeFile (Join-Path $scratch $file) (Join-Path $bin $file)
        }
        Update-UserPath $bin
        $env:Path = Update-YokePath $env:Path $bin
        Write-Host "Installed $(Join-Path $bin 'yoke.exe')."
    } finally {
        if ($isWindowsPowerShell) {
            [Net.ServicePointManager]::SecurityProtocol = $originalProtocol
        }
        if (Test-Path -LiteralPath $scratch) {
            Remove-Item -LiteralPath $scratch -Recurse -Force
        }
    }
}
