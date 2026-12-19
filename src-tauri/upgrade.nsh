; NSIS looks up installations by product name. Reuse the old per-user
; location (including custom locations) on the first IonHamChat upgrade.
!define LEGACY_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\MercuryChat"
Var LegacyInstall

!macro NSIS_HOOK_PREINSTALL
  ReadRegStr $0 HKCU "${UNINSTKEY}" "InstallLocation"
  ReadRegStr $1 HKCU "${LEGACY_KEY}" "InstallLocation"
  ReadRegStr $2 HKCU "${LEGACY_KEY}" "MainBinaryName"
  ${If} $0 == ""
  ${AndIf} $1 != ""
  ${AndIf} $2 == "mercurychat.exe"
    ; Tauri stores InstallLocation in double quotes.
    StrCpy $3 $1 -1 1
    ${If} $1 == '"$3"'
    ${AndIf} ${FileExists} "$3\mercurychat.exe"
      StrCpy $LegacyInstall $3
      StrCpy $INSTDIR $3
      SetOutPath "$INSTDIR"
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Only retire the old entry after the replacement has been registered.
  ReadRegStr $0 HKCU "${UNINSTKEY}" "InstallLocation"
  ${If} $0 == '"$INSTDIR"'
  ${AndIf} $LegacyInstall == $INSTDIR
    !insertmacro IsShortcutTarget "$SMPROGRAMS\MercuryChat.lnk" "$INSTDIR\mercurychat.exe"
    Pop $1
    ${If} $1 == 1
      ${If} ${FileExists} "$SMPROGRAMS\IonHamChat.lnk"
        Delete "$SMPROGRAMS\MercuryChat.lnk"
      ${Else}
        Rename "$SMPROGRAMS\MercuryChat.lnk" "$SMPROGRAMS\IonHamChat.lnk"
      ${EndIf}
    ${EndIf}
    !insertmacro IsShortcutTarget "$DESKTOP\MercuryChat.lnk" "$INSTDIR\mercurychat.exe"
    Pop $1
    ${If} $1 == 1
      ${If} ${FileExists} "$DESKTOP\IonHamChat.lnk"
        Delete "$DESKTOP\MercuryChat.lnk"
      ${Else}
        Rename "$DESKTOP\MercuryChat.lnk" "$DESKTOP\IonHamChat.lnk"
      ${EndIf}
    ${EndIf}
    DeleteRegKey HKCU "${LEGACY_KEY}"
  ${EndIf}
!macroend
