; LightTracker's Windows installer: the desktop player, the command-line tool and the C library, each a component.
;
;   node scripts/windows-stage.ts <stage> [--player <tree>]
;   makensis -DSTAGE=<stage> [-DOUTFILE=<installer.exe>] [-DICON=<icon.ico>] packaging/windows/lighttracker.nsi
;
; The stage holds one tree per component, laid out as the installation is (bin, lib, include, share): cli\, library\,
; player\ when the desktop player was built (lighttracker-gtk.exe beside the GTK runtime, gathered in MSYS2 by the
; release workflow), and licenses\ with the notices the installer shows and installs. A component without its tree is
; left out of the installer.

Unicode true
!include MUI2.nsh
!include LogicLib.nsh
!include x64.nsh

!define APP "LightTracker"
!define VERSION "0.1.0"
!define PUBLISHER "Lehonti Ramos"
!define URL "https://github.com/Lehonti/LightTracker"
!define PROGID "LightTracker.Module"
!define PLAYER "lighttracker-gtk.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP}"
; A file only a LightTracker installation holds: the folder it marks is one the uninstaller may empty.
!define MARKER "share\licenses\lighttracker\LICENSE.txt"
!ifndef OUTFILE
  !define OUTFILE "lighttracker-${VERSION}-windows-x86_64-setup.exe"
!endif

Name "${APP} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${APP}"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
ManifestDPIAware true

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APP} ${VERSION} installer"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "LegalCopyright" "Copyright ${PUBLISHER}"

!define MUI_ABORTWARNING
!ifdef ICON
  !define MUI_ICON "${ICON}"
  !define MUI_UNICON "${ICON}"
!endif
!insertmacro MUI_PAGE_LICENSE "${STAGE}\NOTICE.txt"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; The extensions LightTracker reads, one per format (test/windows.test.ts holds them to READ_FORMATS).
!macro ForEachModuleExtension MACRO
  !insertmacro ${MACRO} "xm"
  !insertmacro ${MACRO} "s3m"
  !insertmacro ${MACRO} "mtm"
  !insertmacro ${MACRO} "stm"
  !insertmacro ${MACRO} "ult"
  !insertmacro ${MACRO} "669"
  !insertmacro ${MACRO} "far"
  !insertmacro ${MACRO} "it"
  !insertmacro ${MACRO} "mod"
!macroend

; Offered in each extension's "Open with", never taken as its default: Windows leaves that choice to the user.
!macro OfferPlayer EXT
  WriteRegStr HKLM "Software\Classes\.${EXT}\OpenWithProgids" "${PROGID}" ""
  WriteRegStr HKLM "Software\Classes\Applications\${PLAYER}\SupportedTypes" ".${EXT}" ""
!macroend
!macro WithdrawPlayer EXT
  DeleteRegValue HKLM "Software\Classes\.${EXT}\OpenWithProgids" "${PROGID}"
!macroend

; The uninstaller removes the folders it installed (bin, etc, include, lib, share), so the installation goes only into
; a folder that is new, empty, or an earlier LightTracker's: $DirOk is 1 for such a folder, else 0.
Var DirOk
Function CheckDir
  StrCpy $DirOk 1
  IfFileExists "$INSTDIR\${MARKER}" checked
  FindFirst $0 $1 "$INSTDIR\*"
  ${DoWhile} $1 != ""
    ${If} $1 != "."
    ${AndIf} $1 != ".."
      StrCpy $DirOk 0
      ${ExitDo}
    ${EndIf}
    FindNext $0 $1
  ${Loop}
  FindClose $0
  checked:
FunctionEnd

; Per machine: the 64-bit registry, Program Files, and every user's Start menu. The folder of an earlier installation
; is read here, in the 64-bit registry it was written to, unless /D= named one; a silent install, which shows no
; directory page, checks its folder here too.
Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "${APP} runs on 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
  SetShellVarContext all
  ${If} $INSTDIR == "$PROGRAMFILES64\${APP}"
    ReadRegStr $0 HKLM "${UNINSTALL_KEY}" "InstallLocation"
    ${If} $0 != ""
      StrCpy $INSTDIR $0
    ${EndIf}
  ${EndIf}
  ${If} ${Silent}
    Call CheckDir
    ${If} $DirOk != 1
      SetErrorLevel 2
      Quit
    ${EndIf}
  ${EndIf}
FunctionEnd

Function .onVerifyInstDir
  Call CheckDir
  ${If} $DirOk != 1
    Abort
  ${EndIf}
FunctionEnd

Function un.onInit
  SetRegView 64
  SetShellVarContext all
FunctionEnd

Section "-Licenses and uninstaller"
  SetOutPath "$INSTDIR\share\licenses\lighttracker"
  File /r "${STAGE}\licenses\*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "${APP}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "URLInfoAbout" "${URL}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

!if /FileExists "${STAGE}\player\bin\${PLAYER}"
Section "Desktop player" SecPlayer
  SetOutPath "$INSTDIR"
  File /r "${STAGE}\player\*"
  CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\bin\${PLAYER}"
  WriteRegStr HKLM "Software\Classes\${PROGID}" "" "Tracker module"
  WriteRegStr HKLM "Software\Classes\${PROGID}\DefaultIcon" "" "$INSTDIR\bin\${PLAYER},0"
  WriteRegStr HKLM "Software\Classes\${PROGID}\shell\open\command" "" '"$INSTDIR\bin\${PLAYER}" "%1"'
  WriteRegStr HKLM "Software\Classes\Applications\${PLAYER}\shell\open\command" "" '"$INSTDIR\bin\${PLAYER}" "%1"'
  !insertmacro ForEachModuleExtension OfferPlayer
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\bin\${PLAYER},0"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
!endif

Section "Command-line tool" SecCli
  SetOutPath "$INSTDIR"
  File /r "${STAGE}\cli\*"
  ; A prompt with the tool on its PATH: the installer leaves the system's PATH as it is.
  CreateShortcut "$SMPROGRAMS\${APP} command prompt.lnk" "$SYSDIR\cmd.exe" '/k "set "PATH=$INSTDIR\bin;%PATH%" && lighttracker --help"'
SectionEnd

Section /o "C library" SecLibrary
  SetOutPath "$INSTDIR"
  File /r "${STAGE}\library\*"
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !ifdef SecPlayer
    !insertmacro MUI_DESCRIPTION_TEXT ${SecPlayer} "The desktop player, offered in the Open with list of tracker modules."
  !endif
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCli} "lighttracker.exe, which plays, renders and inspects modules, with a Start menu prompt that finds it."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecLibrary} "lighttracker_c.dll with its import and static libraries and lighttracker.h, for programs written in C."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  !insertmacro ForEachModuleExtension WithdrawPlayer
  DeleteRegKey HKLM "Software\Classes\${PROGID}"
  DeleteRegKey HKLM "Software\Classes\Applications\${PLAYER}"
  Delete "$SMPROGRAMS\${APP}.lnk"
  Delete "$SMPROGRAMS\${APP} command prompt.lnk"
  ; Only a folder LightTracker's own files mark loses its folders.
  ${If} ${FileExists} "$INSTDIR\${MARKER}"
    RMDir /r "$INSTDIR\bin"
    RMDir /r "$INSTDIR\etc"
    RMDir /r "$INSTDIR\include"
    RMDir /r "$INSTDIR\lib"
    RMDir /r "$INSTDIR\share"
  ${EndIf}
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${UNINSTALL_KEY}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
