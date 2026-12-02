; No SCM, task registration, global image kill or production directory access.
Unicode true
RequestExecutionLevel user
SilentInstall silent
SilentUnInstall silent
!ifndef FIXTURE_OUTFILE
!define FIXTURE_OUTFILE "runtime-stop-fixture.exe"
!endif
OutFile "${FIXTURE_OUTFILE}"
InstallDir "$EXEDIR"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!define SERVICE "FixtureService"
!define SUMMRISE_RUNTIME_COMMAND_SHIMS
!macro RuntimeExec COMMAND
  nsExec::Exec '"$INSTDIR\fixture-control.exe" --command "$INSTDIR" ${COMMAND}'
!macroend
!macro RuntimeExecToStack COMMAND
  nsExec::ExecToStack '"$INSTDIR\fixture-control.exe" --command "$INSTDIR" ${COMMAND}'
!macroend
!macro HelperExec COMMAND
  nsExec::Exec /TIMEOUT=500 '"$INSTDIR\fixture-control.exe" --command "$INSTDIR" ${COMMAND}'
!macroend
!macro HelperQuery COMMAND
  nsExec::ExecToStack /TIMEOUT=500 '"$INSTDIR\fixture-control.exe" --command "$INSTDIR" ${COMMAND}'
!macroend
!include "../../../installer/runtime-stop.nsh"

Var FixtureStarted
Var FixtureElapsed
Var FixtureHelperMs
Var FixtureFunction

; This records the real shared function's registers before its mutation gate. It does not
; implement or copy a classifier. Both install and uninstall records have numeric R5/R6.
!macro FixtureRecordCleanup PREFIX LOG
Function ${PREFIX}RecordCleanup
  StrCpy $FixtureHelperMs $R3
  System::Call 'kernel32::GetTickCount() i .r0'
  IntOp $FixtureElapsed $0 - $FixtureStarted
  FileWrite ${LOG} "fixture-result: function=$FixtureFunction R5=$R5 R6=$R6 elapsed_ms=$FixtureElapsed helper_budget_elapsed_ms=$FixtureHelperMs$\r$\n"
  ClearErrors
  FileOpen $8 "$INSTDIR\cleanup-result.json" w
  ${If} ${Errors}
    FileWrite ${LOG} "fixture-result: cannot write numeric result$\r$\n"
    FileClose ${LOG}
    SetErrorLevel 3
    Quit
  ${EndIf}
  FileWrite $8 '{"function":"$FixtureFunction","R5":$R5,"R6":$R6,"elapsed_ms":$FixtureElapsed,"helper_budget_elapsed_ms":$FixtureHelperMs}$\r$\n'
  FileClose $8
FunctionEnd
!macroend
!insertmacro FixtureRecordCleanup "" "$6"
!insertmacro FixtureRecordCleanup "un." "$9"

Section
  IfFileExists "$INSTDIR\fixture-inputs.json" +3 0
    SetErrorLevel 90
    Quit
  FileOpen $6 "$INSTDIR\nsis-install.log" w
  ClearErrors
  WriteUninstaller "$INSTDIR\uninstall-fixture.exe"
  ${If} ${Errors}
    FileWrite $6 "fixture: WriteUninstaller failed$\r$\n"
    FileClose $6
    SetErrorLevel 3
    Quit
  ${EndIf}
  ${GetOptions} $CMDLINE "/PREPARE" $0
  ${IfNot} ${Errors}
    FileWrite $6 "fixture: preparation only; no cleanup or mutation$\r$\n"
    FileClose $6
    ; Quit inside a silent Section defaults to script-abort2; successful preparation is explicit.
    SetErrorLevel 0
    Quit
  ${EndIf}
  StrCpy $R5 "0"
  StrCpy $R3 "0"
  StrCpy $FixtureFunction "StopRuntime"
  FileWrite $6 "fixture: actual StopRuntime caller; R6 is initialized by that function$\r$\n"
  System::Call 'kernel32::GetTickCount() i .r0'
  StrCpy $FixtureStarted $0
  Call StopRuntime
  Call RecordCleanup
  ${If} $R6 != "1"
    FileWrite $6 "fixture: install mutation blocked$\r$\n"
    FileClose $6
    SetErrorLevel 1
    Quit
  ${EndIf}
  ClearErrors
  FileOpen $0 "$INSTDIR\summrise-helper.exe" w
  ${If} ${Errors}
    FileClose $6
    SetErrorLevel 2
    Quit
  ${EndIf}
  FileWrite $0 "replacement"
  FileClose $0
  FileWrite $6 "fixture: guarded helper creation/replacement completed$\r$\n"
  FileClose $6
SectionEnd
Section "Uninstall"
  IfFileExists "$INSTDIR\fixture-inputs.json" +3 0
    SetErrorLevel 90
    Quit
  FileOpen $9 "$INSTDIR\nsis-uninstall.log" w
  StrCpy $R5 "0"
  StrCpy $R6 "1"
  StrCpy $R3 "0"
  StrCpy $FixtureFunction "un.StopDesktopHelper"
  FileWrite $9 "fixture: cleanup-only uninstaller; incoming R6 explicitly seeded1 (no caller proof)$\r$\n"
  System::Call 'kernel32::GetTickCount() i .r0'
  StrCpy $FixtureStarted $0
  Call un.StopDesktopHelper
  Call un.RecordCleanup
  ${If} $R5 != "1"
    FileWrite $9 "fixture: uninstall mutation blocked$\r$\n"
    FileClose $9
    SetErrorLevel 1
    Quit
  ${EndIf}
  ; An absent-helper Delete is not the proof: delete a precreated ordinary marker only after
  ; the actual cleanup gate, and require that observable effect in the external Rust driver.
  ClearErrors
  ${If} ${FileExists} "$INSTDIR\summrise-helper.exe"
    Delete "$INSTDIR\summrise-helper.exe"
    ${If} ${Errors}
      FileClose $9
      SetErrorLevel 2
      Quit
    ${EndIf}
  ${EndIf}
  Delete "$INSTDIR\uninstall-mutation-marker.private"
  ${If} ${Errors}
    FileClose $9
    SetErrorLevel 2
    Quit
  ${EndIf}
  FileWrite $9 "fixture: post-guard private marker deletion completed$\r$\n"
  FileClose $9
SectionEnd
