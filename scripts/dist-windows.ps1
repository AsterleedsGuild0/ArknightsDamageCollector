#Requires -Version 7.0
[CmdletBinding()]
param(
    [string] $OutputDirectory,
    [string] $OperatorNamesDirectory
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
if (-not $IsWindows -or [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne 'X64') {
    throw 'Build the Windows distribution in x64 PowerShell on Windows.'
}

$root = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$packages = @('arknights-damage-collector', 'arknights-damage-overlay')
$gui = 'arknights-damage-gui'
$out = if ($OutputDirectory) {
    [IO.Path]::GetFullPath($OutputDirectory, $PWD.ProviderPath)
} else {
    Join-Path $root 'dist/windows-x64'
}
if ($OperatorNamesDirectory) {
    $OperatorNamesDirectory = (Resolve-Path -LiteralPath $OperatorNamesDirectory).ProviderPath
}

function Invoke-Checked([string] $Tool, [string[]] $Arguments) {
    & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Tool exited with code $LASTEXITCODE." }
}

function Invoke-Step([string] $Phase, [scriptblock] $Run) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    & $Run
    Write-Host ('{0}: {1:F2} s' -f $Phase, $timer.Elapsed.TotalSeconds)
}

function Assert-WindowsExecutable([string] $Path) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5A4D) { throw "Not a PE executable: $Path" }
        $reader.BaseStream.Position = 0x3C
        $pe = $reader.ReadUInt32()
        $reader.BaseStream.Position = $pe
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw "Not an AMD64 executable: $Path"
        }
        $reader.BaseStream.Position = $pe + 22
        if (-not ($reader.ReadUInt16() -band 2) -or $reader.ReadUInt16() -ne 0x20B) {
            throw "Not a PE32+ executable: $Path"
        }
    } finally {
        $reader.Dispose()
    }
}

