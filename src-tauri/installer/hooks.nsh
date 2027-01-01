; The app adds "Share with Orbstow" to Explorer itself, see src/share.rs.
; After the uninstall, because until then the user can still cancel it.
!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Classes\*\shell\Orbstow.Share"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\Orbstow.Share"
  ; The full right-click menu, if it was switched on in the app. An update keeps it.
  ${If} $UpdateMode <> 1
    ReadRegDWORD $0 HKCU "Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}" "Orbstow"
    ${If} $0 = 1
      DeleteRegKey HKCU "Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}"
    ${EndIf}
  ${EndIf}
!macroend
