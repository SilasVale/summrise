; Shared by the product installer and the isolated native replacement fixture.
!ifndef SUMMRISE_RUNTIME_STOP
!define SUMMRISE_RUNTIME_STOP
!ifndef SUMMRISE_RUNTIME_COMMAND_SHIMS
!macro RuntimeExec COMMAND
  nsExec::Exec '${COMMAND}'
!macroend
!macro RuntimeExecToStack COMMAND
  nsExec::ExecToStack '${COMMAND}'
!macroend
!endif

Function StopRuntime
  StrCpy $R6 "1"
  !insertmacro RuntimeExecToStack 'sc.exe query ${SERVICE}'
  Pop $0
  Pop $1
  ${If} $0 == "0"
    FileWrite $6 "stop: ${SERVICE} is registered; stopping it$\r$\n"
    !insertmacro RuntimeExec 'sc.exe stop ${SERVICE}'
    Pop $0
    FileWrite $6 "stop: sc stop: exit $0$\r$\n"
    ; THE SERVICE STOPS ASYNCHRONOUSLY, AND THE FILES CANNOT BE REPLACED UNTIL IT HAS. `sc stop`
    ; returns when the control is accepted, not when the process is gone; copying over a running
    ; image fails with a sharing violation. Wait for the launcher process to disappear, bounded.
    StrCpy $2 0
    StrCpy $7 "0"
    ${Do}
      IntOp $2 $2 + 1
      !insertmacro RuntimeExecToStack 'cmd /c tasklist /FI "IMAGENAME eq summrise-launch.exe" | findstr /I summrise-launch'
      Pop $0
      Pop $1
      ${If} $0 != "0"
        StrCpy $7 "1"
      ${ElseIf} $2 >= 45
        StrCpy $7 "1"
      ${Else}
        Sleep 1000
      ${EndIf}
    ${LoopUntil} $7 == "1"
    FileWrite $6 "stop: launcher waited out after $2 attempt(s)$\r$\n"
    ; The control was accepted but the SCM may still be stopping it (or it may have failed to
    ; stop). Proving STOPPED is what makes the copy below safe.
    StrCpy $2 0
    StrCpy $3 "0"
    ${Do}
      IntOp $2 $2 + 1
      !insertmacro RuntimeExecToStack 'cmd /c sc.exe query ${SERVICE} | findstr /I "STOPPED"'
      Pop $0
      Pop $1
      ${If} $0 == "0"
        StrCpy $3 "1"
        ${ExitDo}
      ${EndIf}
      ${If} $2 >= 30
        ${ExitDo}
      ${EndIf}
      Sleep 1000
    ${Loop}
    FileWrite $6 "stop: service stopped after $2 attempt(s)$\r$\n"
    ${If} $3 != "1"
      StrCpy $R6 "0"
    ${EndIf}
  ${Else}
    FileWrite $6 "stop: ${SERVICE} is not registered; nothing to stop$\r$\n"
  ${EndIf}
  ; THE APP IS A CHILD OF THE LAUNCHER, BUT ITS IMAGE IS THE ONE BEING REPLACED. A supervisor that
  ; exited does not guarantee the app did, and a running `summrise-device.exe` holds its image open.
  !insertmacro RuntimeExec 'taskkill /F /IM summrise-device.exe'
  Pop $0
  StrCpy $2 0
  StrCpy $7 "0"
  ${Do}
    IntOp $2 $2 + 1
    !insertmacro RuntimeExecToStack 'cmd /c tasklist /FI "IMAGENAME eq summrise-device.exe" | findstr /I summrise-device'
    Pop $0
    Pop $1
    ${If} $0 != "0"
      StrCpy $7 "1"
    ${ElseIf} $2 >= 15
      StrCpy $7 "1"
    ${Else}
      Sleep 1000
    ${EndIf}
  ${LoopUntil} $7 == "1"
  FileWrite $6 "stop: app waited out after $2 attempt(s)$\r$\n"
  ; A STALE OLD RUST TRAY IS STILL A PROCESS. `summrise-shell.exe` is retired, but an upgrade from
  ; a pre-P2 install may have it running; close it before images are replaced. It is never started
  ; again: the login Run entry and the start-shell task start the Electron desktop host.
  !insertmacro RuntimeExec 'taskkill /F /IM summrise-shell.exe'
  Pop $0
  ; Close the Electron desktop host and its native helper, and prove both images are released
  ; before any root payload copy. One cleanup covers the only owner pair.
  Call StopDesktopHelper
  ${If} $R5 != "1"
    StrCpy $R6 "0"
  ${EndIf}
FunctionEnd

