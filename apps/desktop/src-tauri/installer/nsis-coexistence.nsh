; KHEMNORA installer coexistence guard.
;
; The MSI and the NSIS package have separate Windows Installer identities.
; Installing NSIS over an existing MSI would create two uninstall records and
; replace the executable of the MSI installation, so this guard refuses.
;
; Two entry points are needed because NSIS skips pages in silent mode:
;   .onGUIInit                    - interactive installer, before any page
;   NSIS_HOOK_PREINSTALL          - silent/passive/update installers
;
; Failure code: KHE-CONFLICT-002. Exit code: 1603 (ERROR_INSTALL_FAILURE).
; The MSI installation is never uninstalled or migrated automatically, and no
; file, registry value or vault path is modified by this guard.

!include LogicLib.nsh

Var MsiUninstallKey
Var MsiDisplayVersion
Var MsiScanIndex
Var MsiScanKey

; Look for a Windows Installer (MSI) registration of this product in one
; registry root. EnumRegKey needs a literal root key, so the root is a macro
; parameter and the registry view is selected by the caller.
!macro ScanMsiRoot ROOT
  StrCpy $MsiScanIndex 0
  ${Do}
    EnumRegKey $MsiScanKey ${ROOT} "Software\Microsoft\Windows\CurrentVersion\Uninstall" $MsiScanIndex
    ${If} $MsiScanKey == ""
      ${ExitDo}
    ${EndIf}
    IntOp $MsiScanIndex $MsiScanIndex + 1

    StrCpy $0 "Software\Microsoft\Windows\CurrentVersion\Uninstall\$MsiScanKey"
    ReadRegDWORD $1 ${ROOT} "$0" "WindowsInstaller"
    ${If} $1 == 1
      ReadRegStr $2 ${ROOT} "$0" "DisplayName"
      StrCpy $3 $2 8
      ${StrCase} $3 $3 "U"
      ${If} $3 == "KHEMNORA"
        StrCpy $MsiUninstallKey "${ROOT}:$0"
        ReadRegStr $MsiDisplayVersion ${ROOT} "$0" "DisplayVersion"
        ${ExitDo}
      ${EndIf}
    ${EndIf}
  ${Loop}
!macroend

; Sets $MsiUninstallKey to the MSI uninstall key, or to an empty string.
Function FindMsiInstall
  StrCpy $MsiUninstallKey ""
  StrCpy $MsiDisplayVersion ""

  ${If} ${RunningX64}
    SetRegView 64
  ${EndIf}
  !insertmacro ScanMsiRoot HKLM
  ${If} $MsiUninstallKey == ""
    !insertmacro ScanMsiRoot HKCU
  ${EndIf}

  ${If} ${RunningX64}
    ${AndIf} $MsiUninstallKey == ""
    SetRegView 32
    !insertmacro ScanMsiRoot HKLM
    ${If} $MsiUninstallKey == ""
      !insertmacro ScanMsiRoot HKCU
    ${EndIf}
    SetRegView 64
  ${EndIf}
FunctionEnd

Function WriteMsiConflict
  StrCpy $0 "KHE-CONFLICT-002: KHEMNORA is already installed by Windows Installer (MSI), version $MsiDisplayVersion. Uninstall it first - your vault is preserved - then run this installer."
FunctionEnd

Function CheckMsiConflictGui
  Call FindMsiInstall
  ${If} $MsiUninstallKey != ""
    Call WriteMsiConflict
    MessageBox MB_ICONSTOP|MB_OK "$0"
    SetErrorLevel 1603
    Abort
  ${EndIf}
FunctionEnd

; MUI owns .onGUIInit; this define makes it call the guard before the first
; page is shown. It is read when MUI_LANGUAGE is inserted, after this include.
!define MUI_CUSTOMFUNCTION_GUIINIT CheckMsiConflictGui

!macro NSIS_HOOK_PREINSTALL
  Call FindMsiInstall
  ${If} $MsiUninstallKey != ""
    Call WriteMsiConflict
    DetailPrint "$0"
    ; Silent installers have no console; leave a diagnostic for the operator.
    FileOpen $1 "$TEMP\KHEMNORA-installer-conflict.log" w
    FileWrite $1 "$0$\r$\n"
    FileWrite $1 "MSI key: $MsiUninstallKey$\r$\n"
    FileClose $1
    SetErrorLevel 1603
    Quit
  ${EndIf}
!macroend
