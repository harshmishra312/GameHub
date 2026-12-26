# Puts together GameHub.zip: the program and its parts, never anyone's data folder.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$zip = Join-Path $root 'GameHub.zip'
if (Test-Path $zip) { Remove-Item $zip }
& "$root\bin\7z.exe" a -tzip -mx=7 $zip "$root\target\release\GameHub.exe" "$root\bin" "$root\art" "$root\README.md" "$root\THIRD-PARTY.txt" | Out-Null
if ($LASTEXITCODE) { throw '7-Zip failed' }
