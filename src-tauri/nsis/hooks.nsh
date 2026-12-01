; Custom NSIS hooks for AnyLeap installer

!macro NSIS_HOOK_PREINSTALL
  ; Terminate running adb and scrcpy processes so AdbWinApi.dll, adb.exe,
  ; SDL3.dll, and other bundled dependencies can be overwritten during update.
  DetailPrint "Stopping background adb and scrcpy processes..."
  ; Stop AnyLeap first: while it runs it restarts the adb server right away,
  ; which keeps AdbWinApi.dll locked. No /T: the updater may have launched this installer.
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM anyleap.exe'
  Pop $0
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM adb.exe /T'
  Pop $0
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM scrcpy.exe /T'
  Pop $0
  Sleep 500
!macroend

!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "Refreshing Windows icon cache..."
  nsExec::Exec '"$SYSDIR\ie4uinit.exe" -show'
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Terminate running adb and scrcpy processes before removing installation files.
  DetailPrint "Stopping background adb and scrcpy processes..."
  ; Stop AnyLeap first: while it runs it restarts the adb server right away,
  ; which keeps AdbWinApi.dll locked. No /T: the updater may have launched this installer.
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM anyleap.exe'
  Pop $0
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM adb.exe /T'
  Pop $0
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM scrcpy.exe /T'
  Pop $0
  Sleep 500
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; --- SPEC-25c ---
  DetailPrint "Removing AnyLeap Explorer context menu..."
  DeleteRegKey HKCU "Software\Classes\*\shell\AnyLeapOpenOnLinked"
  ; --- end SPEC-25c ---
  ; --- SPEC-32 ---
  ClearErrors
  ReadRegStr $0 HKLM "SOFTWARE\Classes\CLSID\{B8F5C21D-6E3B-4A9F-8D42-9C3F5E2A9B10}\InprocServer32" ""
  IfErrors +4 0
    StrCmp $0 "" +3 0
      DetailPrint "Removing AnyLeap virtual camera registration..."
      ExecShell "runas" "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" `-NoProfile -ExecutionPolicy Bypass -Command "Remove-Item -Path 'Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Classes\CLSID\{B8F5C21D-6E3B-4A9F-8D42-9C3F5E2A9B10}' -Recurse -Force -ErrorAction SilentlyContinue; Remove-Item -Path '$COMMONPROGRAMDATA\AnyLeap\vcam' -Recurse -Force -ErrorAction SilentlyContinue"` SW_HIDE
  ; --- end SPEC-32 ---
!macroend
