@echo off
rem Compila ClaylandUI (release) e prepara ClaylandUI.zip da condividere.
rem I file di compilazione vanno in una cartella corta per evitare percorsi troppo lunghi.
cd /d "%~dp0"
if "%CARGO_TARGET_DIR%"=="" set "CARGO_TARGET_DIR=%TEMP%\claylandui-target"
rem prima l'effetto voce (clay_voice.dll), che il programma include al suo interno
"%USERPROFILE%\.cargo\bin\cargo.exe" build --release --manifest-path apo\Cargo.toml || exit /b 1
"%USERPROFILE%\.cargo\bin\cargo.exe" build --release || exit /b 1
if not exist dist mkdir dist
if exist dist\DynamicIsland.exe del dist\DynamicIsland.exe
copy /y "%CARGO_TARGET_DIR%\release\claylandui.exe" "dist\ClaylandUI.exe" >nul
copy /y LEGGIMI.txt dist\LEGGIMI.txt >nul
if exist DynamicIsland.zip del DynamicIsland.zip
powershell -NoProfile -Command "Compress-Archive -Force -Path dist\ClaylandUI.exe, dist\LEGGIMI.txt -DestinationPath ClaylandUI.zip"
echo Pronto: ClaylandUI.zip
