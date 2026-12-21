Unicode true
RequestExecutionLevel user
!ifndef RUNEPAD_EXE
  !define RUNEPAD_EXE "..\..\target\release\runepad.exe"
!endif
Name "Runepad"
OutFile "..\..\dist\Runepad-Setup-x64.exe"
Icon "..\icons\icon.ico"
UninstallIcon "..\icons\icon.ico"
InstallDir "$LOCALAPPDATA\Programs\Runepad"
SetCompressor /SOLID lzma

!define CLASSES "Software\Classes"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Runepad.Native"
!define PROGID "Runepad.Native.Text"
!define APP "Software\Runepad.Native"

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
  DeleteRegValue HKCU "${CLASSES}\.${ext}\OpenWithProgids" "${PROGID}"
  DeleteRegKey /ifempty HKCU "${CLASSES}\.${ext}\OpenWithProgids"
  DeleteRegKey /ifempty HKCU "${CLASSES}\.${ext}"
!macroend

Section "Install"
  SetOutPath "$INSTDIR"
  File "/oname=runepad.exe" "${RUNEPAD_EXE}"
  File "..\..\LICENSE"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortCut "$SMPROGRAMS\Runepad Native.lnk" "$INSTDIR\runepad.exe"
  WriteRegStr HKCU "${KEY}" "DisplayName" "Runepad"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\runepad.exe"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${APP}\Capabilities" "ApplicationName" "Runepad"
  WriteRegStr HKCU "${APP}\Capabilities" "ApplicationDescription" "Lightweight desktop text editor"
  WriteRegStr HKCU "Software\RegisteredApplications" "Runepad.Native" "${APP}\Capabilities"
  WriteRegStr HKCU "${CLASSES}\${PROGID}" "" "Runepad Text File"
  WriteRegStr HKCU "${CLASSES}\${PROGID}\DefaultIcon" "" "$INSTDIR\runepad.exe,0"
  WriteRegStr HKCU "${CLASSES}\${PROGID}\shell\open\command" "" '"$INSTDIR\runepad.exe" "%1"'
  WriteRegStr HKCU "${CLASSES}\*\shell\Runepad.Native" "" "Open with Runepad"
  WriteRegStr HKCU "${CLASSES}\*\shell\Runepad.Native" "Icon" "$INSTDIR\runepad.exe,0"
  WriteRegStr HKCU "${CLASSES}\*\shell\Runepad.Native\command" "" '"$INSTDIR\runepad.exe" --open-with-runepad "%1"'
  !insertmacro Associations Register
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Section "Uninstall"
  !insertmacro Associations Unregister
  DeleteRegKey HKCU "${CLASSES}\*\shell\Runepad.Native"
  DeleteRegKey HKCU "${CLASSES}\${PROGID}"
  DeleteRegValue HKCU "Software\RegisteredApplications" "Runepad.Native"
  DeleteRegKey HKCU "${APP}"
  DeleteRegKey HKCU "${KEY}"
  Delete "$SMPROGRAMS\Runepad Native.lnk"
  Delete "$INSTDIR\runepad.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
