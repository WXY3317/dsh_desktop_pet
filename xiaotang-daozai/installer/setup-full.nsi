; -*- coding: utf-8 -*-
Unicode true
!include "MUI2.nsh"
!include "nsDialogs.nsh"
!include "x64.nsh"
!include "WinVer.nsh"
!include "FileFunc.nsh"

!ifndef APP_ID
  !define APP_ID "Daozai"
!endif
!ifndef APP_NAME
  !define APP_NAME "岛仔"
!endif
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"

Name "${APP_NAME}"
OutFile "${OUTPUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_ID}"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
RequestExecutionLevel user
ManifestDPIAware true
; 使用非固实 zlib 压缩：避免 1.7 GB 全量离线包在 32 位 NSIS 下内存溢出，同时大幅加快打包与安装速度。
SetCompressor zlib
VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey /LANG=2052 "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=2052 "FileDescription" "${APP_NAME}全量离线安装程序"
VIAddVersionKey /LANG=2052 "FileVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=2052 "LegalCopyright" "岛仔贡献者"

!define MUI_ICON "${PROJECT_DIR}\assets\daozai.ico"
!define MUI_UNICON "${PROJECT_DIR}\assets\daozai.ico"
!define MUI_ABORTWARNING

Var BrandIcon
Var PathInput
Var DesktopCheckbox
Var AutoStartCheckbox
Var DesktopChoice
Var AutoStartChoice

Page custom InstallPage InstallPageLeave
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "岛仔已安装（全量离线版）"
!define MUI_FINISHPAGE_TEXT "已包含灵动岛、桌宠动画、离线语音模型与脱敏代理内核。点击完成即可启动岛仔。"
!define MUI_FINISHPAGE_RUN "$INSTDIR\daozai.exe"
!define MUI_FINISHPAGE_RUN_TEXT "立即打开岛仔"
!insertmacro MUI_PAGE_FINISH

!define MUI_UNCONFIRMPAGE_TEXT_TOP "将卸载岛仔程序与内置素材。个人设置、待办与代理订阅配置会保留。"
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

BrandingText "岛仔 · Daozai 全量离线安装包"
SetFont "Microsoft YaHei UI" 9

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "岛仔需要 Windows 10 或 Windows 11 的 64 位系统。" /SD IDOK
    SetErrorLevel 1
    Quit
  ${EndIf}
  ${IfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "岛仔需要 Windows 10 或 Windows 11。" /SD IDOK
    SetErrorLevel 1
    Quit
  ${EndIf}
  SetShellVarContext current
  SetRegView 64
  StrCpy $DesktopChoice 1
  StrCpy $AutoStartChoice 0
  ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "InstallLocation"
  ${If} $0 != ""
    IfFileExists "$DESKTOP\${APP_NAME}.lnk" +2 0
      StrCpy $DesktopChoice 0
  ${EndIf}
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APP_ID}"
  ${If} $0 != ""
    StrCpy $AutoStartChoice 1
  ${EndIf}
  ${GetParameters} $0
  ${GetOptions} $0 "/DESKTOP=" $1
  ${If} $1 == "0"
  ${OrIf} $1 == "1"
    StrCpy $DesktopChoice $1
  ${EndIf}
  ${GetOptions} $0 "/AUTOSTART=" $1
  ${If} $1 == "0"
  ${OrIf} $1 == "1"
    StrCpy $AutoStartChoice $1
  ${EndIf}
FunctionEnd

Function InstallPage
  !insertmacro MUI_HEADER_TEXT "欢迎使用岛仔（全量离线版）" "Windows 顶部的桌面伙伴"
  nsDialogs::Create 1018
  Pop $0
  InitPluginsDir
  File /oname=$PLUGINSDIR\brand.ico "${PROJECT_DIR}\assets\daozai.ico"
  ${NSD_CreateIcon} 0 6u 44u 44u ""
  Pop $0
  System::Call 'user32::LoadImageW(p 0, w "$PLUGINSDIR\brand.ico", i 1, i 64, i 64, i 0x10) p .r1'
  StrCpy $BrandIcon $1
  SendMessage $0 0x170 $1 0
  ${NSD_CreateLabel} 58u 8u 240u 22u "${APP_NAME}"
  Pop $0
  CreateFont $1 "Microsoft YaHei UI" 18 700
  SendMessage $0 ${WM_SETFONT} $1 0
  ${NSD_CreateLabel} 112u 14u 188u 14u "v${APP_VERSION} · 全量离线包"
  Pop $0
  ${NSD_CreateLabel} 58u 34u 240u 20u "让重要的信息，轻轻出现在屏幕顶部。"
  Pop $0
  ${NSD_CreateLabel} 0 58u 300u 16u "灵动岛 · 桌宠动画 · AI 对话与离线语音 · 内置网络代理"
  Pop $0
  ${NSD_CreateLabel} 0 80u 300u 12u "安装位置（约需 1.9 GB 可用空间）"
  Pop $0
  ${NSD_CreateDirRequest} 0 96u 245u 16u "$INSTDIR"
  Pop $PathInput
  ${NSD_CreateBrowseButton} 250u 96u 50u 16u "浏览…"
  Pop $0
  ${NSD_OnClick} $0 BrowseDirectory
  ${NSD_CreateCheckbox} 0 122u 150u 14u "创建桌面快捷方式"
  Pop $DesktopCheckbox
  ${NSD_SetState} $DesktopCheckbox $DesktopChoice
  ${NSD_CreateCheckbox} 165u 122u 135u 14u "开机自启"
  Pop $AutoStartCheckbox
  ${NSD_SetState} $AutoStartCheckbox $AutoStartChoice
  GetDlgItem $0 $HWNDPARENT 1
  SendMessage $0 ${WM_SETTEXT} 0 "STR:一键安装"
  nsDialogs::Show
