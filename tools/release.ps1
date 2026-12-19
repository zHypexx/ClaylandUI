# Pubblica una versione su GitHub (serve GitHub CLI: winget install GitHub.cli, poi gh auth login).
# Uso: dalla cartella del progetto, dopo build.cmd:  powershell -File tools\release.ps1 [-Notes "novità"]
# Crea la release vX.Y.Z (versione da Cargo.toml) con allegato dist\ClaylandUI.exe:
# il programma la trova in Impostazioni > Aggiornamenti.
param([string]$Notes = "")
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$ver = (Select-String -Path Cargo.toml -Pattern '^version = "([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$exe = 'dist\ClaylandUI.exe'
if (-not (Test-Path $exe)) { throw "Manca $exe: esegui prima build.cmd" }
$fv = (Get-Item $exe).VersionInfo.FileVersion
if ($fv -ne "$ver.0") { throw "$exe è la versione $fv, non $ver: esegui di nuovo build.cmd" }
if (-not $Notes) { $Notes = "ClaylandUI $ver" }
git tag -f "v$ver"
git push -f origin "v$ver"
gh release create "v$ver" $exe --title "ClaylandUI $ver" --notes $Notes --verify-tag
