Unicode true
ManifestDPIAware true
RequestExecutionLevel user
AllowSkipFiles off
!include MUI2.nsh
!include FileFunc.nsh
!include WordFunc.nsh
!include Win\COM.nsh
!include x64.nsh
!ifndef RUNEPAD_EXE
  !define RUNEPAD_EXE "..\..\target\release\runepad.exe"
!endif
!ifndef RUNEPAD_VERSION
  !getdllversion "${RUNEPAD_EXE}" VER_
  !define RUNEPAD_VERSION "${VER_1}.${VER_2}.${VER_3}"
!endif
!ifndef RUNEPAD_OUT
  !define RUNEPAD_OUT "..\..\dist\Runepad-${RUNEPAD_VERSION}-windows-x64-setup.exe"
!endif
Name "Runepad"
OutFile "${RUNEPAD_OUT}"
VIProductVersion "${RUNEPAD_VERSION}.0"
VIAddVersionKey "ProductName" "Runepad"
VIAddVersionKey "FileDescription" "Runepad Setup"
VIAddVersionKey "FileVersion" "${RUNEPAD_VERSION}"
VIAddVersionKey "ProductVersion" "${RUNEPAD_VERSION}"
VIAddVersionKey "LegalCopyright" "zyqzyq"
!define MUI_ICON "..\icons\icon.ico"
!define MUI_UNICON "..\icons\icon.ico"
InstallDir "$LOCALAPPDATA\Programs\Runepad"
SetCompressor /SOLID lzma

!define CLASSES "Software\Classes"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Runepad"
!define PROGID "Runepad Text File"
!define APP "Software\zyqzyq\Runepad"
!define MSI_UPGRADE_CODE "{27C94636-C55D-52CA-AE3C-5DAA45D60DA1}"

!include /CHARSET=UTF8 "installer-pages.nsh"

!macro Associations action
  !insertmacro ${action} txt
  !insertmacro ${action} log
  !insertmacro ${action} md
  !insertmacro ${action} markdown
  !insertmacro ${action} json
  !insertmacro ${action} jsonc
  !insertmacro ${action} js
  !insertmacro ${action} jsx
  !insertmacro ${action} ts
  !insertmacro ${action} tsx
  !insertmacro ${action} css
  !insertmacro ${action} html
  !insertmacro ${action} htm
  !insertmacro ${action} xml
  !insertmacro ${action} yaml
  !insertmacro ${action} yml
  !insertmacro ${action} toml
  !insertmacro ${action} ini
  !insertmacro ${action} cfg
  !insertmacro ${action} conf
  !insertmacro ${action} rs
  !insertmacro ${action} py
  !insertmacro ${action} java
  !insertmacro ${action} c
  !insertmacro ${action} cpp
  !insertmacro ${action} h
  !insertmacro ${action} hpp
  !insertmacro ${action} cs
  !insertmacro ${action} go
  !insertmacro ${action} sh
  !insertmacro ${action} bat
  !insertmacro ${action} cmd
  !insertmacro ${action} ps1
  !insertmacro ${action} sql
  !insertmacro ${action} csv
  !insertmacro ${action} tsv
!macroend

!macro Register ext
  WriteRegStr HKCU "${CLASSES}\.${ext}\OpenWithProgids" "${PROGID}" ""
  WriteRegStr HKCU "${APP}\Capabilities\FileAssociations" ".${ext}" "${PROGID}"
!macroend
!macro Unregister ext
  ; The Tauri installer saved a previous handler when setting its default.
  ; Restore it only while that default still belongs to Runepad.
  ReadRegStr $0 HKCU "${CLASSES}\.${ext}" ""
  StrCmp $0 "${PROGID}" 0 done_${ext}
  ReadRegStr $1 HKCU "${CLASSES}\.${ext}" "${PROGID}_backup"
  StrCmp $1 "" clear_${ext}
  StrCmp $1 "${PROGID}" clear_${ext}
  WriteRegStr HKCU "${CLASSES}\.${ext}" "" "$1"
  Goto done_${ext}
  clear_${ext}:
    DeleteRegValue HKCU "${CLASSES}\.${ext}" ""
  done_${ext}:
  DeleteRegValue HKCU "${CLASSES}\.${ext}" "${PROGID}_backup"
  DeleteRegValue HKCU "${CLASSES}\.${ext}\OpenWithProgids" "${PROGID}"
  DeleteRegKey /ifempty HKCU "${CLASSES}\.${ext}\OpenWithProgids"
  DeleteRegKey /ifempty HKCU "${CLASSES}\.${ext}"
!macroend

