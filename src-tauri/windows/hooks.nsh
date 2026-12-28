!macro GLASSWING_REMOVE_EXPLORER_ENTRY KEY
  ReadRegStr $0 HKCU "${KEY}\command" ""
  ${If} $0 == '"$INSTDIR\${MAINBINARYNAME}.exe" "--upload=%1"'
    DeleteRegKey HKCU "${KEY}"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    !insertmacro GLASSWING_REMOVE_EXPLORER_ENTRY "Software\Classes\*\shell\GlasswingUpload"
    !insertmacro GLASSWING_REMOVE_EXPLORER_ENTRY "Software\Classes\Directory\shell\GlasswingUpload"
  ${EndIf}
!macroend
