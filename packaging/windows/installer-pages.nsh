; Stock NSIS 3. Keep upgrades in place so one uninstall entry owns one directory.
Var Passive
Var NoShortcuts
Var Update
Var InstalledVersion
Var Remove
Var RemoveRadio

Page custom Maintenance MaintenanceLeave
!define MUI_PAGE_CUSTOMFUNCTION_PRE ChooseDirectory
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_PAGE_CUSTOMFUNCTION_PRE BeforeFinish
!define MUI_PAGE_CUSTOMFUNCTION_SHOW FinishOptions
!define MUI_FINISHPAGE_RUN "$INSTDIR\runepad.exe"
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(DesktopLink)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION CreateDesktopLink
!insertmacro MUI_PAGE_FINISH
!define MUI_PAGE_CUSTOMFUNCTION_PRE un.Confirm
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

LangString DesktopLink ${LANG_ENGLISH} "Create a desktop shortcut"
LangString DesktopLink ${LANG_SIMPCHINESE} "创建桌面快捷方式"
LangString MaintenanceTitle ${LANG_ENGLISH} "Runepad $InstalledVersion is installed"
LangString MaintenanceTitle ${LANG_SIMPCHINESE} "已安装 Runepad $InstalledVersion"
LangString MaintenanceNote ${LANG_ENGLISH} "Your drafts and settings will be kept."
LangString MaintenanceNote ${LANG_SIMPCHINESE} "以下操作均保留草稿和设置。"
LangString RepairApp ${LANG_ENGLISH} "Update or reinstall Runepad ${RUNEPAD_VERSION}"
LangString RepairApp ${LANG_SIMPCHINESE} "更新或重新安装 Runepad ${RUNEPAD_VERSION}"
LangString RemoveApp ${LANG_ENGLISH} "Remove Runepad from this computer"
LangString RemoveApp ${LANG_SIMPCHINESE} "从此电脑卸载 Runepad"
LangString Occupied ${LANG_ENGLISH} "This folder already contains another installation. Choose a different folder."
LangString Occupied ${LANG_SIMPCHINESE} "目标目录已有其他安装文件，请选择另一个目录。"
LangString FileBusy ${LANG_ENGLISH} "Close Runepad and check write access before retrying."
LangString FileBusy ${LANG_SIMPCHINESE} "请退出 Runepad 并检查写入权限后重试。"
LangString Newer ${LANG_ENGLISH} "A newer version of Runepad is installed."
LangString Newer ${LANG_SIMPCHINESE} "已安装更高版本的 Runepad。"
LangString IncorrectInstall ${LANG_ENGLISH} "Use the Runepad uninstaller registered in Windows Settings."
LangString IncorrectInstall ${LANG_SIMPCHINESE} "请通过 Windows 设置中注册的 Runepad 卸载程序操作。"
LangString UnsupportedSystem ${LANG_ENGLISH} "Runepad x64 requires 64-bit Windows."
LangString UnsupportedSystem ${LANG_SIMPCHINESE} "Runepad x64 需要 64 位 Windows。"
LangString MsiPresent ${LANG_ENGLISH} "Windows Installer already manages Runepad. Use the MSI to upgrade. To switch installers, back up your drafts, close Runepad and uninstall the MSI in Windows Settings first."
LangString MsiPresent ${LANG_SIMPCHINESE} "检测到 Runepad 的 MSI 安装。请使用 MSI 升级。如需改用此安装包，请先备份草稿、退出 Runepad，并在 Windows 设置中卸载 MSI 版。"
LangString MsiCheckFailed ${LANG_ENGLISH} "Unable to check for an existing Runepad MSI. Check Windows Installer and retry."
LangString MsiCheckFailed ${LANG_SIMPCHINESE} "无法确认是否已安装 Runepad 的 MSI 版。请检查 Windows Installer 后重试。"

!macro FailSetup message
  ${IfNot} ${Silent}
  ${AndIf} $Passive != 1
    MessageBox MB_OK|MB_ICONSTOP "${message}"
  ${EndIf}
  SetErrorLevel 1
  Quit
!macroend

Function RequireNoMsi
  ; The x64 MSI uses a new ProductCode per build. Only ERROR_NO_MORE_ITEMS
  ; rules out a registered product in the v0.6.4 UpgradeCode family.
  StrCpy $0 ""
  System::Call 'msi::MsiEnumRelatedProductsW(w "${MSI_UPGRADE_CODE}", i 0, i 0, w .r1) i.r0'
  ${If} $0 == 0
    !insertmacro FailSetup "$(MsiPresent)"
  ${ElseIf} $0 != 259
    !insertmacro FailSetup "$(MsiCheckFailed)"
  ${EndIf}
FunctionEnd