; R5 is the shared success result; R6 is deliberately never cleared here.
; Helper commands observe their own exit status (no tasklist/findstr pipeline).
!ifndef SUMMRISE_RUNTIME_COMMAND_SHIMS
!macro HelperExec COMMAND
  nsExec::Exec /TIMEOUT=500 '${COMMAND}'
!macroend
!macro HelperQuery COMMAND
  nsExec::ExecToStack /TIMEOUT=500 '${COMMAND}'
!macroend
!endif

!macro CheckHelperImage PATH
  System::Call 'kernel32::CreateFileW(w "${PATH}", i 0x40000000, i 0, p 0, i 3, i 128, p 0) p .r4 ?e'
  Pop $3
  ${If} $4 == -1
    ${If} $3 != 2
    ${AndIf} $3 != 3
      StrCpy $R0 "0"
    ${EndIf}
  ${Else}
    System::Call 'kernel32::CloseHandle(p r4)'
  ${EndIf}
!macroend

!macro DesktopHelperCleanup PREFIX LOG
; Desktop + helper cleanup: stop `SummriseDesktop.exe` (the Electron surface) and
; `summrise-helper.exe`, then wait (bounded: 3.5 s deadline / 4 s budget, sticky $R5) until both
; are absent from the process table AND both images are released. The image checks cover the
; Electron image under `desktop\` and the flat helper image. A query failure or an exhausted
; budget refuses replacement ($R5 = 0) rather than copying over a live image.
Function ${PREFIX}StopDesktopHelper
  StrCpy $R5 "0"
  ; NOTE: NSIS System `.rN` writes to the plain variable `$N`, not `$RN` (see WinVer.nsh).
  ; $7/$8 are free here; $R3 is the elapsed-ms register the native fixture records.
  System::Call 'kernel32::GetTickCount() i .r7'
  !insertmacro HelperExec 'taskkill /F /IM SummriseDesktop.exe'
  Pop $0
  !insertmacro HelperExec 'taskkill /F /IM summrise-helper.exe'
  Pop $0
  ${Do}
    System::Call 'kernel32::GetTickCount() i .r8'
    IntOp $R3 $8 - $7
    ; Keep these elapsed checkpoints; nsExec /TIMEOUT=500 limits output-idle time, not total
    ; command duration. A command that keeps producing output has no hard wall from that option.
    ${If} $R3 >= 3500
      FileWrite ${LOG} "desktop helper: cleanup deadline; images retained ($R3 ms)$\r$\n"
      Return
    ${EndIf}
    StrCpy $R0 "1"
    !insertmacro HelperQuery 'tasklist /FI "IMAGENAME eq summrise-helper.exe" /FO CSV /NH'
    Pop $0
    Pop $1
    ${If} $0 != "0"
      FileWrite ${LOG} "desktop helper: helper query failed ($0); refusing replacement$\r$\n"
      Return
    ${EndIf}
    StrCpy $3 '"summrise-helper.exe",'
    StrLen $4 $3
    StrCpy $5 $1 $4
    ${If} $5 == $3
      StrCpy $R0 "0"
    ${EndIf}
    !insertmacro HelperQuery 'tasklist /FI "IMAGENAME eq SummriseDesktop.exe" /FO CSV /NH'
    Pop $0
    Pop $1
    ${If} $0 != "0"
      FileWrite ${LOG} "desktop helper: desktop query failed ($0); refusing replacement$\r$\n"
      Return
    ${EndIf}
    StrCpy $3 '"SummriseDesktop.exe",'
    StrLen $4 $3
    StrCpy $5 $1 $4
    ${If} $5 == $3
      StrCpy $R0 "0"
    ${EndIf}
    !insertmacro CheckHelperImage "$INSTDIR\desktop\SummriseDesktop.exe"
    !insertmacro CheckHelperImage "$INSTDIR\summrise-helper.exe"
    System::Call 'kernel32::GetTickCount() i .r8'
    IntOp $R3 $8 - $7
    ${If} $R3 >= 4000
      FileWrite ${LOG} "desktop helper: cleanup budget exhausted; refusing replacement ($R3 ms)$\r$\n"
      Return
    ${EndIf}
    ${If} $R0 == "1"
      StrCpy $R5 "1"
      FileWrite ${LOG} "desktop helper: desktop and helper processes absent and images released ($R3 ms)$\r$\n"
      Return
    ${EndIf}
    Sleep 100
  ${Loop}
FunctionEnd
!macroend
!insertmacro DesktopHelperCleanup "" "$6"
!insertmacro DesktopHelperCleanup "un." "$9"
!endif
