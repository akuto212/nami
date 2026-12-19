# Pinned upstream Inter fonts, kept out of Git.
$ErrorActionPreference = 'Stop'
$root = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\target'))
$archive = Join-Path $root 'reference\inter.zip'
[System.IO.Directory]::CreateDirectory((Split-Path -Parent $archive)) | Out-Null
if (-not (Test-Path -LiteralPath $archive)) {
    & curl.exe -fsSL --proto '=https' --proto-redir '=https' --max-time 150 'https://github.com/rsms/inter/releases/download/v4.1/Inter-4.1.zip' -o $archive
    if ($LASTEXITCODE -ne 0) { throw 'Inter download failed' }
}
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne '9883FDD4A49D4FB66BD8177BA6625EF9A64AA45899767DDE3D36AA425756B11E') {
    throw 'Unexpected Inter archive'
}
$destination = [System.IO.Directory]::CreateDirectory((Join-Path $root 'fonts')).FullName
& tar.exe -xf $archive -C $destination --strip-components 2 extras/ttf/Inter-Regular.ttf extras/ttf/Inter-Medium.ttf extras/ttf/Inter-SemiBold.ttf
if ($LASTEXITCODE -ne 0) { throw 'Inter extraction failed' }
