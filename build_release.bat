@echo off
setlocal enabledelayedexpansion

echo [1/4] Checking tools...
where cargo >nul 2>&1
if errorlevel 1 (
    echo ERROR: cargo not found in PATH. Install Rust via https://rustup.rs/
    exit /b 1
)

where zig >nul 2>&1
if not errorlevel 1 goto :zig_ready

if exist "%LOCALAPPDATA%\Microsoft\WinGet\Links\zig.exe" set "PATH=%LOCALAPPDATA%\Microsoft\WinGet\Links;!PATH!"
where zig >nul 2>&1
if not errorlevel 1 goto :zig_ready

for /d %%P in ("%LOCALAPPDATA%\Microsoft\WinGet\Packages\zig.zig*") do (
    if exist "%%~P\zig.exe" set "PATH=%%~P;!PATH!"
    for /d %%D in ("%%~P\*") do if exist "%%~D\zig.exe" set "PATH=%%~D;!PATH!"
)
where zig >nul 2>&1
if not errorlevel 1 goto :zig_ready

for %%D in ("%USERPROFILE%\scoop\shims" "C:\ProgramData\chocolatey\bin" "%LOCALAPPDATA%\Programs\zig" "C:\zig") do (
    if exist "%%~D\zig.exe" set "PATH=%%~D;!PATH!"
)
where zig >nul 2>&1
if not errorlevel 1 goto :zig_ready

echo ERROR: zig not found in PATH.
echo Install once: winget install zig.zig
echo Then restart terminal and run build_release.bat again.
exit /b 1

:zig_ready

cargo-zigbuild --version >nul 2>&1
if errorlevel 1 (
    echo ERROR: cargo-zigbuild is not installed.
    echo Install once: cargo install cargo-zigbuild
    exit /b 1
)

where rustup >nul 2>&1
if not errorlevel 1 (
    rustup target list --installed | findstr /B /C:"x86_64-unknown-linux-gnu" >nul 2>&1
    if errorlevel 1 (
        echo Installing Rust std target x86_64-unknown-linux-gnu...
        rustup target add x86_64-unknown-linux-gnu
        if errorlevel 1 exit /b 1
    )
)

:: 0. Check and download FFmpeg binaries if missing
if not exist "third_party\ffmpeg\windows\ffmpeg.exe" (
    echo [FFmpeg] Windows binary not found. Downloading static FFmpeg...
    if not exist "third_party\ffmpeg\windows" mkdir "third_party\ffmpeg\windows"
    curl --fail --ssl-no-revoke -L -o "third_party\ffmpeg\windows\ffmpeg.zip" https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip
    if !ERRORLEVEL! NEQ 0 (
        del /f /q "third_party\ffmpeg\windows\ffmpeg.zip" >nul 2>&1
        curl --fail --ssl-no-revoke -L -o "third_party\ffmpeg\windows\ffmpeg.zip" https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip
    )
    if exist "third_party\ffmpeg\windows\ffmpeg.zip" (
        powershell -Command "$ProgressPreference='SilentlyContinue'; Expand-Archive -Path 'third_party\ffmpeg\windows\ffmpeg.zip' -DestinationPath 'third_party\ffmpeg\windows\tmp' -Force; $bin = (Get-ChildItem 'third_party\ffmpeg\windows\tmp' -Filter 'ffmpeg.exe' -Recurse | Where-Object { -not $_.PSIsContainer } | Select-Object -First 1); if ($bin) { Move-Item -Force $bin.FullName 'third_party\ffmpeg\windows\ffmpeg.exe' }; Remove-Item -Recurse -Force 'third_party\ffmpeg\windows\tmp', 'third_party\ffmpeg\windows\ffmpeg.zip'"
    )
)

if not exist "third_party\ffmpeg\linux\ffmpeg" (
    echo [FFmpeg] Linux binary not found. Downloading static FFmpeg...
    if not exist "third_party\ffmpeg\linux" mkdir "third_party\ffmpeg\linux"
    curl --fail --ssl-no-revoke -L -o "third_party\ffmpeg\linux\ffmpeg.zip" https://ffmpeg.martin-riedl.de/redirect/latest/linux/amd64/release/ffmpeg.zip
    if exist "third_party\ffmpeg\linux\ffmpeg.zip" (
        powershell -Command "$ProgressPreference='SilentlyContinue'; Expand-Archive -Path 'third_party\ffmpeg\linux\ffmpeg.zip' -DestinationPath 'third_party\ffmpeg\linux\tmp' -Force; $bin = (Get-ChildItem 'third_party\ffmpeg\linux\tmp' -Filter 'ffmpeg' -Recurse | Where-Object { -not $_.PSIsContainer } | Select-Object -First 1); if ($bin) { Move-Item -Force $bin.FullName 'third_party\ffmpeg\linux\ffmpeg' }; Remove-Item -Recurse -Force 'third_party\ffmpeg\linux\tmp', 'third_party\ffmpeg\linux\ffmpeg.zip'"
    )
)

REM 0b. Check and prepare EOS SDK binaries if missing
set "EOS_WIN_BIN="
if exist "third_party\eos\windows\EOSSDK-Win64-Shipping.dll" set "EOS_WIN_BIN=third_party\eos\windows\EOSSDK-Win64-Shipping.dll"
if not defined EOS_WIN_BIN if exist "third_party\eos\EOSSDK-Win64-Shipping.dll" set "EOS_WIN_BIN=third_party\eos\EOSSDK-Win64-Shipping.dll"
if not defined EOS_WIN_BIN if exist "EOSSDK-Win64-Shipping.dll" set "EOS_WIN_BIN=EOSSDK-Win64-Shipping.dll"

set "EOS_LIN_BIN="
if exist "third_party\eos\linux\libEOSSDK-Linux-Shipping.so" set "EOS_LIN_BIN=third_party\eos\linux\libEOSSDK-Linux-Shipping.so"
if not defined EOS_LIN_BIN if exist "third_party\eos\libEOSSDK-Linux-Shipping.so" set "EOS_LIN_BIN=third_party\eos\libEOSSDK-Linux-Shipping.so"
if not defined EOS_LIN_BIN if exist "libEOSSDK-Linux-Shipping.so" set "EOS_LIN_BIN=libEOSSDK-Linux-Shipping.so"

if defined EOS_WIN_BIN if defined EOS_LIN_BIN goto :eos_ready

if defined ANTERIO_EOS_SDK_DIR (
    if exist "%ANTERIO_EOS_SDK_DIR%" (
        powershell -NoProfile -Command "$ProgressPreference='SilentlyContinue'; $dir=$env:ANTERIO_EOS_SDK_DIR; if (-not (Test-Path 'third_party\eos\windows\EOSSDK-Win64-Shipping.dll')) { $f=Get-ChildItem $dir -Filter 'EOSSDK-Win64-Shipping.dll' -Recurse -File -ErrorAction SilentlyContinue | Select-Object -First 1; if ($f) { New-Item -ItemType Directory -Force 'third_party\eos\windows' | Out-Null; Copy-Item -Force $f.FullName 'third_party\eos\windows\EOSSDK-Win64-Shipping.dll' } }; if (-not (Test-Path 'third_party\eos\linux\libEOSSDK-Linux-Shipping.so')) { $f=Get-ChildItem $dir -Filter 'libEOSSDK-Linux-Shipping.so' -Recurse -File -ErrorAction SilentlyContinue | Select-Object -First 1; if ($f) { New-Item -ItemType Directory -Force 'third_party\eos\linux' | Out-Null; Copy-Item -Force $f.FullName 'third_party\eos\linux\libEOSSDK-Linux-Shipping.so' } }"
    )
)

set "EOS_ZIP="
set "EOS_ZIP_TEMP=0"
if defined ANTERIO_EOS_SDK_ZIP if exist "%ANTERIO_EOS_SDK_ZIP%" set "EOS_ZIP=%ANTERIO_EOS_SDK_ZIP%"
if not defined EOS_ZIP for %%Z in ("third_party\eos\*.zip" "EOS-SDK*.zip" "*EOSSDK*.zip") do (
    if not defined EOS_ZIP if exist "%%~fZ" set "EOS_ZIP=%%~fZ"
)

if not defined EOS_ZIP if defined ANTERIO_EOS_SDK_URL (
    echo [EOS SDK] Downloading EOS SDK archive from ANTERIO_EOS_SDK_URL...
    if not exist "third_party\eos" mkdir "third_party\eos"
    curl --fail --ssl-no-revoke -L -o "third_party\eos\eos_sdk_download.zip" "%ANTERIO_EOS_SDK_URL%"
    if exist "third_party\eos\eos_sdk_download.zip" (
        if defined ANTERIO_EOS_SDK_SHA256 (
            powershell -NoProfile -Command "$got=(Get-FileHash 'third_party\eos\eos_sdk_download.zip' -Algorithm SHA256).Hash.ToLower(); if ($got -ne $env:ANTERIO_EOS_SDK_SHA256.ToLower()) { Write-Error ('EOS SDK SHA-256 mismatch: ' + $got); exit 1 }"
            if errorlevel 1 (
                del /f /q "third_party\eos\eos_sdk_download.zip" >nul 2>&1
                exit /b 1
            )
        )
        set "EOS_ZIP=third_party\eos\eos_sdk_download.zip"
        set "EOS_ZIP_TEMP=1"
    )
)

if defined EOS_ZIP if exist "%EOS_ZIP%" (
    echo [EOS SDK] Extracting EOS SDK binaries from %EOS_ZIP%...
    powershell -NoProfile -Command "$ProgressPreference='SilentlyContinue'; Remove-Item -Recurse -Force 'third_party\eos\tmp' -ErrorAction SilentlyContinue; Expand-Archive -Path $env:EOS_ZIP -DestinationPath 'third_party\eos\tmp' -Force; $dll=Get-ChildItem 'third_party\eos\tmp' -Filter 'EOSSDK-Win64-Shipping.dll' -Recurse -File -ErrorAction SilentlyContinue | Select-Object -First 1; if ($dll) { New-Item -ItemType Directory -Force 'third_party\eos\windows' | Out-Null; Move-Item -Force $dll.FullName 'third_party\eos\windows\EOSSDK-Win64-Shipping.dll' }; $so=Get-ChildItem 'third_party\eos\tmp' -Filter 'libEOSSDK-Linux-Shipping.so' -Recurse -File -ErrorAction SilentlyContinue | Select-Object -First 1; if ($so) { New-Item -ItemType Directory -Force 'third_party\eos\linux' | Out-Null; Move-Item -Force $so.FullName 'third_party\eos\linux\libEOSSDK-Linux-Shipping.so' }; Remove-Item -Recurse -Force 'third_party\eos\tmp' -ErrorAction SilentlyContinue"
    if "%EOS_ZIP_TEMP%"=="1" del /f /q "%EOS_ZIP%" >nul 2>&1
)

:eos_ready
set "EOS_WIN_BIN="
if exist "third_party\eos\windows\EOSSDK-Win64-Shipping.dll" set "EOS_WIN_BIN=third_party\eos\windows\EOSSDK-Win64-Shipping.dll"
if not defined EOS_WIN_BIN if exist "third_party\eos\EOSSDK-Win64-Shipping.dll" set "EOS_WIN_BIN=third_party\eos\EOSSDK-Win64-Shipping.dll"
if not defined EOS_WIN_BIN if exist "EOSSDK-Win64-Shipping.dll" set "EOS_WIN_BIN=EOSSDK-Win64-Shipping.dll"

set "EOS_LIN_BIN="
if exist "third_party\eos\linux\libEOSSDK-Linux-Shipping.so" set "EOS_LIN_BIN=third_party\eos\linux\libEOSSDK-Linux-Shipping.so"
if not defined EOS_LIN_BIN if exist "third_party\eos\libEOSSDK-Linux-Shipping.so" set "EOS_LIN_BIN=third_party\eos\libEOSSDK-Linux-Shipping.so"
if not defined EOS_LIN_BIN if exist "libEOSSDK-Linux-Shipping.so" set "EOS_LIN_BIN=libEOSSDK-Linux-Shipping.so"

if exist "third_party\ffmpeg\windows\ffmpeg.exe" (
    echo [FFmpeg] Embedding Windows static binary from third_party\ffmpeg\windows\ffmpeg.exe
) else (
    echo [FFmpeg] Optional third_party\ffmpeg\windows\ffmpeg.exe not found; runtime will look next to exe or in PATH.
)
if exist "third_party\ffmpeg\linux\ffmpeg" (
    echo [FFmpeg] Embedding Linux static binary from third_party\ffmpeg\linux\ffmpeg
) else (
    echo [FFmpeg] Optional third_party\ffmpeg\linux\ffmpeg not found; runtime will look next to binary or in PATH.
)
if defined EOS_WIN_BIN (
    echo [EOS SDK] Embedding Windows EOS SDK from %EOS_WIN_BIN%
) else (
    echo [EOS SDK] Optional Windows EOS SDK not found; building without embedded EOS.
    echo           To enable EOS: put EOS C SDK zip from https://dev.epicgames.com/portal into third_party\eos\ ^(or set ANTERIO_EOS_SDK_URL^).
)
if defined EOS_LIN_BIN (
    echo [EOS SDK] Embedding Linux EOS SDK from %EOS_LIN_BIN%
) else (
    echo [EOS SDK] Optional Linux EOS SDK not found; building without embedded EOS.
)

echo.
echo [2/4] Building Windows release (x86_64-pc-windows-msvc)...
cargo build --release
if errorlevel 1 (
    echo ERROR: Windows release build failed.
    exit /b 1
)

echo.
echo [3/4] Building Linux release (x86_64-unknown-linux-gnu)...
cargo zigbuild --release --target x86_64-unknown-linux-gnu
if errorlevel 1 (
    echo ERROR: Linux release build failed.
    exit /b 1
)

echo.
echo [4/4] Collecting standalone binaries into dist\...
if not exist dist mkdir dist
copy /Y "target\release\anterio.exe" "dist\anterio.exe" >nul
if errorlevel 1 exit /b 1
copy /Y "target\x86_64-unknown-linux-gnu\release\anterio" "dist\anterio" >nul
if errorlevel 1 exit /b 1

echo.
echo Done! Standalone single-file releases are ready:
for %%F in (dist\anterio.exe dist\anterio) do echo   - %%F  ^(%%~zF bytes^)
echo On Linux run: chmod +x ./anterio