Push-Location -LiteralPath $root
try {
    Invoke-Checked bun @('gui/scripts/check-bun.js')
    $commit = Invoke-Checked git @('rev-parse', 'HEAD')
    $dirty = [bool](Invoke-Checked git @('status', '--porcelain'))
    $label = $commit.Substring(0, 12)
    if ($dirty) { $label += '-dirty' }
    $archiveName = "ArknightsDamageCollector-$label-windows-x64"
    $metadata = Invoke-Checked cargo @('metadata', '--format-version', '1', '--no-deps', '--locked') | ConvertFrom-Json
    $release = Join-Path $metadata.target_directory "$target/release"

    # Keep the target directory, Bun's package cache, and gui/node_modules between runs.
    Invoke-Step 'Collector and overlay' {
        Invoke-Checked cargo @('build', '--locked', '--release', '--target', $target,
            '-p', $packages[0], '-p', $packages[1])
    }
    Push-Location -LiteralPath (Join-Path $root 'gui')
    $oldConfig = $env:TAURI_CONFIG
    $oldTarget = $env:CARGO_TARGET_DIR
    try {
        # Tauri runs Cargo from gui/src-tauri. Use the same target as the other executables.
        $env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath($metadata.target_directory)
        # The project checkout and Bun's cache may be on different volumes.
        Invoke-Step 'Bun install' { Invoke-Checked bun @('install', '--frozen-lockfile', '--backend=copyfile') }
        # Preserve the relative frontendDist in the checked-in configuration. In particular,
        # a Windows drive path can be parsed as an external URL instead of an asset folder.
        $env:TAURI_CONFIG = $null
        Invoke-Step 'Tauri release' {
            Invoke-Checked bun @('--bun', 'run', 'tauri', 'build', '--ci', '--no-bundle', '--no-sign',
                '--target', $target, '--', '--locked')
        }
    } finally {
        $env:CARGO_TARGET_DIR = $oldTarget
        $env:TAURI_CONFIG = $oldConfig
        Pop-Location
    }

    # rustc lists both the source frontend and the payloads Tauri includes in the binary.
    $depfile = (Get-Content -LiteralPath (Join-Path $release "$gui.d") -Raw).Replace('\', '/')
    foreach ($extension in @('html', 'js', 'css')) {
        if ($depfile -notmatch "/tauri-codegen-assets/[a-f0-9]+\.$extension\b") {
            throw "Release GUI is missing compiler evidence of embedded $extension assets."
        }
    }
    if (-not $depfile.Contains('/dist/index.html')) { throw 'Release GUI did not include dist/index.html.' }
    if ((Invoke-Checked git @('rev-parse', 'HEAD')) -ne $commit) { throw 'HEAD changed during the build.' }

    $stage = Join-Path $out ('.stage-' + [guid]::NewGuid())
    $payload = Join-Path $stage $archiveName
    [void][IO.Directory]::CreateDirectory($payload)
    try {
        foreach ($exe in $packages + $gui) {
            $file = Join-Path $release "$exe.exe"
            Assert-WindowsExecutable $file
            Copy-Item -LiteralPath $file -Destination $payload
        }
        foreach ($notice in @('LICENSE', 'THIRD-PARTY-NOTICES.txt')) {
            Copy-Item -LiteralPath (Join-Path $root $notice) -Destination $payload
        }
        Invoke-Step 'Dependency licenses' {
            Invoke-Checked bun @('scripts/third-party-licenses.js',
                (Join-Path $payload 'THIRD-PARTY-LICENSES.txt'), "$target=$(($packages + $gui) -join ',')")
        }

        $upstream = 'https://raw.githubusercontent.com/MaaAssistantArknights/MaaResource/main'
        $operatorSource = "$upstream/resource/battle_data.json"
        Invoke-Step 'Operator names' {
            $namesPath = Join-Path $payload 'operators.json'
            $licensePath = Join-Path $payload 'MAA-OPERATORS-LICENSE.txt'
            if ($OperatorNamesDirectory) {
                Copy-Item -LiteralPath (Join-Path $OperatorNamesDirectory 'operators.json') -Destination $namesPath
                Copy-Item -LiteralPath (Join-Path $OperatorNamesDirectory 'MAA-OPERATORS-LICENSE.txt') -Destination $licensePath
            } else {
                Invoke-WebRequest -Uri $operatorSource -OutFile $namesPath -TimeoutSec 20
                Invoke-WebRequest -Uri "$upstream/LICENSE" -OutFile $licensePath -TimeoutSec 20
            }
            # The same rules as the GUI and the overlay: at most 8 MiB, and at least one char_
            # entry with a name of at most 64 characters (UTF-32 has four bytes per character).
            if ((Get-Item -LiteralPath $namesPath).Length -gt 8MB) { throw 'operators.json is larger than 8 MiB.' }
            $chars = (Get-Content -LiteralPath $namesPath -Raw | ConvertFrom-Json -AsHashtable)['chars']
            if ($chars -isnot [System.Collections.IDictionary] -or -not ($chars.Keys | Where-Object {
                $_.StartsWith('char_') -and $chars[$_] -is [System.Collections.IDictionary] -and
                    $chars[$_]['name'] -is [string] -and $chars[$_]['name'] -ne '' -and
                    [Text.Encoding]::UTF32.GetByteCount($chars[$_]['name']) -le 64 * 4
            } | Select-Object -First 1)) { throw 'operators.json names no operator.' }
            if ((Get-Content -LiteralPath $licensePath -Raw) -notmatch 'GNU AFFERO GENERAL PUBLIC LICENSE') {
                throw 'MAA license download is not the AGPL text.'
            }
        }
        Invoke-Step 'ZIP and verification' {
            $manifest = [ordered]@{
                commit = $commit
                dirty = $dirty
                target = $target
                guiVersion = (Get-Item -LiteralPath (Join-Path $payload "$gui.exe")).VersionInfo.ProductVersion
                operatorSource = $operatorSource
                operatorNamesMode = if ($OperatorNamesDirectory) { 'local' } else { 'download' }
            }
            $manifest | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $payload 'build-info.json') -Encoding utf8
            $hashes = [ordered]@{}
            foreach ($file in Get-ChildItem -LiteralPath $payload -File | Sort-Object Name) {
                $hashes[$file.Name] = (Get-FileHash -LiteralPath $file.FullName).Hash.ToLowerInvariant()
            }
            $sums = Join-Path $payload 'SHA256SUMS.txt'
            $hashes.Keys | ForEach-Object { "$($hashes[$_]) *$_" } | Set-Content -LiteralPath $sums -Encoding utf8
            $hashes['SHA256SUMS.txt'] = (Get-FileHash -LiteralPath $sums).Hash.ToLowerInvariant()

            $archive = Join-Path $stage "$archiveName.zip"
            [IO.Compression.ZipFile]::CreateFromDirectory($payload, $archive, 'Optimal', $true)
            $zip = [IO.Compression.ZipFile]::OpenRead($archive)
            try {
                if ($zip.Entries.Count -ne $hashes.Count) { throw 'Unexpected ZIP contents.' }
                foreach ($file in $hashes.Keys) {
                    $entry = $zip.GetEntry("$archiveName/$file")
                    if (-not $entry) { throw "ZIP is missing $file." }
                    $stream = $entry.Open()
                    try {
                        if ((Get-FileHash -InputStream $stream).Hash -ine $hashes[$file]) {
                            throw "ZIP checksum mismatch for $file."
                        }
                    } finally {
                        $stream.Dispose()
                    }
                }
            } finally {
                $zip.Dispose()
            }
            $destination = Join-Path $out "$archiveName.zip"
            $sha = (Get-FileHash -LiteralPath $archive).Hash.ToLowerInvariant()
            [IO.File]::Move($archive, $destination, $true)
            Write-Host "Package: $destination"
            Write-Host "SHA-256: $sha"
        }
    } finally {
        [IO.Directory]::Delete($stage, $true)
    }
} finally {
    Pop-Location
}
