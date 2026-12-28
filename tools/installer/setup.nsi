Unicode true
RequestExecutionLevel user
ManifestDPIAware true
!ifdef TEST_ROOT
  SetCompressor zlib
!else
  SetCompressor /SOLID lzma
!endif
CRCCheck force
!include "MUI2.nsh"
!include "nsDialogs.nsh"
!include "x64.nsh"
!include "WordFunc.nsh"

!define TITLE "若梦兔 AI 工作台"
!define APP "rmt-workbench.exe"
!define RECORD "RMT-Install.ini"
!ifdef TEST_ROOT
  !define DEST "${TEST_ROOT}\Programs\RMT-Workbench"
  !define DESK "${TEST_ROOT}\Desktop"
  !define MENU "${TEST_ROOT}\Start"
  !define ARP "Software\RMT\InstallerSmoke\Workbench"
  !define GATE "Local\RMTWorkbenchSetupSmoke"
!else
  !define DEST "$LOCALAPPDATA\Programs\RMT-Workbench"
  !define DESK "$DESKTOP"
  !define MENU "$SMPROGRAMS"
  !define ARP "Software\Microsoft\Windows\CurrentVersion\Uninstall\RMT-Workbench"
  !define GATE "Local\RMTWorkbenchSetup"
!endif
!define PORTABLE "${DESK}\RMT-Workbench-${VERSION}-local-x64.data\macros\library.json"
!define SHORTCUT "${TITLE}.lnk"
Name "${TITLE}"
OutFile "RMT-Installer.exe"
InstallDir "${DEST}"
BrandingText "若梦兔   ·   ${VERSION}   /   x64"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${TITLE}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}.0"
VIAddVersionKey "FileDescription" "${TITLE} 安装程序"
VIAddVersionKey "LegalCopyright" "若梦兔"
!define MUI_ICON "payload\RMT.ico"
!define MUI_UNICON "payload\RMT.ico"
!define MUI_ABORTWARNING
!define MUI_CUSTOMFUNCTION_GUIINIT SetupButtons
Page custom Options SaveOptions
!insertmacro MUI_PAGE_INSTFILES
!define MUI_UNCONFIRMPAGE_TEXT_TOP "将移除工作台和内置插件。宏、对话、个人设置和自行安装的插件会保留在程序目录旁的 RMT-Workbench.data 文件夹中。"
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Var DeskBox
Var CopyBox
Var RunBox
Var WantDesk
Var WantCopy
Var WantRun
Var Gate

!macro Fail msg
  !ifdef TEST_ROOT
    FileOpen $9 "${TEST_ROOT}\failure.txt" w
    FileWriteUTF16LE $9 "${msg}"
    FileClose $9
  !endif
  MessageBox MB_OK|MB_ICONSTOP "${msg}" /SD IDOK
  SetErrorLevel 1
  Abort
!macroend

!macro Init
  SetShellVarContext current
  SetRegView 64
  StrCpy $INSTDIR "${DEST}"
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "${GATE}") p.r0 ?e'
  Pop $1
  StrCpy $Gate $0
  ${If} $1 == 183
  ${OrIf} $Gate == 0
    !insertmacro Fail "已有安装或卸载程序正在运行，请稍后再试。"
  ${EndIf}
!macroend

!macro CheckClosed
  IfFileExists "$INSTDIR.data\session.lock" 0 closed
  System::Call 'kernel32::CreateFileW(w "$INSTDIR.data\session.lock", i 0x80000000, i 0, p 0, i 3, i 0, p 0) p.r0'
  ${If} $0 == -1
    !insertmacro Fail "请先从系统托盘退出已安装的若梦兔，再重新运行。"
  ${EndIf}
  System::Call 'kernel32::CloseHandle(p r0)'
  closed:
!macroend

Function .onInit
  !insertmacro Init
  ${IfNot} ${RunningX64}
    !insertmacro Fail "本安装包需要 64 位 Windows。"
  ${EndIf}
  ReadINIStr $0 "$INSTDIR\${RECORD}" "Workbench" "Version"
  ${If} $0 == ""
    IfFileExists "$INSTDIR\*.*" 0 fresh
    !insertmacro Fail "安装目录已被其他文件占用，请先检查 $INSTDIR。"
  ${Else}
    ${VersionCompare} "$0" "${VERSION}" $1
    ${If} $1 == 1
      !insertmacro Fail "已安装较新版本，已取消本次安装。"
    ${EndIf}
  ${EndIf}
  fresh:
  StrCpy $WantDesk 1
  StrCpy $WantRun 0
  StrCpy $WantCopy 0
  !ifdef TEST_ROOT
    StrCpy $WantCopy 1
  !endif
FunctionEnd

Function SetupButtons
  GetDlgItem $0 $HWNDPARENT 1
  SendMessage $0 ${WM_SETTEXT} 0 "STR:安装(&I)"
FunctionEnd

