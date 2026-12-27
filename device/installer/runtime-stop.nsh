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

; **EVERY WINDOWS OPERATION IN THIS FILE GOES THROUGH THE BUNDLED `summrise-ops.exe`.** No
; sc.exe, cmd, findstr, tasklist or taskkill: the installer extracts the ops runner into the
; install root before the stop, and each call returns compact JSON plus a stable exit code
; (0 done, 3 refused/not found, 4 OS failure or timeout). `--install "$INSTDIR"` gives process
; operations the install-root identity check; the helper/desktop image-release checks stay as
; compiled Win32 API calls (System::Call) below.
Function StopRuntime
  StrCpy $R6 "1"
  ; Exit 3 from `service stop` is "not registered" (the first-install path); exit 0 means the SCM
  ; reports STOPPED. Any other exit is logged and the STOPPED proof below still decides.
  !insertmacro RuntimeExecToStack '"$INSTDIR\summrise-ops.exe" service stop --name ${SERVICE} --timeout-ms 15000'
  Pop $0
  Pop $1
  ${If} $0 == "3"
    FileWrite $6 "stop: ${SERVICE} is not registered; nothing to stop$\r$\n"
  ${Else}
    FileWrite $6 "stop: service stop: exit $0 $1$\r$\n"
    ; THE SERVICE STOPS ASYNCHRONOUSLY, AND THE FILES CANNOT BE REPLACED UNTIL IT HAS. `service
    ; stop` returns when the control is accepted (or its wait times out), not when the process is
    ; gone; copying over a running image fails with a sharing violation. Wait for the launcher
    ; process to disappear, bounded.
    !insertmacro RuntimeExecToStack '"$INSTDIR\summrise-ops.exe" proc wait --name summrise-launch.exe --gone --install "$INSTDIR" --timeout-ms 45000'
    Pop $0
    Pop $1
    FileWrite $6 "stop: launcher wait: exit $0 $1$\r$\n"
    ; The control was accepted but the SCM may still be stopping it (or it may have failed to
    ; stop). Proving STOPPED is what makes the copy below safe.
    !insertmacro RuntimeExecToStack '"$INSTDIR\summrise-ops.exe" service wait --name ${SERVICE} --state stopped --timeout-ms 30000'
    Pop $0
    Pop $1
    FileWrite $6 "stop: service wait stopped: exit $0 $1$\r$\n"
    ${If} $0 != "0"
      StrCpy $R6 "0"
    ${EndIf}
  ${EndIf}
  ; THE APP IS A CHILD OF THE LAUNCHER, BUT ITS IMAGE IS THE ONE BEING REPLACED. A supervisor that
  ; exited does not guarantee the app did, and a running `summrise-device.exe` holds its image open.
  !insertmacro RuntimeExecToStack '"$INSTDIR\summrise-ops.exe" proc kill --name summrise-device.exe --install "$INSTDIR"'
  Pop $0
  Pop $1
  FileWrite $6 "stop: device kill: exit $0 $1$\r$\n"
  !insertmacro RuntimeExecToStack '"$INSTDIR\summrise-ops.exe" proc wait --name summrise-device.exe --gone --install "$INSTDIR" --timeout-ms 15000'
  Pop $0
  Pop $1
  FileWrite $6 "stop: device wait: exit $0 $1$\r$\n"
  ; A STALE OLD RUST TRAY IS STILL A PROCESS. `summrise-shell.exe` is retired, but an upgrade from
  ; a pre-P2 install may have it running; close it before images are replaced. It is never started
  ; again: the login Run entry and the start-shell task start the Electron desktop host.
  !insertmacro RuntimeExec '"$INSTDIR\summrise-ops.exe" proc kill --name summrise-shell.exe --install "$INSTDIR"'
  Pop $0
  FileWrite $6 "stop: stale shell kill: exit $0$\r$\n"
  ; Close the Electron desktop host and its native helper, and prove both images are released
  ; before any root payload copy. One cleanup covers the only owner pair.
  Call StopDesktopHelper
  ${If} $R5 != "1"
    StrCpy $R6 "0"
  ${EndIf}
FunctionEnd

; R5 is the shared success result; R6 is deliberately never cleared here.
; Helper commands observe their own exit status through ops (no tasklist/findstr pipeline).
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
; `summrise-helper.exe` through the ops runner's install-root-guarded process kill, then wait
; (bounded: 3.5 s deadline / 4 s budget, sticky $R5) until both are gone from the process table
; AND both images are released. The image checks cover the Electron image under `desktop\` and the
; flat helper image. A wait failure or an exhausted budget refuses replacement ($R5 = 0) rather
; than copying over a live image.
Function ${PREFIX}StopDesktopHelper
  StrCpy $R5 "0"
  ; NOTE: NSIS System `.rN` writes to the plain variable `$N`, not `$RN` (see WinVer.nsh).
  ; $7/$8 are free here; $R3 is the elapsed-ms register the native fixture records.
  System::Call 'kernel32::GetTickCount() i .r7'
  !insertmacro HelperExec '"$INSTDIR\summrise-ops.exe" proc kill --name SummriseDesktop.exe --install "$INSTDIR"'
  Pop $0
  !insertmacro HelperExec '"$INSTDIR\summrise-ops.exe" proc kill --name summrise-helper.exe --install "$INSTDIR"'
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
    ; `--timeout-ms 100` keeps the runner's wait inside nsExec's 500 ms output-idle window; a
    ; process that is still there after 100 ms fails this attempt, and the loop retries until the
    ; elapsed deadline. A query/runner failure and a still-present process both fail closed.
    !insertmacro HelperQuery '"$INSTDIR\summrise-ops.exe" proc wait --name summrise-helper.exe --gone --install "$INSTDIR" --timeout-ms 100'
    Pop $0
    Pop $1
    ${If} $0 != "0"
      ; Exit 4 is the runner's timeout: the process is still there, so this attempt fails and the
      ; loop retries until its deadline. Any other non-zero is a runner/query failure, which fails
      ; closed immediately instead of copying over a live image.
      ${If} $0 == "4"
        StrCpy $R0 "0"
      ${Else}
        FileWrite ${LOG} "desktop helper: helper wait failed ($0); refusing replacement$\r$\n"
        Return
      ${EndIf}
    ${EndIf}
    !insertmacro HelperQuery '"$INSTDIR\summrise-ops.exe" proc wait --name SummriseDesktop.exe --gone --install "$INSTDIR" --timeout-ms 100'
    Pop $0
    Pop $1
    ${If} $0 != "0"
      ${If} $0 == "4"
        StrCpy $R0 "0"
      ${Else}
        FileWrite ${LOG} "desktop helper: desktop wait failed ($0); refusing replacement$\r$\n"
        Return
      ${EndIf}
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
