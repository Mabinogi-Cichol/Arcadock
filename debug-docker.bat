@echo off
chcp 65001 >nul
setlocal EnableExtensions
cd /d "%~dp0"
where docker >nul 2>&1 || (echo 未找到 Docker，请安装 Docker Desktop。 & goto :fail)
docker info >nul 2>&1
if errorlevel 1 (echo Docker 未运行，请启动 Docker Desktop。 & goto :fail)
if not defined ARCADOCK_PORT set "ARCADOCK_PORT=8080"
if not defined ARCADOCK_ADMIN_TOKEN set "ARCADOCK_ADMIN_TOKEN=dev-admin-token"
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
docker build -t arcadock:debug .
if errorlevel 1 goto :fail
docker rm -f arcadock-debug >nul 2>&1
docker run -d --name arcadock-debug -p "%ARCADOCK_PORT%:8080" -e ARCADOCK_REPO_DIR=/games -e ARCADOCK_DATA_DIR=/data -e "ARCADOCK_ADMIN_TOKEN=%ARCADOCK_ADMIN_TOKEN%" -v "%~dp0.local\debug\games:/games:ro" -v "%~dp0.local\debug\data:/data" arcadock:debug
if errorlevel 1 goto :fail
echo 管理员令牌：%ARCADOCK_ADMIN_TOKEN%
echo 停止并清理容器：docker rm -f arcadock-debug
powershell -NoProfile -Command "$url = 'http://127.0.0.1:' + $env:ARCADOCK_PORT; $end = (Get-Date).AddSeconds(30); while ((Get-Date) -lt $end) { try { Invoke-WebRequest -UseBasicParsing -Uri ($url + '/api/v1/health') -TimeoutSec 1 | Out-Null; Start-Process $url; exit } catch { Start-Sleep -Milliseconds 500 } }"
docker logs -f arcadock-debug
if errorlevel 1 goto :fail
exit /b 0
:fail
echo 操作失败，请检查以上输出。
pause
exit /b 1