FunctionEnd

Function CheckFolderPath
  ${GetRoot} "$INSTDIR" $0
  ${If} $0 != ""
    StrLen $1 $0
    StrCpy $2 "$INSTDIR" "" $1
    StrCpy $1 $2 1
    ${If} $1 == "\"
    ${AndIf} $2 != "\"
      System::Call 'kernel32::GetFullPathNameW(w "$INSTDIR", i ${NSIS_MAX_STRLEN}, w .r2, p 0) i .r0'
      ${If} $0 == 0
      ${OrIf} $0 >= ${NSIS_MAX_STRLEN}
        Goto invalid_path
      ${EndIf}
      System::Call 'shlwapi::PathIsRootW(w "$2") i .r0'
      ${If} $0 == 0
        StrCpy $INSTDIR $2
        StrCpy $0 1
        Return
      ${EndIf}
    ${EndIf}
  ${EndIf}
  invalid_path:
  StrCpy $0 0
FunctionEnd

Function EnsureOwnFolder
  Call CheckFolderPath
  ${If} $0 == 0
    Return
  ${EndIf}
  StrCpy $0 $INSTDIR 1 -1
  ${If} $0 == "\"
    StrCpy $INSTDIR $INSTDIR -1
  ${EndIf}
  ${GetFileName} "$INSTDIR" $0
  ${If} $0 == "${APP_ID}"
    Return
  ${EndIf}
  ${If} ${FileExists} "$INSTDIR\daozai.exe"
    Return
  ${EndIf}
  ClearErrors
  FindFirst $1 $2 "$INSTDIR\*.*"
  ${DoWhile} $2 != ""
    ${If} $2 != "."
    ${AndIf} $2 != ".."
      FindClose $1
      StrCpy $INSTDIR "$INSTDIR\${APP_ID}"
      Return
    ${EndIf}
    FindNext $1 $2
  ${Loop}
  FindClose $1
  ClearErrors
FunctionEnd

Function BrowseDirectory
  Pop $0
  ${NSD_GetText} $PathInput $0
  nsDialogs::SelectFolderDialog "选择岛仔安装文件夹" "$0"
  Pop $0
  ${If} $0 != "error"
    StrCpy $INSTDIR $0
    Call EnsureOwnFolder
    ${NSD_SetText} $PathInput "$INSTDIR"
  ${EndIf}
FunctionEnd

Function ValidateDirectory
  Call CheckFolderPath
  ${If} $0 == 0
    Goto invalid
  ${EndIf}
  ClearErrors
  CreateDirectory "$INSTDIR"
  IfErrors invalid
  GetFullPathName $INSTDIR "$INSTDIR"
  IfErrors invalid
  GetTempFileName $0 "$INSTDIR"
  IfErrors invalid
  Delete "$0"
  SetErrorLevel 0
  Return
  invalid:
    MessageBox MB_OK|MB_ICONEXCLAMATION "请选择可写入的完整安装文件夹，例如 D:\Apps\Daozai。不要选择磁盘根目录或需要管理员权限的文件夹。" /SD IDOK
    SetErrorLevel 1
    Abort
FunctionEnd

Function InstallPageLeave
  ${NSD_GetText} $PathInput $INSTDIR
  ${NSD_GetState} $DesktopCheckbox $DesktopChoice
  ${NSD_GetState} $AutoStartCheckbox $AutoStartChoice
  Call EnsureOwnFolder
  ${NSD_SetText} $PathInput "$INSTDIR"
  Call ValidateDirectory
FunctionEnd

Function .onGUIEnd
  System::Call 'user32::DestroyIcon(p $BrandIcon)'
FunctionEnd

!macro ClosedCheck Prefix
Function ${Prefix}CheckClosed
  retry:
  System::Call 'kernel32::OpenMutexW(i 0x100000, i 0, w "Local\${APP_ID}.SingleInstance") p .r0'
  ${If} $0 != 0
    System::Call 'kernel32::CloseHandle(p r0)'
    MessageBox MB_RETRYCANCEL|MB_ICONINFORMATION "请先从系统托盘退出${APP_NAME}，然后点击重试。" /SD IDCANCEL IDRETRY retry
    SetErrorLevel 2
    Abort
  ${EndIf}
