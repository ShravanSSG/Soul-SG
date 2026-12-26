; Soul-SG V1-11-R-SG — Tauri 2 NSIS Installer Hooks
; Applies exact two-line shortcut description and uninstall registry branding.

!define SOULSG_DESC_TEXT "SoulSG: By Shravan Ghogare$\r$\nAccess the adfree music"

!macro NSIS_HOOK_POSTINSTALL
  ; Ensure Start Menu & Desktop shortcuts carry the exact two-line description comment.
  IfFileExists "$SMPROGRAMS\Soul-SG\Soul-SG.lnk" 0 +2
    CreateShortCut "$SMPROGRAMS\Soul-SG\Soul-SG.lnk" "$INSTDIR\Soul-SG.exe" "" "$INSTDIR\Soul-SG.exe" 0 SW_SHOWNORMAL "" "${SOULSG_DESC_TEXT}"
  IfFileExists "$DESKTOP\Soul-SG.lnk" 0 +2
    CreateShortCut "$DESKTOP\Soul-SG.lnk" "$INSTDIR\Soul-SG.exe" "" "$INSTDIR\Soul-SG.exe" 0 SW_SHOWNORMAL "" "${SOULSG_DESC_TEXT}"

  ; Enrich HKCU Uninstall Comments metadata.
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Soul-SG" "Comments" "${SOULSG_DESC_TEXT}"
!macroend
