# Fetches NVIDIA's DLSS library, which DLAA and DLSS run (graphics\docs\dlaa-dlss.md).
#
#   .\scripts\fetch-dlss.ps1
#
# Downloads from NVIDIA's repository (pinned to a version, checked by sha256) into graphics\vendor\dlss\:
#   nvngx_dlss.dll       the release build, for the package's GW2Graphics\
#   DLSS-LICENSE.txt     the license of NVIDIA's RTX SDKs, shipped with it
# Whoever publishes a package with them accepts that license.

$ErrorActionPreference = 'Stop'
$version = 'v310.9.16'
$url = "https://raw.githubusercontent.com/NVIDIA/DLSS/$version"
$files = @(
    @{ From = 'lib/Windows_x86_64/rel/nvngx_dlss.dll'; To = 'nvngx_dlss.dll'; Sha256 = 'd00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e' }
    @{ From = 'LICENSE.txt'; To = 'DLSS-LICENSE.txt'; Sha256 = 'd4216e39ebef5f9b50a6712ebb37beeb5379862a67733a9999c651f21592aaf0' }
)

$out = Join-Path (Split-Path -Parent $PSScriptRoot) 'vendor\dlss'
New-Item -ItemType Directory -Force $out | Out-Null
foreach ($f in $files) {
    $path = Join-Path $out $f.To
    # A file of another version is fetched again.
    if ((Test-Path $path) -and (Get-FileHash $path -Algorithm SHA256).Hash -eq $f.Sha256) { continue }
    $part = "$path.part"
    try {
        curl.exe -sSfL -o $part "$url/$($f.From)"
        if ($LASTEXITCODE) { throw "download failed: $url/$($f.From)" }
        $got = (Get-FileHash $part -Algorithm SHA256).Hash.ToLower()
        if ($got -ne $f.Sha256) { throw "sha256 mismatch for $($f.To): $got" }
        Move-Item $part $path -Force
    } finally {
        Remove-Item $part -Force -ErrorAction SilentlyContinue
    }
}
Write-Host "DLSS $version -> $out"
