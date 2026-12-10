# Builds dist\Veil-<version>-win64.zip from the release build and the vendored Xray-core.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$out = Join-Path $PSScriptRoot 'dist\Veil'
if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory -Force (Join-Path $out 'core') | Out-Null
Copy-Item target\release\Veil.exe $out
# The terminal command: Windows runs veil.com before Veil.exe when you type "veil".
Copy-Item target\release\veil-cli.exe (Join-Path $out 'veil.com')
Copy-Item vendor\xray\xray.exe (Join-Path $out 'core')
Copy-Item vendor\xray\LICENSE (Join-Path $out 'core\LICENSE-Xray.txt')
# TUN mode: Wintun driver (signed by WireGuard LLC), shipped in the official Xray release.
Copy-Item vendor\xray\wintun.dll (Join-Path $out 'core')
Copy-Item vendor\xray\LICENSE-Wintun (Join-Path $out 'core\LICENSE-Wintun.txt')
Copy-Item dist-readme.txt (Join-Path $out 'README.txt')
$zip = Join-Path $PSScriptRoot "dist\Veil-$version-win64.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path $out -DestinationPath $zip
Get-Item $zip | Select-Object FullName, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } }
