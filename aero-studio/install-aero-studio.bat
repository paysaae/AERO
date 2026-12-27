@echo off
setlocal EnableExtensions EnableDelayedExpansion

chcp 65001 >nul 2>&1
title AERO Studio - VS Code Extension Installer (v0.5.1)

set "SILENT=0"
if /I "%~1"=="--silent" set "SILENT=1"
if /I "%~1"=="/S" set "SILENT=1"

set "EXT_DIR=%~dp0"
set "EXT_ID=aero-lang.aero-studio"
set "EXT_VERSION=0.5.1"
set "VSIX_FILE=%EXT_DIR%aero-studio-%EXT_VERSION%.vsix"
set "TARGET_DIR=%USERPROFILE%\.vscode\extensions\%EXT_ID%-%EXT_VERSION%"

if "%SILENT%"=="0" (
    echo ============================================================
    echo   AERO Studio v%EXT_VERSION% - Official VS Code Extension Installer
    echo   Less Code. More Possibilities.
    echo ============================================================
    echo.
)

REM 1. Detect VS Code CLI (PATH, LocalAppData, ProgramFiles)
set "CODE_CMD="
for /f "delims=" %%I in ('where code.cmd 2^>nul') do (
    if not defined CODE_CMD set "CODE_CMD=%%I"
)
if not defined CODE_CMD (
    if exist "%LOCALAPPDATA%\Programs\Microsoft VS Code\bin\code.cmd" (
        set "CODE_CMD=%LOCALAPPDATA%\Programs\Microsoft VS Code\bin\code.cmd"
    )
)
if not defined CODE_CMD (
    if exist "%ProgramFiles%\Microsoft VS Code\bin\code.cmd" (
        set "CODE_CMD=%ProgramFiles%\Microsoft VS Code\bin\code.cmd"
    )
)
if not defined CODE_CMD (
    if exist "%ProgramFiles(x86)%\Microsoft VS Code\bin\code.cmd" (
        set "CODE_CMD=%ProgramFiles(x86)%\Microsoft VS Code\bin\code.cmd"
    )
)

REM 2. If running silently (e.g. from NSIS) and VS Code is not installed, do not block
if "%SILENT%"=="1" (
    if not defined CODE_CMD (
        if not exist "%USERPROFILE%\.vscode" (
            echo [AERO Studio] VS Code algilanmadi; eklenti kurulumu atlandi.
            exit /b 0
        )
    )
)

REM 3. Prefer official VSIX installation via VS Code CLI when available
if defined CODE_CMD (
    if exist "%VSIX_FILE%" (
        echo [1/2] VS Code algilandi: "%CODE_CMD%"
        echo [2/2] VSIX paketi kuruluyor: "%VSIX_FILE%"
        call "%CODE_CMD%" --install-extension "%VSIX_FILE%" --force >nul 2>&1
        if !ERRORLEVEL! EQU 0 (
            echo.
            echo [OK] AERO Studio v%EXT_VERSION% VS Code icine basariyla kuruldu!
            echo      VS Code aciksa yeniden yukleyin ^(Ctrl+Shift+P -^> Reload Window^).
            goto :DONE_OK
        ) else (
            echo [UYARI] VSIX CLI kurulumu kod !ERRORLEVEL! dondurdu; dogrudan dosya kopyalama deneniyor...
        )
    )
)

REM 4. Direct copy installation to %USERPROFILE%\.vscode\extensions\aero-lang.aero-studio-0.2.0
echo [1/2] Eklenti dizini hazirlaniyor: "%TARGET_DIR%"
if not exist "%USERPROFILE%\.vscode\extensions" (
    mkdir "%USERPROFILE%\.vscode\extensions" >nul 2>&1
)

REM Remove previous AERO Studio versions cleanly
for /d %%D in ("%USERPROFILE%\.vscode\extensions\%EXT_ID%-*") do (
    rmdir /s /q "%%D" >nul 2>&1
)

mkdir "%TARGET_DIR%" >nul 2>&1
mkdir "%TARGET_DIR%\src" >nul 2>&1
mkdir "%TARGET_DIR%\syntaxes" >nul 2>&1
mkdir "%TARGET_DIR%\snippets" >nul 2>&1

echo [2/2] AERO Studio dosyalari kopyalaniyor...
copy /y "%EXT_DIR%package.json" "%TARGET_DIR%\package.json" >nul || goto :COPY_ERR
if exist "%EXT_DIR%README.md" copy /y "%EXT_DIR%README.md" "%TARGET_DIR%\README.md" >nul
copy /y "%EXT_DIR%language-configuration.json" "%TARGET_DIR%\language-configuration.json" >nul || goto :COPY_ERR
copy /y "%EXT_DIR%arc-language-configuration.json" "%TARGET_DIR%\arc-language-configuration.json" >nul || goto :COPY_ERR
copy /y "%EXT_DIR%src\extension.js" "%TARGET_DIR%\src\extension.js" >nul || goto :COPY_ERR
copy /y "%EXT_DIR%src\aero_predictor.js" "%TARGET_DIR%\src\aero_predictor.js" >nul || goto :COPY_ERR
copy /y "%EXT_DIR%syntaxes\aero.tmLanguage.json" "%TARGET_DIR%\syntaxes\aero.tmLanguage.json" >nul || goto :COPY_ERR
copy /y "%EXT_DIR%syntaxes\arc.tmLanguage.json" "%TARGET_DIR%\syntaxes\arc.tmLanguage.json" >nul || goto :COPY_ERR
copy /y "%EXT_DIR%snippets\aero.json" "%TARGET_DIR%\snippets\aero.json" >nul || goto :COPY_ERR
copy /y "%EXT_DIR%snippets\arc.json" "%TARGET_DIR%\snippets\arc.json" >nul || goto :COPY_ERR
if exist "%EXT_DIR%icon.png" copy /y "%EXT_DIR%icon.png" "%TARGET_DIR%\icon.png" >nul

echo.
echo [OK] AERO Studio v%EXT_VERSION% basariyla kuruldu!
echo      Konum: "%TARGET_DIR%"
if not defined CODE_CMD (
    echo [NOT] VS Code PATH uzerinde algilanmadi. VS Code kuruldugunda eklenti otomatik taninacaktir.
) else (
    echo      VS Code'u yeniden baslatarak eklentiyi etkinlestirebilirsiniz.
)

:DONE_OK
if "%SILENT%"=="0" (
    echo.
    pause
)
exit /b 0

:COPY_ERR
echo.
echo [HATA] Eklenti dosyalari kopyalanamadi. Dosya izinlerini veya kaynak klasoru kontrol edin.
if "%SILENT%"=="0" (
    echo.
    pause
)
exit /b 1