FunctionEnd
!macroend
!insertmacro ClosedCheck ""
!insertmacro ClosedCheck "un."

Section "安装主程序与内置运行资源"
  Call CheckClosed
  Call EnsureOwnFolder
  Call ValidateDirectory

  SetOutPath "$INSTDIR"
  SetOverwrite on
  SetCompress auto
  File "${STAGING_DIR}\daozai.exe"
  File "${STAGING_DIR}\LICENSE"
  File "${STAGING_DIR}\THIRD_PARTY_NOTICES.txt"
  File "${STAGING_DIR}\start-daozai-admin.ps1"
  File "${STAGING_DIR}\启动岛仔（管理员模式）.cmd"
  File "${STAGING_DIR}\安装高精度语音环境.cmd"
  File "${STAGING_DIR}\使用说明.txt"

  ; 代理内核与 Geo 数据
  SetOutPath "$INSTDIR\clash_engine\core"
  File "${STAGING_DIR}\clash_engine\core\verge-mihomo.exe"
  SetOutPath "$INSTDIR\clash_engine\data"
  File "${STAGING_DIR}\clash_engine\data\geoip.dat"
  File "${STAGING_DIR}\clash_engine\data\geosite.dat"
  ; 升级安装时不覆盖用户已有代理订阅与自定义配置
  SetOverwrite off
  File "${STAGING_DIR}\clash_engine\data\config.yaml"
  SetOutPath "$INSTDIR\clash_engine"
  File "${STAGING_DIR}\clash_engine\settings.json"
  SetOverwrite on

  ; 语音桥接脚本与离线高精度模型（SenseVoiceSmall + Silero VAD）
  SetOutPath "$INSTDIR\assets"
  File "${STAGING_DIR}\assets\voice_bridge.py"
  SetOutPath "$INSTDIR\assets\voice-models"
  File /r "${STAGING_DIR}\assets\voice-models\*.*"

  ; AI 联动角色外观与头像（已为 WebP/PNG 压缩素材，关闭二次压缩以加快打包与安装）
  SetCompress off
  SetOutPath "$INSTDIR\characters"
  File /r "${STAGING_DIR}\characters\*.*"

  ; 桌宠动画帧序列素材（约 1.4 GB，已为 WebP 压缩）
  SetOutPath "$INSTDIR\assets\characters"
  File /r "${STAGING_DIR}\assets\characters\*.*"
  SetCompress auto

  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ${If} $DesktopChoice == 1
    CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\daozai.exe"
  ${Else}
    Delete "$DESKTOP\${APP_NAME}.lnk"
  ${EndIf}
  ${If} $AutoStartChoice == 1
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APP_ID}" '"$INSTDIR\daozai.exe"'
  ${Else}
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APP_ID}"
  ${EndIf}

  CreateShortcut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\daozai.exe"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}设置.lnk" "$INSTDIR\daozai.exe" "--settings"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}（管理员模式·TUN代理）.lnk" "$INSTDIR\启动岛仔（管理员模式）.cmd" "" "$INSTDIR\daozai.exe" 0
  CreateShortcut "$SMPROGRAMS\收集${APP_NAME}诊断.lnk" "$INSTDIR\daozai.exe" "--collect-diagnostics" "$INSTDIR\daozai.exe" 0

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME} Daozai"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "岛仔"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\daozai.exe,0"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $0
SectionEnd

Function un.onInit
  SetShellVarContext current
  SetRegView 64
FunctionEnd

Section "Uninstall"
  Call un.CheckClosed
  Delete "$INSTDIR\daozai.exe"
  Delete "$INSTDIR\daozai-previous.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.txt"
  Delete "$INSTDIR\start-daozai-admin.ps1"
  Delete "$INSTDIR\启动岛仔（管理员模式）.cmd"
  Delete "$INSTDIR\安装高精度语音环境.cmd"
  Delete "$INSTDIR\使用说明.txt"
  Delete "$INSTDIR\Uninstall.exe"

  RMDir /r "$INSTDIR\assets\characters"
  RMDir /r "$INSTDIR\assets\voice-models"
  Delete "$INSTDIR\assets\voice_bridge.py"
  RMDir "$INSTDIR\assets"
  RMDir /r "$INSTDIR\characters"
  Delete "$INSTDIR\clash_engine\core\verge-mihomo.exe"
  RMDir "$INSTDIR\clash_engine\core"
  Delete "$INSTDIR\clash_engine\data\geoip.dat"
  Delete "$INSTDIR\clash_engine\data\geosite.dat"
  RMDir "$INSTDIR\clash_engine\data"
  RMDir "$INSTDIR\clash_engine"

  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}设置.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}（管理员模式·TUN代理）.lnk"
  Delete "$SMPROGRAMS\收集${APP_NAME}诊断.lnk"

  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APP_ID}"
  ${If} $0 == '"$INSTDIR\daozai.exe"'
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APP_ID}"
  ${EndIf}
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  RMDir "$INSTDIR"
SectionEnd
