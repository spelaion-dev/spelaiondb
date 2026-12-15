; SpelaionDB's hooks into Tauri's NSIS installer (SDB-648).
;
; The installer ships the `spelaiondb` CLI next to the app (`externalBin`), and AI clients keep it
; running as their MCP server (`spelaiondb mcp`). Tauri's template only closes the app's own
; binary before copying, so a running CLI left its file locked: "Error opening file for writing".
; These hooks close the processes that run this install's `spelaiondb.exe`, found by its path
; through the Restart Manager as the template does for the app, never other programs by name.
; An interactive install asks first, and Cancel stops it; a passive one (the app's updater) or a
; silent one closes them, as the template does for the app. The client starts the CLI again the
; next time it needs it.

!define /ifndef ERROR_MORE_DATA 234

!macro SPELAION_CLOSE_CLI
  !insertmacro RestartManager_StartSession $R0
  ${If} $R0 != ""
    !insertmacro RestartManager_RegisterFile $R0 "$INSTDIR\spelaiondb.exe"
    ${If} $0 = 0
      System::Call 'RSTRTMGR::RmGetList(p R0, *i .r1, *i .r2, p 0, *i .r3) i .r0'
      ; ERROR_SUCCESS: nothing runs it; ERROR_MORE_DATA: something does.
      ${If} $0 = ${ERROR_MORE_DATA}
        IfSilent spelaion_cli_close 0
        ${If} $PassiveMode = 1
          Goto spelaion_cli_close
        ${EndIf}
        MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "SpelaionDB's command line (spelaiondb.exe) is running, probably as an AI agent's MCP server.$\n$\nClick OK to close it and continue: the agent starts it again when it needs it. Click Cancel to stop the installation." /SD IDOK IDOK spelaion_cli_close
        !insertmacro RestartManager_EndSession $R0
        Abort "SpelaionDB's command line (spelaiondb.exe) is running. Close the AI agents that use it and run the installer again."
        spelaion_cli_close:
          System::Call 'RSTRTMGR::RmShutdown(p R0, i ${RmForceShutdown}, p 0) i .r0'
          ${If} $0 <> 0
            !insertmacro RestartManager_EndSession $R0
            Abort "SpelaionDB's command line (spelaiondb.exe) could not be closed. Close the AI agents that use it and run the installer again."
          ${EndIf}
      ${EndIf}
    ${EndIf}
    !insertmacro RestartManager_EndSession $R0
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro SPELAION_CLOSE_CLI
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro SPELAION_CLOSE_CLI
!macroend
