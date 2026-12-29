; Tauri deletes only bundled files and uses non-recursive RMDir on $INSTDIR.
; Keep data out of bundle.resources. Also prevent /DELETEAPPDATA from
; recursively removing an installation nested inside an app-data root.
!macro NSIS_HOOK_PREUNINSTALL
  IfFileExists "$INSTDIR\data\library\*.*" 0 +2
    StrCpy $DeleteAppDataCheckboxState 0
!macroend
