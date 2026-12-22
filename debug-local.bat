@echo off
chcp 65001 >nul
setlocal EnableExtensions
cd /d "%~dp0"
where pnpm >nul 2>&1 || (echo 未找到 pnpm，请安装并加入 PATH。 & goto :fail)
where cargo >nul 2>&1 || (echo 未找到 cargo，请安装 Rust 并加入 PATH。 & goto :fail)
if not defined ARCADOCK_PORT set "ARCADOCK_PORT=8080"
cd /d "%~dp0web"
if not exist node_modules call pnpm install
if errorlevel 1 goto :fail
call pnpm build
if errorlevel 1 goto :fail
cd /d "%~dp0core"
powershell -NoProfile -Command "$target = [IO.Path]::GetFullPath('%~dp0core\target\debug\arcadock.exe'); $procs = @(Get-Process -Name arcadock -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $target }); if ($procs.Count -gt 0) { Write-Host ('检测到正在运行的调试进程 (PID: ' + ($procs.Id -join ', ') + ')：' + $target); exit 2 }"
if errorlevel 2 (
  choice /C YN /M "是否结束上述进程并继续构建"
  if errorlevel 2 (
    echo 已取消构建，请先关闭正在运行的 arcadock.exe 后重试。
    pause
    exit /b 1
  )
  powershell -NoProfile -Command "$target = [IO.Path]::GetFullPath('%~dp0core\target\debug\arcadock.exe'); $procs = @(Get-Process -Name arcadock -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $target }); if ($procs.Count -gt 0) { $procs | Stop-Process -Force; Start-Sleep -Milliseconds 500 }"
  if errorlevel 1 goto :fail
)
call cargo build
if errorlevel 1 goto :fail
cd /d "%~dp0"
if not exist ".local\debug\games" mkdir ".local\debug\games"
if errorlevel 1 goto :fail
if not exist ".local\debug\data" mkdir ".local\debug\data"
if errorlevel 1 goto :fail
for /d %%D in (".local\debug\games\*") do goto :games_ready
mkdir ".local\debug\games\SampleGame"
if errorlevel 1 goto :fail
>".local\debug\games\SampleGame\readme.txt" echo Arcadock sample game
if errorlevel 1 goto :fail
:games_ready
if not exist ".local\debug\arcadock.toml" (
  >".local\debug\arcadock.toml" (
    echo data_dir = "data"
    echo.
    echo [[libraries]]
    echo id = "default"
    echo name = "游戏库"
    echo paths = ["games"]
  )
  if errorlevel 1 goto :fail
)
echo 配置文件：.local\debug\arcadock.toml
echo 服务地址：http://127.0.0.1:%ARCADOCK_PORT%（关闭此窗口或按 Ctrl+C 停止服务）
start "" /b powershell -NoProfile -Command "$url = 'http://127.0.0.1:' + $env:ARCADOCK_PORT; $end = (Get-Date).AddSeconds(30); while ((Get-Date) -lt $end) { try { Invoke-WebRequest -UseBasicParsing -Uri ($url + '/api/v1/health') -TimeoutSec 1 | Out-Null; Start-Process $url; exit } catch { Start-Sleep -Milliseconds 500 } }"
"core\target\debug\arcadock.exe" --config ".local\debug\arcadock.toml" --listen "127.0.0.1:%ARCADOCK_PORT%"
if errorlevel 1 goto :fail
exit /b 0
:fail
echo 操作失败，请检查以上输出。
pause
exit /b 1
