; Soul-SG V1-11-R-SG — Genuine NSIS 3.13 Windows x64 Installer
; Developer / Publisher: Shravan Ghogare
; Platform: Windows Desktop ONLY (currentUser install mode, no admin required)

Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"

; ---- Application Identity & Branding ----
!define APP_NAME "Soul-SG"
!define APP_EXE "Soul-SG.exe"
!define APP_VERSION "1.11.0"
!define APP_EDITION "V1-11-R-SG"
!define APP_PUBLISHER "Shravan Ghogare"
!define APP_COPYRIGHT "© 2026 Shravan Ghogare"
!define APP_DESC_LINE1 "SoulSG: By Shravan Ghogare"
!define APP_DESC_LINE2 "Access the adfree music"
!define APP_DESC_MULTILINE "${APP_DESC_LINE1}$\r$\n${APP_DESC_LINE2}"
!define APP_DESC_SINGLE "${APP_DESC_LINE1} — ${APP_DESC_LINE2}"
!define APP_REG_KEY "Software\${APP_PUBLISHER}\${APP_NAME}"
!define APP_UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define WEBVIEW2_REG_KEY "SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!define WEBVIEW2_WOW_REG_KEY "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!define WEBVIEW2_BOOTSTRAPPER_URL "https://go.microsoft.com/fwlink/p/?LinkId=2124703"

!ifndef SOURCE_EXE
  !define SOURCE_EXE "G:\_RUST-SoulSG-PC_\.cargo-target-tauri\release\soul-sg.exe"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "G:\_RUST-SoulSG-PC_\release-v1-11-r-sg\installer\Soul-SG-V1-11-R-SG-x64-Setup.exe"
!endif
!ifndef ICON_FILE
  !define ICON_FILE "G:\_RUST-SoulSG-PC_\src-tauri\icons\icon.ico"
!endif

Name "${APP_NAME}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${APP_REG_KEY}" "InstallDir"
BrandingText "${APP_DESC_LINE1}"

; ---- PE Version Resource Metadata ----
VIProductVersion "1.11.0.0"
VIFileVersion "1.11.0.0"
VIAddVersionKey /LANG=1033 "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=1033 "FileDescription" "${APP_DESC_SINGLE}"
VIAddVersionKey /LANG=1033 "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey /LANG=1033 "LegalCopyright" "${APP_COPYRIGHT}"
VIAddVersionKey /LANG=1033 "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=1033 "FileVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=1033 "Comments" "${APP_DESC_MULTILINE}"

; ---- Modern UI 2 Configuration ----
!define MUI_ABORTWARNING
!define MUI_ICON "${ICON_FILE}"
!define MUI_UNICON "${ICON_FILE}"
!define MUI_WELCOMEPAGE_TITLE "Welcome to ${APP_NAME} (${APP_EDITION}) Setup"
!define MUI_WELCOMEPAGE_TEXT "${APP_DESC_LINE1}$\r$\n${APP_DESC_LINE2}$\r$\n$\r$\nThis wizard will install ${APP_NAME} ${APP_VERSION} (${APP_EDITION}) for your Windows user account (no administrator privileges required).$\r$\n$\r$\nClick Next to continue."
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${APP_NAME}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; ---- Functions ----
Function EnsureWebView2
  SetRegView 64
  ReadRegStr $0 HKLM "${WEBVIEW2_REG_KEY}" "pv"
  ${If} $0 != ""
    ${AndIf} $0 != "0.0.0.0"
    Return
  ${EndIf}
  ReadRegStr $0 HKLM "${WEBVIEW2_WOW_REG_KEY}" "pv"
  ${If} $0 != ""
    ${AndIf} $0 != "0.0.0.0"
    Return
  ${EndIf}
  ReadRegStr $0 HKCU "${WEBVIEW2_REG_KEY}" "pv"
  ${If} $0 != ""
    ${AndIf} $0 != "0.0.0.0"
    Return
  ${EndIf}

  DetailPrint "Microsoft Edge WebView2 Runtime not detected. Downloading Evergreen Bootstrapper..."
  StrCpy $1 "$TEMP\MicrosoftEdgeWebview2Setup.exe"
  NSISdl::download /TIMEOUT=60000 "${WEBVIEW2_BOOTSTRAPPER_URL}" "$1"
  Pop $2
  ${If} $2 == "success"
    DetailPrint "Installing Microsoft Edge WebView2 Runtime silently..."
    ExecWait '"$1" /silent /install' $3
    Delete "$1"
    DetailPrint "WebView2 Runtime bootstrapper finished (exit code: $3)."
  ${Else}
    DetailPrint "Warning: Could not download WebView2 Runtime ($2). Install it manually if Soul-SG fails to start."
  ${EndIf}
FunctionEnd

; ---- Install Sections ----
Section "${APP_NAME} (required)" SecMain
  SectionIn RO

  ; Ensure any previous running instance is closed cleanly before upgrade.
  DetailPrint "Checking for running ${APP_NAME} instances..."
  nsExec::ExecToStack 'taskkill /IM "${APP_EXE}" /F'
  Pop $0
  Pop $1

  SetOutPath "$INSTDIR"
  File "/oname=${APP_EXE}" "${SOURCE_EXE}"

  ; WebView2 Evergreen Runtime check / bootstrapper.
  Call EnsureWebView2

  ; Write uninstaller.
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Start Menu shortcut with exact two-line description.
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0 SW_SHOWNORMAL "" "${APP_DESC_MULTILINE}"

  ; Registry keys (current user only — no admin privileges required).
  WriteRegStr HKCU "${APP_REG_KEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${APP_REG_KEY}" "Edition" "${APP_EDITION}"
  WriteRegStr HKCU "${APP_REG_KEY}" "Version" "${APP_VERSION}"

  WriteRegStr HKCU "${APP_UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${APP_UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${APP_UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${APP_UNINST_KEY}" "Comments" "${APP_DESC_MULTILINE}"
  WriteRegStr HKCU "${APP_UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE},0"
  WriteRegStr HKCU "${APP_UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${APP_UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${APP_UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${APP_UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${APP_UNINST_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${APP_UNINST_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "Desktop Shortcut" SecDesktop
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0 SW_SHOWNORMAL "" "${APP_DESC_MULTILINE}"
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecMain} "${APP_DESC_MULTILINE}"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Create a Desktop shortcut for ${APP_NAME}."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ---- Uninstaller ----
Section "Uninstall"
  ; Never delete user data (%APPDATA%\com.soulsg.desktop.rust or %LOCALAPPDATA%\com.soulsg.desktop.rust\media).
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"
  Delete "$DESKTOP\${APP_NAME}.lnk"

  DeleteRegKey HKCU "${APP_UNINST_KEY}"
  DeleteRegKey HKCU "${APP_REG_KEY}"
SectionEnd
