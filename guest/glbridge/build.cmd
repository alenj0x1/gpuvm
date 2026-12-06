@echo off
rem Builds dist\nvoglv64.dll and dist\nvoglv32.dll (MSVC 2022 Build Tools, static CRT) at low priority.
rem Only dist\ is inside guest\ (the installer ships guest\ as is): objects go to app\guest-glbridge-obj.
setlocal
cd /d "%~dp0"
if "%1"=="" (
  cmd /d /c "%~f0" x64 || exit /b 1
  cmd /d /c "%~f0" x86 || exit /b 1
  exit /b 0
)
set "OBJ=%~dp0..\..\app\guest-glbridge-obj\%1"
if not exist dist mkdir dist
if not exist "%OBJ%" mkdir "%OBJ%"
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvarsall.bat" %1 >nul || exit /b 1
if "%1"=="x64" (
  start "" /low /wait /b ml64 /nologo /c /Fo"%OBJ%\thunks64.obj" thunks64.asm || exit /b 1
  start "" /low /wait /b cl /nologo /MT /O2 /W4 /GS- /LD /Fo"%OBJ%\bridge64.obj" bridge.c "%OBJ%\thunks64.obj" /link /DEF:bridge.def /IMPLIB:"%OBJ%\bridge64.lib" /OUT:dist\nvoglv64.dll user32.lib kernel32.lib advapi32.lib || exit /b 1
  if not exist dist\nvoglv64.dll exit /b 1
) else (
  start "" /low /wait /b ml /nologo /safeseh /c /Fo"%OBJ%\thunks32.obj" thunks32.asm || exit /b 1
  start "" /low /wait /b cl /nologo /MT /O2 /W4 /GS- /LD /Fo"%OBJ%\bridge32.obj" bridge.c "%OBJ%\thunks32.obj" /link /DEF:bridge.def /SAFESEH /IMPLIB:"%OBJ%\bridge32.lib" /OUT:dist\nvoglv32.dll user32.lib kernel32.lib advapi32.lib || exit /b 1
  if not exist dist\nvoglv32.dll exit /b 1
)