; Only remove links pointing at this installation, including Tauri-era links.
!macro RemoveLink link
  ${If} ${FileExists} "${link}"
    !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
    ${If} $0 P<> 0
      ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
      ${If} $1 P<> 0
        ${IPersistFile::Load} $1 '("${link}", ${STGM_READ}).r2'
        ${If} $2 = 0
          ${IShellLink::GetPath} $0 '(.r3, ${NSIS_MAX_STRLEN}, 0, 4).r2'
          ${If} $2 = 0
          ${AndIf} $3 == "$INSTDIR\runepad.exe"
            Delete "${link}"
          ${EndIf}
        ${EndIf}
        ${IUnknown::Release} $1 ""
      ${EndIf}
      ${IUnknown::Release} $0 ""
    ${EndIf}
  ${EndIf}
!macroend

!macro RemoveRunepad
  !insertmacro RequireClosed
  SetOutPath "$TEMP"
  ClearErrors
  Delete "$INSTDIR\runepad.exe"
  ${If} ${Errors}
    SetErrorLevel 5
    Abort "$(FileBusy)"
  ${EndIf}
  !insertmacro Associations Unregister
  DeleteRegKey HKCU "${CLASSES}\*\shell\Runepad"
  DeleteRegKey HKCU "${CLASSES}\${PROGID}"
  DeleteRegValue HKCU "Software\RegisteredApplications" "Runepad"
  DeleteRegKey HKCU "${APP}\Capabilities"
  DeleteRegValue HKCU "${APP}" ""
  DeleteRegKey /ifempty HKCU "${APP}"
  DeleteRegKey HKCU "${KEY}"
  !insertmacro RemoveLink "$SMPROGRAMS\Runepad.lnk"
  !insertmacro RemoveLink "$DESKTOP\Runepad.lnk"
  Delete "$INSTDIR\Runepad-LICENSE.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

Section "Install"
  ${If} $Passive == 1
    SetAutoClose true
  ${EndIf}
  ${If} $Remove == 1
    !insertmacro RemoveRunepad
    Goto finish
  ${EndIf}
  ; Recheck after the wizard. Keep removal available on mixed installations.
  Call RequireNoMsi
  ${If} $InstalledVersion == ""
    ; A new destination must not overwrite unrelated files or an uninstaller.
    ${If} ${FileExists} "$INSTDIR\runepad.exe"
    ${OrIf} ${FileExists} "$INSTDIR\Uninstall.exe"
    ${OrIf} ${FileExists} "$INSTDIR\Runepad-LICENSE.txt"
      !insertmacro FailSetup "$(Occupied)"
    ${EndIf}
  ${Else}
    !insertmacro RequireClosed
  ${EndIf}
  SetOutPath "$INSTDIR"
  File "/oname=runepad.exe" "${RUNEPAD_EXE}"
  File "/oname=Runepad-LICENSE.txt" "..\..\LICENSE"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  ${If} $NoShortcuts != 1
  ${AndIfNot} ${FileExists} "$SMPROGRAMS\Runepad.lnk"
    CreateShortCut "$SMPROGRAMS\Runepad.lnk" "$INSTDIR\runepad.exe"
  ${EndIf}
  ${If} $Passive == 1
  ${OrIf} ${Silent}
    Call CreateDesktopLink
  ${EndIf}
  WriteRegStr HKCU "${APP}" "" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "DisplayName" "Runepad"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${RUNEPAD_VERSION}"
  WriteRegStr HKCU "${KEY}" "Publisher" "zyqzyq"
  WriteRegStr HKCU "${KEY}" "MainBinaryName" "runepad.exe"
  WriteRegStr HKCU "${KEY}" "InstallLocation" '"$INSTDIR"'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\runepad.exe"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${APP}\Capabilities" "ApplicationName" "Runepad"
  WriteRegStr HKCU "${APP}\Capabilities" "ApplicationDescription" "Lightweight desktop text editor"
  WriteRegStr HKCU "Software\RegisteredApplications" "Runepad" "${APP}\Capabilities"
  WriteRegStr HKCU "${CLASSES}\${PROGID}" "" "Runepad Text File"
  WriteRegStr HKCU "${CLASSES}\${PROGID}\DefaultIcon" "" "$INSTDIR\runepad.exe,0"
  WriteRegStr HKCU "${CLASSES}\${PROGID}\shell\open\command" "" '"$INSTDIR\runepad.exe" "%1"'
  WriteRegStr HKCU "${CLASSES}\*\shell\Runepad" "" "Open with Runepad"
  WriteRegStr HKCU "${CLASSES}\*\shell\Runepad" "Icon" "$INSTDIR\runepad.exe,0"
  WriteRegStr HKCU "${CLASSES}\*\shell\Runepad\command" "" '"$INSTDIR\runepad.exe" --open-with-runepad "%1"'
  !insertmacro Associations Register
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  finish:
SectionEnd

Section "Uninstall"
  ${If} $Passive == 1
    SetAutoClose true
  ${EndIf}
  !insertmacro RemoveRunepad
SectionEnd
