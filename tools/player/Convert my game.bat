@echo off
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0convert.ps1" %1
pause