Function Options
  !insertmacro MUI_HEADER_TEXT "安装若梦兔 AI 工作台" "Windows x64     /     ${VERSION}     /     仅为当前用户安装"
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 0 100% 12u "安装位置"
  Pop $0
  ${NSD_CreateLabel} 0 14u 100% 23u "$INSTDIR"
  Pop $0
  ${NSD_CreateCheckbox} 0 41u 100% 12u "创建桌面快捷方式"
  Pop $DeskBox
  ${NSD_Check} $DeskBox
  ${NSD_CreateCheckbox} 0 59u 100% 12u "安装完成后启动若梦兔"
  Pop $RunBox
  ${NSD_Check} $RunBox
  IfFileExists "$INSTDIR.data\macros\library.json" keep
  IfFileExists "${PORTABLE}" 0 keep
  ${NSD_CreateCheckbox} 0 77u 100% 12u "复制桌面上 ${VERSION} 绿色版的宏库（不复制执行权限）"
  Pop $CopyBox
  ${NSD_CreateLabel} 0 94u 100% 21u "绿色版的数据不会改变。复制后请在设置中重新核对自动触发权限。"
  Pop $0
  Goto note
  keep:
  ${NSD_CreateLabel} 0 84u 100% 25u "安装版独立保存数据。重装将保留已有宏库和设置。"
  Pop $0
  note:
  ${NSD_CreateLabel} 0 120u 100% 18u "需 Microsoft Edge WebView2 运行时。安装本体无需联网。"
  Pop $0
  nsDialogs::Show
FunctionEnd

Function SaveOptions
  ${NSD_GetState} $DeskBox $WantDesk
  ${NSD_GetState} $RunBox $WantRun
  ${If} $CopyBox != ""
    ${NSD_GetState} $CopyBox $WantCopy
  ${EndIf}
FunctionEnd

Section "安装"
  !insertmacro CheckClosed
  ClearErrors
  SetOutPath "$INSTDIR"
  SetOverwrite on
  File /r "payload\*"
  SetOutPath "$INSTDIR"
  ClearErrors
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteINIStr "$INSTDIR\${RECORD}" "Workbench" "Version" "${VERSION}"
  ${If} ${Errors}
    !insertmacro Fail "无法生成卸载程序或安装记录，请检查目录权限。"
  ${EndIf}
  ClearErrors
  WriteRegStr HKCU "${ARP}" "DisplayName" "${TITLE}"
  WriteRegStr HKCU "${ARP}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${ARP}" "Publisher" "若梦兔"
  WriteRegStr HKCU "${ARP}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${ARP}" "DisplayIcon" "$INSTDIR\RMT.ico"
  WriteRegStr HKCU "${ARP}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${ARP}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${ARP}" "NoModify" 1
  WriteRegDWORD HKCU "${ARP}" "NoRepair" 1
  WriteRegDWORD HKCU "${ARP}" "EstimatedSize" ${SIZE}
  ${If} ${Errors}
    MessageBox MB_ICONEXCLAMATION|MB_OK "Windows 未允许注册卸载信息。请保留安装目录中的 Uninstall.exe，双击它即可卸载。$\r$\n$INSTDIR" /SD IDOK
  ${EndIf}
  ClearErrors
  CreateShortcut "${MENU}\${SHORTCUT}" "$INSTDIR\${APP}" "" "$INSTDIR\RMT.ico"
  ${If} ${Errors}
    !insertmacro Fail "无法创建开始菜单快捷方式。"
  ${EndIf}
  ${If} $WantDesk == 1
    ClearErrors
    CreateShortcut "${DESK}\${SHORTCUT}" "$INSTDIR\${APP}" "" "$INSTDIR\RMT.ico"
    ${IfNot} ${Errors}
      WriteINIStr "$INSTDIR\${RECORD}" "Workbench" "DesktopShortcut" 1
    ${EndIf}
  ${EndIf}
  ${If} $WantCopy == 1
    CreateDirectory "$INSTDIR.data\macros"
    System::Call 'kernel32::CopyFileW(w "${PORTABLE}", w "$INSTDIR.data\macros\library.json", i 1) i.r0'
    ${If} $0 == 0
      MessageBox MB_ICONEXCLAMATION|MB_OK "程序已安装，但宏库未复制。请从绿色版导出宏包后导入。" /SD IDOK
    ${EndIf}
  ${EndIf}
SectionEnd

Function .onInstSuccess
  ${If} $WantRun == 1
    Exec '"$INSTDIR\${APP}"'
  ${EndIf}
FunctionEnd

Function un.onInit
  !insertmacro Init
  ReadINIStr $0 "$INSTDIR\${RECORD}" "Workbench" "Version"
  ${If} $0 != "${VERSION}"
    !insertmacro Fail "未找到此用户的安装记录，已停止卸载。"
  ${EndIf}
FunctionEnd

Section "Uninstall"
  !insertmacro CheckClosed
  SetOutPath "$TEMP"
  !include "remove.nsh"
  Delete "${MENU}\${SHORTCUT}"
  ReadINIStr $0 "$INSTDIR\${RECORD}" "Workbench" "DesktopShortcut"
  ${If} $0 == 1
    Delete "${DESK}\${SHORTCUT}"
  ${EndIf}
  Delete "$INSTDIR\Uninstall.exe"
  Delete "$INSTDIR\${RECORD}"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${ARP}"
SectionEnd
