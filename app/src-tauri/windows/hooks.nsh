; The GpuVM service (gpuvm-host.exe) runs the virtual machines for the app, which runs without administrator.

!macro NSIS_HOOK_PREINSTALL
  ; Updating: stop the service so its files can be replaced (its workers stop with it).
  IfFileExists "$INSTDIR\gpuvm-host.exe" 0 +2
    nsExec::Exec '"$INSTDIR\gpuvm-host.exe" stop'
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Left by versions that ran a PowerShell module: nothing runs them any more.
  RMDir /r "$INSTDIR\pwsh"
  RMDir /r "$INSTDIR\gpuvm\src"
  nsExec::Exec '"$INSTDIR\gpuvm-host.exe" install'
  Pop $0
  StrCmp $0 "0" +2
    MessageBox MB_ICONEXCLAMATION "No se pudo registrar el servicio de GpuVM. Abre GpuVM y elige «Reparar»."
  ; An update keeps the Start menu shortcut, and with it the app id it was made with: Windows shows the app's
  ; notifications only for the id on its shortcut, so the shortcut always gets this version's id.
  ${If} ${FileExists} "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    !insertmacro SetLnkAppUserModelId "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  IfFileExists "$INSTDIR\gpuvm-host.exe" 0 +2
    nsExec::Exec '"$INSTDIR\gpuvm-host.exe" uninstall'
!macroend
