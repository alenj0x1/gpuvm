@echo off
rem Builds dist\nvapi64.dll (MSVC 2022 Build Tools, x64, static CRT) at low priority.
rem Only dist\ is inside guest\ (the installer ships guest\ as is): objects go to app\guest-nvapi-obj.
setlocal
cd /d "%~dp0"
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvarsall.bat" x64 >nul || exit /b 1
set "OBJ=%~dp0..\..\app\guest-nvapi-obj"
if not exist dist mkdir dist
if not exist "%OBJ%" mkdir "%OBJ%"
start "" /low /wait /b rc /nologo /fo "%OBJ%\nvapi_proxy.res" nvapi_proxy.rc || exit /b 1
start "" /low /wait /b cl /nologo /MT /O2 /W4 /EHsc /LD /Fo"%OBJ%\\" nvapi_proxy.cpp "%OBJ%\nvapi_proxy.res" /link /DEF:exports.def /IMPLIB:"%OBJ%\nvapi64.lib" /OUT:dist\nvapi64.dll dxgi.lib d3d12.lib advapi32.lib || exit /b 1
if not exist dist\nvapi64.dll exit /b 1
copy /y LICENSE-APPSANDBOX.txt dist\ >nul
