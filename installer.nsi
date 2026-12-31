; Installs Itur for the current user, without administrator rights.
; makensis /DEXE=path\to\itur.exe installer.nsi
Unicode true
!include MUI2.nsh
!include LogicLib.nsh
; The check on GitHub gives the version of Cargo.toml.
!ifndef VERSION
  !define VERSION "0.4.0"
!endif
!ifndef EXE
  !define EXE "target\release\itur.exe"
!endif
!ifndef OUT
  !define OUT "Itur-${VERSION}-Setup.exe"
!endif
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Itur"
!define WEBVIEW "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

Name "איתור"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\Itur"
InstallDirRegKey HKCU "${KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1037 "ProductName" "איתור"
VIAddVersionKey /LANG=1037 "FileDescription" "התקנת איתור"
VIAddVersionKey /LANG=1037 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1037 "LegalCopyright" ""

!define MUI_ICON "icon.ico"
!define MUI_UNICON "icon.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\Itur.exe"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Hebrew"

; An open window holds the program file. The user closes it, never the installer.
!macro FREE un
Function ${un}WaitClosed
  again:
  ${If} ${FileExists} "$INSTDIR\Itur.exe"
    ClearErrors
    FileOpen $0 "$INSTDIR\Itur.exe" a
    ${If} ${Errors}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "איתור פתוחה. יש לסגור את כל חלונותיה ולנסות שוב." /SD IDCANCEL IDRETRY again
      SetErrorLevel 2
      Quit
    ${EndIf}
    FileClose $0
  ${EndIf}
FunctionEnd
!macroend
!insertmacro FREE ""
!insertmacro FREE "un."

Section "איתור" Main
  SectionIn RO
  Call WaitClosed
  SetOutPath "$INSTDIR"
  File "/oname=Itur.exe" "${EXE}"
  SetOutPath "$INSTDIR\licenses"
  File "licenses\*.txt"
  SetOutPath "$INSTDIR"
  ; Tesseract, which reads the letters in scans.
  !ifdef OCR
    SetOutPath "$INSTDIR\ocr"
    File /r "${OCR}\*.*"
    SetOutPath "$INSTDIR"
  !endif
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\איתור.lnk" "$INSTDIR\Itur.exe"
  WriteRegStr HKCU "${KEY}" "DisplayName" "איתור"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\Itur.exe"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\${WEBVIEW}" "pv"
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\Microsoft\EdgeUpdate\Clients\${WEBVIEW}" "pv"
  ${EndIf}
  ${If} $0 == ""
  ${OrIf} $0 == "0.0.0.0"
    MessageBox MB_YESNO|MB_ICONINFORMATION "איתור צריכה את הרכיב Microsoft Edge WebView2 Runtime, והוא לא נמצא במחשב. לפתוח את דף ההורדה של Microsoft?" /SD IDNO IDNO skip
    ExecShell "open" "https://developer.microsoft.com/microsoft-edge/webview2/"
    skip:
  ${EndIf}
SectionEnd

Section /o "קיצור בשולחן העבודה" Desk
  CreateShortcut "$DESKTOP\איתור.lnk" "$INSTDIR\Itur.exe"
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${Main} "התוכנה. ההגדרות הקיימות אינן משתנות."
  !insertmacro MUI_DESCRIPTION_TEXT ${Desk} "סמל של איתור בשולחן העבודה."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; What was installed is removed, and the index with the copy of the texts.
Section "Uninstall"
  Call un.WaitClosed
  Delete "$INSTDIR\Itur.exe"
  RMDir /r "$INSTDIR\licenses"
  RMDir /r "$INSTDIR\ocr"
  Delete "$INSTDIR\Uninstall.exe"
  ; The index is made of the documents and can be made again. The choices of
  ; the user stay, in settings.json.
  RMDir /r "$LOCALAPPDATA\Itur\WebView"
  RMDir /r "$LOCALAPPDATA\Itur\index-1"
  RMDir /r "$LOCALAPPDATA\Itur\index-2"
  RMDir /r "$LOCALAPPDATA\Itur\ocr"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\איתור.lnk"
  Delete "$DESKTOP\איתור.lnk"
  DeleteRegKey HKCU "${KEY}"
SectionEnd
