# RLYNO-Voice installer for Windows 10/11 (64-bit).
#
#   irm https://raw.githubusercontent.com/rlyno/rlyno-voice/main/scripts/install.ps1 | iex
#
# Downloads the latest installer with PowerShell and runs it. A file fetched this way carries no
# "downloaded from the internet" mark, so SmartScreen doesn't stop it with "Windows protected your PC".
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # the progress bar makes Invoke-WebRequest very slow

$url = if ($env:RLYNO_VOICE_EXE_URL) { $env:RLYNO_VOICE_EXE_URL } else {
  'https://github.com/rlyno/rlyno-voice/releases/latest/download/RLYNO-Voice-Windows-setup.exe'
}

if (-not [Environment]::Is64BitOperatingSystem) {
  Write-Host 'RLYNO-Voice needs 64-bit Windows.' -ForegroundColor Red
  return
}

$exe = Join-Path $env:TEMP 'RLYNO-Voice-setup.exe'
Write-Host '==> Downloading RLYNO-Voice...' -ForegroundColor Cyan
try {
  Invoke-WebRequest -Uri $url -OutFile $exe -UseBasicParsing
} catch {
  Write-Host 'Download failed. Check your internet connection and try again.' -ForegroundColor Red
  return
}
# Just in case: remove the internet mark if anything added it.
Unblock-File -Path $exe -ErrorAction SilentlyContinue

Write-Host '==> Running the installer...' -ForegroundColor Cyan
Start-Process -FilePath $exe -Wait
Remove-Item $exe -ErrorAction SilentlyContinue
Write-Host '==> Done. Find RLYNO-Voice in the Start menu.' -ForegroundColor Cyan
