; The app adds "Share with Orbstow" to Explorer itself, see src/share.rs.
!macro NSIS_HOOK_PREUNINSTALL
  DeleteRegKey HKCU "Software\Classes\*\shell\Orbstow.Share"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\Orbstow.Share"
!macroend
