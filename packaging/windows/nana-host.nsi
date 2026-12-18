Unicode True
RequestExecutionLevel admin

!include "MUI2.nsh"

!define APPNAME "Nana Host"
!define PUBLISHER "Nana Imut"
!ifndef VERSION
  !define VERSION "1.0.0"
!endif
!ifndef BUNDLE_DIR
  !define BUNDLE_DIR "..\..\dist\bundle"
!endif
!ifndef OUTFILE
  !define OUTFILE "NanaHost-Setup.exe"
!endif

Name "${APPNAME}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\NanaHost"
InstallDirRegKey HKLM "Software\NanaHost" "InstallDir"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APPNAME}"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\NanaHost.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Nana Host starten"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "German"

Section "Nana Host" SecMain
  SetOutPath "$INSTDIR"
  File "${BUNDLE_DIR}\NanaHost.exe"
  File "${BUNDLE_DIR}\nana-host.exe"
  File "${BUNDLE_DIR}\cloudflared.exe"
  File "${BUNDLE_DIR}\ffmpeg.exe"
  File "${BUNDLE_DIR}\ffprobe.exe"
  File /nonfatal "${BUNDLE_DIR}\LICENSE-ffmpeg.txt"

  CreateDirectory "C:\nanaimut"

  ExecWait 'powercfg /SETACVALUEINDEX SCHEME_CURRENT SUB_BUTTONS LIDACTION 0'
  ExecWait 'powercfg /SETACTIVE SCHEME_CURRENT'

  CreateShortcut "$DESKTOP\Nana Host.lnk" "$INSTDIR\NanaHost.exe"
  CreateDirectory "$SMPROGRAMS\Nana Host"
  CreateShortcut "$SMPROGRAMS\Nana Host\Nana Host.lnk" "$INSTDIR\NanaHost.exe"
  CreateShortcut "$SMPROGRAMS\Nana Host\Deinstallieren.lnk" "$INSTDIR\Uninstall.exe"

  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteRegStr HKLM "Software\NanaHost" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\NanaHost" "DisplayName" "${APPNAME}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\NanaHost" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\NanaHost" "Publisher" "${PUBLISHER}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\NanaHost" "UninstallString" "$INSTDIR\Uninstall.exe"
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\NanaHost" "NoModify" 1
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\NanaHost" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$DESKTOP\Nana Host.lnk"
  Delete "$SMPROGRAMS\Nana Host\Nana Host.lnk"
  Delete "$SMPROGRAMS\Nana Host\Deinstallieren.lnk"
  RMDir "$SMPROGRAMS\Nana Host"
  Delete "$INSTDIR\NanaHost.exe"
  Delete "$INSTDIR\nana-host.exe"
  Delete "$INSTDIR\cloudflared.exe"
  Delete "$INSTDIR\ffmpeg.exe"
  Delete "$INSTDIR\ffprobe.exe"
  Delete "$INSTDIR\LICENSE-ffmpeg.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\NanaHost"
  DeleteRegKey HKLM "Software\NanaHost"
SectionEnd
