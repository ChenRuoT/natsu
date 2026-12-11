Unicode True
!include "MUI2.nsh"
!include "FileFunc.nsh"
; ADR-2: the native app takes over the desktop (Tauri) app's install. It uses
; the same folder ($LOCALAPPDATA\Natsu), registry keys, Start menu and desktop
; shortcuts, and replaces the Tauri executable. App data (%APPDATA% and
; %LOCALAPPDATA%\com.chenruot.natsu, including the WebView2 profile the app
; imports preferences from on first start) is never touched, here or when
; uninstalling.
Name "Natsu"
OutFile "@OUTFILE@"
InstallDir "$LOCALAPPDATA\Natsu"
; The Tauri installer records its folder here too (Software\<publisher>\<product>).
InstallDirRegKey HKCU "Software\chenruot\Natsu" ""
RequestExecutionLevel user
SetCompressor /SOLID lzma
VIProductVersion "@WINDOWS_VERSION@"
VIAddVersionKey "ProductName" "Natsu"
VIAddVersionKey "FileDescription" "Natsu installer"
VIAddVersionKey "FileVersion" "@VERSION@"
VIAddVersionKey "ProductVersion" "@VERSION@"
VIAddVersionKey "LegalCopyright" "Copyright (c) 2026 Nick; Copyright (c) 2026 ChenRuoT"
!define MUI_ICON "@ICON@"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Natsu"
!define PRODUCT_KEY "Software\chenruot\Natsu"
!define AUMID "com.chenruot.natsu"
; tauri-plugin-single-instance holds this mutex while the Tauri app runs.
!define TAURI_MUTEX "com.chenruot.natsu-sim"
!define TASKBAR_PINS "$APPDATA\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"
; The native preview before the takeover.
!define PREVIEW_KEY "Software\Natsu Native"
!define PREVIEW_UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\NatsuNative"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
Var UpdatePID
Var HadPrevious
Var HadTauri
Function .onInit
  ${GetParameters} $R0
  ${GetOptions} $R0 "/UPDATEPID=" $UpdatePID
  StrCmp $UpdatePID "" ready
  System::Call 'kernel32::OpenProcess(i 0x00100000, i 0, i $UpdatePID) p .r1'
  StrCmp $1 0 ready
  System::Call 'kernel32::WaitForSingleObject(p r1, i 120000) i .r2'
  System::Call 'kernel32::CloseHandle(p r1)'
  StrCmp $2 0 ready
  Abort "Natsu did not close. Please try updating again."
  ready:
FunctionEnd
; Waits for the user to quit the Tauri app: its files cannot be replaced while
; it runs, and both apps must never open natsu.db together.
Function WaitForTauri
  check:
  System::Call 'kernel32::OpenMutexW(i 0x00100000, i 0, w "${TAURI_MUTEX}") p .r1 ?e'
  Pop $2
  StrCmp $1 0 0 running
  ; A Tauri app running as administrator refuses this unelevated installer
  ; (ERROR_ACCESS_DENIED), but it is running all the same.
  StrCmp $2 5 prompt closed
  running:
  System::Call 'kernel32::CloseHandle(p r1)'
  prompt:
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "The previous version of Natsu is running. Quit it, then choose Retry." /SD IDCANCEL IDRETRY check
  Abort "The previous version of Natsu is still running."
  closed:
FunctionEnd
; Sets the Tauri app's executable aside; RestoreTauriProgram puts it back if
; the install fails, and FinishTauriRemoval deletes it once natsu-gpui.exe is
; in place. Its data stays for the native app.
Function SetTauriProgramAside
  StrCpy $HadTauri 0
  IfFileExists "$INSTDIR\Natsu.exe" 0 done
  Delete "$INSTDIR\Natsu.previous.exe"
  ClearErrors
  Rename "$INSTDIR\Natsu.exe" "$INSTDIR\Natsu.previous.exe"
  IfErrors 0 aside
  MessageBox MB_ICONSTOP "The previous version of Natsu could not be replaced. Quit it and try again." /SD IDOK
  Abort
  aside:
  StrCpy $HadTauri 1
  done:
FunctionEnd
Function RestoreTauriProgram
  StrCmp $HadTauri 1 0 done
  Rename "$INSTDIR\Natsu.previous.exe" "$INSTDIR\Natsu.exe"
  done:
FunctionEnd
Function FinishTauriRemoval
  StrCmp $HadTauri 1 0 done
  Delete "$INSTDIR\Natsu.previous.exe"
  ; Tauri's uninstaller; WriteUninstaller then writes Uninstall.exe.
  Delete "$INSTDIR\uninstall.exe"
  done:
