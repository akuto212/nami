#requires -Version 5.1
# SPDX-License-Identifier: GPL-3.0-only
# Run explicitly during development. See docs/native-mpv.md for provenance.
[CmdletBinding()]
param([string]$Archive)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64') { throw 'Use x64 PowerShell on Windows.' }

$asset = 'libmpv-audio-x86_64-v0.42.0-1.7z'
$url = "https://github.com/Uyanide/mpv-winbuild-audio/releases/download/v0.42.0-1/$asset"
$archiveHash = '1da3d28d5b4c68fdb9ad7ef5c70f151e1e78da07d3fdea50394d7cb38b30c475'
$dllHash = 'acb92e6d5eeabc1d329a96095eb58e533e479dedf80c02f3553fddd3e1867055'
$libHash = 'bd90e5da40135c953970f35727d683cc3e7c2f5340a01d0147dbc4422f750c6f'

function Assert-PinnedFile([string]$Path, [string]$Expected) {
    $file = Get-Item -LiteralPath $Path -Force
    if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint -or
        $file.PSIsContainer -or (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Expected) {
        throw "Expected a regular file with SHA256 $Expected at $Path"
    }
}

$target = Join-Path (Split-Path -Parent $PSScriptRoot) 'target'
$cache = Join-Path $target 'mpv'
$native = Join-Path $target 'native-audio'
foreach ($directory in $target, $cache, $native) {
    if ([IO.Directory]::CreateDirectory($directory).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Refusing to write through a reparse point: $directory"
    }
}

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$dumpbin = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find 'VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe' | Select-Object -Last 1
if ($LASTEXITCODE -ne 0 -or !$dumpbin) { throw 'Install Visual Studio Build Tools with MSVC x64.' }
$sysroot = & rustc.exe --print sysroot
if ($LASTEXITCODE -ne 0) { throw 'Cannot find the Rust sysroot.' }
$lld = Join-Path $sysroot 'lib\rustlib\x86_64-pc-windows-msvc\bin\rust-lld.exe'

$stage = Join-Path $cache ([Guid]::NewGuid().ToString('N'))
$inputFile = Join-Path $stage $asset
$dll = Join-Path $stage 'libmpv-2.dll'
$def = Join-Path $stage 'mpv.def'
$lib = Join-Path $stage 'mpv.lib'
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    $cached = Join-Path $cache $asset
    if (!$Archive -and (Test-Path -LiteralPath $cached)) { $Archive = $cached }
    if ($Archive) {
        [IO.File]::Copy((Get-Item -LiteralPath $Archive).FullName, $inputFile)
    } else {
        & "$env:SystemRoot\System32\curl.exe" -q --proto '=https' --proto-redir '=https' --max-time 180 --fail --location --show-error --silent --output $inputFile $url
        if ($LASTEXITCODE -ne 0) { throw "Download failed. Supply the pinned $asset via -Archive." }
    }
    Assert-PinnedFile $inputFile $archiveHash
    # Server 2022 ships a tar without LZMA. Use the installed 7-Zip when available.
    $sevenZip = Join-Path $env:ProgramFiles '7-Zip\7z.exe'
    Push-Location -LiteralPath $stage
    try {
        if (Test-Path -LiteralPath $sevenZip -PathType Leaf) {
            & $sevenZip e -y -bso0 $asset 'libmpv-audio-x86_64-v0.42.0-1\libmpv-2.dll'
        } else {
            & "$env:SystemRoot\System32\tar.exe" -xf $asset --strip-components 1 -- libmpv-audio-x86_64-v0.42.0-1/libmpv-2.dll
        }
    } finally {
        Pop-Location
    }
    if ($LASTEXITCODE -ne 0) { throw 'Cannot extract libmpv. Install 7-Zip or use tar with LZMA support.' }
    Assert-PinnedFile $dll $dllHash

    # Generate a deterministic MSVC import library from the actual mpv exports.
    $symbols = & $dumpbin /nologo /exports $dll | ForEach-Object {
        if ($_ -cmatch '\s(mpv_[a-z0-9_]+)\s*$') { $Matches[1] }
    }
    if ($LASTEXITCODE -ne 0 -or @($symbols).Count -ne 54) { throw 'Unexpected libmpv exports.' }
    Set-Content -LiteralPath $def -Encoding Ascii -Value (@('LIBRARY libmpv-2.dll', 'EXPORTS') + $symbols)
    & $lld -flavor link /lib /nologo /machine:x64 "/def:$def" "/out:$lib"
    if ($LASTEXITCODE -ne 0) { throw 'Failed to build mpv.lib.' }
    Assert-PinnedFile $lib $libHash

    # Never overwrite existing files. Repeated runs validate them as well.
    foreach ($path in $dll, $lib) {
        $destination = Join-Path $native (Split-Path -Leaf $path)
        if (!(Test-Path -LiteralPath $destination)) { [IO.File]::Move($path, $destination) }
    }
    Assert-PinnedFile (Join-Path $native 'libmpv-2.dll') $dllHash
    Assert-PinnedFile (Join-Path $native 'mpv.lib') $libHash
    if (!(Test-Path -LiteralPath $cached)) { [IO.File]::Move($inputFile, $cached) }
    Write-Output "Verified libmpv-2.dll and mpv.lib in $native"
} finally {
    foreach ($path in $inputFile, $dll, $def, $lib) { [IO.File]::Delete($path) }
    [IO.Directory]::Delete($stage)
}
