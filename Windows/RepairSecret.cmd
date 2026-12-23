@echo off
setlocal
chcp 65001 >nul
cd /d "%~dp0"
echo 正在检查 private\config.yaml 的 Mihomo 控制器密钥...
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\manage.ps1" RepairSecret
if errorlevel 1 (
  echo.
  echo 修复失败。请查看上面的错误信息，或检查 private\config.yaml 是否可读。
  pause
  exit /b 1
)
echo.
echo 控制器密钥已准备好。请重新双击 MihomoLauncher.exe，再打开 Zashboard。
pause