; Request exclusive write access without changing any bytes. Never terminate
; the editor to unlock the file, even in silent or passive mode.
!macro RequireClosed
  ${If} ${FileExists} "$INSTDIR\runepad.exe"
    ${Do}
      System::Call 'kernel32::CreateFileW(w "$INSTDIR\runepad.exe", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r0'
      ${If} $0 P<> -1
        System::Call 'kernel32::CloseHandle(p r0)'
        ${ExitDo}
      ${EndIf}
      ${IfNot} ${Silent}
      ${AndIf} $Passive != 1
        MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(FileBusy)" IDCANCEL +2
        ${Continue}
      ${EndIf}
      SetErrorLevel 32
      Quit
    ${Loop}
  ${EndIf}
!macroend

!macro CommonInit
  SetRegView 64
  ${GetParameters} $R9
  ${GetOptions} $R9 "/P" $0
  ${IfNot} ${Errors}
    StrCpy $Passive 1
  ${EndIf}
!macroend

Function .onInit
  !insertmacro CommonInit
  ${IfNot} ${RunningX64}
    !insertmacro FailSetup "$(UnsupportedSystem)"
  ${EndIf}
  ${GetOptions} $R9 "/NS" $0
  ${IfNot} ${Errors}
    StrCpy $NoShortcuts 1
  ${EndIf}
  ${GetOptions} $R9 "/UPDATE" $0
  ${IfNot} ${Errors}
    StrCpy $Update 1
    StrCpy $NoShortcuts 1
  ${EndIf}
  ReadRegStr $0 HKCU "${KEY}" "Publisher"
  StrCmp $0 "zyqzyq" 0 done
  ReadRegStr $0 HKCU "${APP}" ""
  StrCmp $0 "" done
  IfFileExists "$0\runepad.exe" 0 done
  IfFileExists "$0\uninstall.exe" 0 done
  StrCpy $INSTDIR $0
  ReadRegStr $InstalledVersion HKCU "${KEY}" "DisplayVersion"
  ${VersionCompare} "$InstalledVersion" "${RUNEPAD_VERSION}" $0
  ${If} $0 == 1
    !insertmacro FailSetup "$(Newer)"
  ${EndIf}
  done:
  ${If} $InstalledVersion == ""
    Call RequireNoMsi
  ${EndIf}
FunctionEnd

Function Maintenance
  ${If} $InstalledVersion == ""
  ${OrIf} $Passive == 1
  ${OrIf} $Update == 1
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "$(MaintenanceTitle)" "$(MaintenanceNote)"
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 0 100% 32u "$INSTDIR"
  Pop $0
  ${NSD_CreateRadioButton} 0 38u 100% 16u "$(RepairApp)"
  Pop $0
  ${NSD_Check} $0
  ${NSD_CreateRadioButton} 0 60u 100% 16u "$(RemoveApp)"
  Pop $RemoveRadio
  nsDialogs::Show
FunctionEnd

Function MaintenanceLeave
  ${NSD_GetState} $RemoveRadio $Remove
FunctionEnd

Function ChooseDirectory
  ${If} $Passive == 1
  ${OrIf} $InstalledVersion != ""
    Abort
  ${EndIf}
FunctionEnd

Function BeforeFinish
  ${If} $Passive == 1
  ${OrIf} $Remove == 1
    Abort
  ${EndIf}
FunctionEnd

Function FinishOptions
  ; The normal editor must not inherit an explicitly elevated setup token.
  System::Call 'shell32::IsUserAnAdmin() i.r0'
  ${If} $0 != 0
    ${NSD_Uncheck} $mui.FinishPage.Run
    ShowWindow $mui.FinishPage.Run ${SW_HIDE}
  ${EndIf}
  ${If} $NoShortcuts == 1
  ${OrIf} ${FileExists} "$DESKTOP\Runepad.lnk"
    ShowWindow $mui.FinishPage.ShowReadme ${SW_HIDE}
  ${EndIf}
FunctionEnd

Function CreateDesktopLink
  ${If} $NoShortcuts != 1
  ${AndIfNot} ${FileExists} "$DESKTOP\Runepad.lnk"
    CreateShortCut "$DESKTOP\Runepad.lnk" "$INSTDIR\runepad.exe"
  ${EndIf}
FunctionEnd

Function .onInstSuccess
  ${If} $Passive == 1
  ${OrIf} ${Silent}
    System::Call 'shell32::IsUserAnAdmin() i.r0'
    ${If} $0 != 0
      Return
    ${EndIf}
    ${GetParameters} $R9
    ${GetOptions} $R9 "/R" $0
    ${IfNot} ${Errors}
      ${GetOptions} $R9 "/ARGS" $0
      ; Exec invokes the executable directly, with no shell.
      Exec '"$INSTDIR\runepad.exe" $0'
    ${EndIf}
  ${EndIf}
FunctionEnd

Function un.onInit
  !insertmacro CommonInit
  ReadRegStr $0 HKCU "${APP}" ""
  ${If} $0 != $INSTDIR
    !insertmacro FailSetup "$(IncorrectInstall)"
  ${EndIf}
FunctionEnd

Function un.Confirm
  ${If} $Passive == 1
    Abort
  ${EndIf}
FunctionEnd
