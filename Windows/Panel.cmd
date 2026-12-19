@echo off
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\manage.ps1" Panel
if errorlevel 1 pause
