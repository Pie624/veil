# Downloads the official Xray-core Windows build that Veil is tested with into vendor\xray,
# and refuses it unless the SHA-256 matches and wintun.dll carries WireGuard's signature.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$version = 'v26.11.9'
$sha256 = '1262522266337b824f07beb8e1375786b437683b3890105469088f8e17e0a69d'
$url = "https://github.com/XTLS/Xray-core/releases/download/$version/Xray-windows-64.zip"

$work = Join-Path ([IO.Path]::GetTempPath()) "veil-xray-$([guid]::NewGuid())"
New-Item -ItemType Directory -Force $work | Out-Null
try {
    $zip = Join-Path $work 'Xray-windows-64.zip'
    Write-Output "Downloading Xray-core $version..."
    Invoke-WebRequest $url -OutFile $zip -UseBasicParsing
    $actual = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $sha256) { throw "Checksum mismatch: expected $sha256, got $actual" }

    Expand-Archive $zip -DestinationPath (Join-Path $work 'x')
    $out = Join-Path $PSScriptRoot 'vendor\xray'
    New-Item -ItemType Directory -Force $out | Out-Null
    foreach ($f in 'xray.exe', 'wintun.dll', 'LICENSE', 'LICENSE-Wintun') {
        Copy-Item (Join-Path $work "x\$f") $out -Force
    }
    $sig = Get-AuthenticodeSignature (Join-Path $out 'wintun.dll')
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'WireGuard LLC') {
        throw 'wintun.dll signature check failed'
    }
    Write-Output "Xray-core $version is ready in vendor\xray (SHA-256 and Wintun signature verified)."
}
finally {
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
