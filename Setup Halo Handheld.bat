@echo off
title Halo Handheld Setup
cd /d "%~dp0"

REM Prefer the self-contained Rust Setup Wizard (zero Python, zero WSL, direct .iso support).
if exist "%~dp0halo-cook.exe" (
  "%~dp0halo-cook.exe" --wizard %*
  goto :end
)
if exist "%~dp0bin\halo-cook.exe" (
  "%~dp0bin\halo-cook.exe" --wizard %*
  goto :end
)

where py >nul 2>nul
if %errorlevel%==0 (
  py -3 tools\setup_gui.py
  goto :end
)
where python >nul 2>nul
if %errorlevel%==0 (
  python tools\setup_gui.py
  goto :end
)
echo Could not find halo-cook.exe or Python 3.
echo Download the full Halo Handheld Setup zip from GitHub Releases (no Python needed),
echo or install Python 3 from https://www.python.org/downloads/ (check "Add Python to PATH").
pause
:end