FunctionEnd
; Removes the native preview's separate install, shortcuts and registry keys.
Function RemovePreview
  ReadRegStr $0 HKCU "${PREVIEW_KEY}" "InstallDir"
  StrCmp $0 "" keys
  StrCmp $0 $INSTDIR keys
  Delete "$0\natsu-gpui.exe"
  Delete "$0\natsu-gpui.previous.exe"
  Delete "$0\native-install.json"
  Delete "$0\Uninstall.exe"
  RMDir /r "$0\licenses"
  RMDir "$0"
  keys:
  Delete "$SMPROGRAMS\Natsu Native.lnk"
  Delete "$DESKTOP\Natsu Native.lnk"
  DeleteRegKey HKCU "${PREVIEW_KEY}"
  DeleteRegKey HKCU "${PREVIEW_UNINSTALL_KEY}"
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\com.chenruot.natsu.gpui"
FunctionEnd
Section "Natsu"
  Call WaitForTauri
  SetOutPath "$INSTDIR"
  Call SetTauriProgramAside
  ClearErrors
  File /oname=natsu-gpui.next.exe "@STAGE@\natsu-gpui.exe"
  IfErrors install_failed
  StrCpy $HadPrevious 0
  IfFileExists "$INSTDIR\natsu-gpui.exe" 0 replace_binary
  Delete "$INSTDIR\natsu-gpui.previous.exe"
  ClearErrors
  Rename "$INSTDIR\natsu-gpui.exe" "$INSTDIR\natsu-gpui.previous.exe"
  IfErrors install_failed
  StrCpy $HadPrevious 1
  replace_binary:
  ClearErrors
  Rename "$INSTDIR\natsu-gpui.next.exe" "$INSTDIR\natsu-gpui.exe"
  IfErrors rollback_binary
  Call FinishTauriRemoval
  File "@STAGE@\native-install.json"
  File /r "@STAGE@\licenses"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  Call RemovePreview
  WriteRegStr HKCU "${PRODUCT_KEY}" "" "$INSTDIR"
  ; Start from an empty key: the Tauri installer's values point at its files.
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Natsu"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "@VERSION@"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" '"$INSTDIR\natsu-gpui.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "ChenRuoT"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ; Silent self-updates refresh existing shortcuts and never re-add one the
  ; user deleted; other installs (fresh, or over Tauri) create both.
  StrCmp $UpdatePID "" create_shortcuts
  IfFileExists "$SMPROGRAMS\Natsu.lnk" 0 +2
  CreateShortcut "$SMPROGRAMS\Natsu.lnk" "$INSTDIR\natsu-gpui.exe"
  IfFileExists "$DESKTOP\Natsu.lnk" 0 +2
  CreateShortcut "$DESKTOP\Natsu.lnk" "$INSTDIR\natsu-gpui.exe"
  Goto shortcuts_done
  create_shortcuts:
  CreateShortcut "$SMPROGRAMS\Natsu.lnk" "$INSTDIR\natsu-gpui.exe"
  CreateShortcut "$DESKTOP\Natsu.lnk" "$INSTDIR\natsu-gpui.exe"
  shortcuts_done:
  ; A taskbar pin of the Tauri app pointed at Natsu.exe; point it at this one.
  IfFileExists "${TASKBAR_PINS}\Natsu.lnk" 0 +2
  CreateShortcut "${TASKBAR_PINS}\Natsu.lnk" "$INSTDIR\natsu-gpui.exe"
  Delete "$INSTDIR\natsu-gpui.previous.exe"
  Goto install_done
  rollback_binary:
  StrCmp $HadPrevious 1 0 install_failed
  Rename "$INSTDIR\natsu-gpui.previous.exe" "$INSTDIR\natsu-gpui.exe"
  install_failed:
  Delete "$INSTDIR\natsu-gpui.next.exe"
  Call RestoreTauriProgram
  MessageBox MB_ICONSTOP "Natsu could not be updated. The previous version was retained. Close other Natsu processes and try again." /SD IDOK
  Abort
  install_done:
SectionEnd
Function .onInstFailed
  StrCmp $UpdatePID "" failed_done
  IfFileExists "$INSTDIR\natsu-gpui.exe" 0 failed_done
  Exec '"$INSTDIR\natsu-gpui.exe"'
  failed_done:
FunctionEnd
Function .onInstSuccess
  StrCmp $UpdatePID "" done
  Exec '"$INSTDIR\natsu-gpui.exe"'
  done:
FunctionEnd
Section "Uninstall"
  Delete "$SMPROGRAMS\Natsu.lnk"
  Delete "$DESKTOP\Natsu.lnk"
  Delete "$INSTDIR\natsu-gpui.exe"
  Delete "$INSTDIR\natsu-gpui.previous.exe"
  Delete "$INSTDIR\Natsu.previous.exe"
  Delete "$INSTDIR\native-install.json"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir /r "$INSTDIR\licenses"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${PRODUCT_KEY}"
  DeleteRegKey /ifempty HKCU "Software\chenruot"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\${AUMID}"
SectionEnd
