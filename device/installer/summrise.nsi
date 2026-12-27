; Summrise Device Runtime — the Windows installer.
;
; Built by CI on windows-latest (NSIS ships there) and by hand with `makensis` elsewhere:
;   makensis -DVERSION=0.1.1 -DSOURCE=<dir with the binaries> \
;     -DDESKTOP_SOURCE=<dir with SummriseDesktop.exe and resources\app.asar> installer/summrise.nsi
;
; The wizard is MUI2, the same page set Tauri's Windows bundles use. The installer does NOT own the
; runtime's install logic: it copies the files and calls `summrise-launch --install-service`, which
; seeds the baseline from the signed sidecar, mints the install token, hardens the data directory
; and registers the service. One implementation, so an installer and a hand install cannot drift.
;
; **WHAT THE EXIT CODES MEAN.**
;
;   0  the files are installed and ${SERVICE} is RUNNING (the final check before SectionEnd);
;   1  the install did not finish; the log in %TEMP%\summrise-setup.log and, in silent mode, the
;      exit code carry the failure;
;   3  the setup found itself running under the installed supervisor (`SUMMRISE_SUPERVISED=1`, the
;      mark the launcher puts on the app, and `runs.exec` commands inherit) and handed the same
;      silent install to the one-shot ${RELAY_TASK} task instead of stopping the service from a
;      process whose stop would kill it. The task's run appends to the same log, and the log's
;      final `service: ${SERVICE} is RUNNING at the end of the install; exit 0` (or its exit-1
;      counterpart) is the install's real verdict. See RelaySupervisedSetup.

Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
; `HWND_BROADCAST` and `WM_SETTINGCHANGE` name the environment-change broadcast below.
!include "WinMessages.nsh"
; `StrStr` is how the upgrade proves the restarted app's `/api/health` reports its version, how the
; install proves the delimited PATH entry absent and reads the runner's `"removed":true`; `UnStrStr`
; is the uninstaller's copy of the same check, and `UnStrRep` is how the uninstaller takes the PATH
; entry back out.
!include "StrFunc.nsh"
${Using:StrFunc} StrStr
${Using:StrFunc} UnStrStr
${Using:StrFunc} UnStrRep

!ifndef VERSION
  !error "VERSION is required (-DVERSION=0.1.1)"
!endif
!ifndef SOURCE
  !error "SOURCE is required (-DSOURCE=<dir with summrise-launch.exe and the signed sidecar>)"
!endif
; The Electron desktop payload is required: the login Run entry and shortcuts start it, and the
; native helper has no owner without it.
!ifndef DESKTOP_SOURCE
  !error "DESKTOP_SOURCE is required (-DDESKTOP_SOURCE=<dir with SummriseDesktop.exe>)"
!endif
!ifndef PORT
  !define PORT "18080"
!endif
!ifndef SERVICE
  !define SERVICE "SummriseLaunch"
!endif
; The one-shot task a supervised silent setup hands itself to. It runs the same setup with
; `/S /RELAYED`; the Task Scheduler starts it outside the supervisor's job, so the service stop it
; performs cannot kill it.
!ifndef RELAY_TASK
  !define RELAY_TASK "SummriseSetupRelay"
!endif
!ifndef CHANNEL
  !define CHANNEL "stable"
!endif

!define PRODUCT "Summrise Device Runtime"
!define COMPANY "Summrise"

; Windows' file properties and the wizard's icon come from the installer, not from the shell:
; a signed release is the artifact an operator double-clicks, and "unknown publisher / no icon"
; was the first impression it gave.
!define MUI_ICON "assets\summrise.ico"
!define MUI_UNICON "assets\summrise.ico"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${PRODUCT}"
VIAddVersionKey "CompanyName" "${COMPANY}"
VIAddVersionKey "FileDescription" "Summrise device installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Summrise"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Summrise"
; The machine environment block: `Path` here is what a prompt opened after the setup inherits.
!define MACHINE_ENV "SYSTEM\CurrentControlSet\Control\Session Manager\Environment"
; **THE DATA ROOT IS UNDER THE INSTALLATION DIRECTORY.** New installs keep every durable device
; file under `<install>\data`; the launcher, helper and desktop read that path from the service
; argv / their own install directory. With `SetShellVarContext all`, `$APPDATA` is the machine's
; ProgramData, so `${LEGACY_DATA_DIR}` is the root every installer through 2.2.1 wrote. It is read
; only as the automatic migration source and removed only after the migrated service answers
; health (see the install section below); the uninstaller asks before deleting data.
!define DATA_DIR "$INSTDIR\data"
!define LEGACY_DATA_DIR "$APPDATA\Summrise"

; `WM_SETTINGCHANGE` with `lParam = "Environment"` is how a running Explorer tells new processes
; that the machine environment changed; without it a prompt opened after the setup keeps the old
; Path until a sign-out. Best effort: the send carries a 5 s timeout and its result is not checked,
; because a hung window must not turn a successful install or uninstall into a failure.
!macro BroadcastEnvironmentChange
  System::Call 'user32::SendMessageTimeoutW(i ${HWND_BROADCAST}, i ${WM_SETTINGCHANGE}, i 0, w "Environment", i 0, i 5000, i 0)'
!macroend

Name "${PRODUCT} ${VERSION}"
OutFile "SummriseSetup-${VERSION}-${CHANNEL}.exe"
; The compile-time default is named so `.onInit` can tell "the wizard's default" from "the operator
; chose /D=": the registry's existing root replaces the former, never the latter.
!define DEFAULT_INSTDIR "$PROGRAMFILES64\Summrise"
InstallDir "${DEFAULT_INSTDIR}"
InstallDirRegKey HKLM "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
BrandingText "${COMPANY}"

!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "Set up Summrise"
!define MUI_WELCOMEPAGE_TEXT "Install or update ${PRODUCT} ${VERSION} on this machine.$\r$\n$\r$\nThe device runs as a Windows service. An upgrade uses the existing install folder.$\r$\n$\r$\nChoose Next to review the destination."
!insertmacro MUI_PAGE_WELCOME
; A setup that found an install may not move it: the chosen root is checked on every leave of the
; directory page, before anything is written or stopped, and again at the section's first line for
; `/S` and `/D=` (which never draw a page).
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE CheckInstallRoot
!define MUI_DIRECTORYPAGE_TEXT_TOP "Choose where to install Summrise.$\r$\nIf Summrise is already installed, keep its existing folder. Moving an install is not supported."
!define MUI_DIRECTORYPAGE_TEXT_DESTINATION "Install folder"
!insertmacro MUI_PAGE_DIRECTORY
!define MUI_PAGE_HEADER_TEXT "Installing Summrise"
!define MUI_PAGE_HEADER_SUBTEXT "Setup checks the runtime and service before reporting completion."
!define MUI_INSTFILESPAGE_FINISHHEADER_TEXT "Summrise setup complete"
!define MUI_INSTFILESPAGE_FINISHHEADER_SUBTEXT "The runtime is installed and the service is running."
!define MUI_INSTFILESPAGE_ABORTHEADER_TEXT "Summrise setup did not complete"
!define MUI_INSTFILESPAGE_ABORTHEADER_SUBTEXT "Review the details below. Setup log: $TEMP\summrise-setup.log"
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "Summrise is installed"
!define MUI_FINISHPAGE_TEXT "${PRODUCT} ${VERSION} is installed and the device service is running.$\r$\n$\r$\nNext: Summrise opens on this machine's local page. Choose Use this machine only, Create a group, or Join a group.$\r$\nReopen it any time from the tray: Summrise -> Open Summrise.$\r$\nTo add another machine: open Add machine in the group for a join address and one-time code, then choose Join a group on that machine.$\r$\n$\r$\nSetup log:$\r$\n$TEMP\summrise-setup.log$\r$\n$\r$\nChoose Finish to close setup."
!insertmacro MUI_PAGE_FINISH
!define MUI_UNCONFIRMPAGE_TEXT_TOP "Remove Summrise from this machine.$\r$\nThe device service and program files will be removed. A separate prompt lets you choose whether to delete device data."
!define MUI_UNCONFIRMPAGE_TEXT_LOCATION "Program folder"
!insertmacro MUI_UNPAGE_CONFIRM
!define MUI_PAGE_HEADER_TEXT "Removing Summrise"
!define MUI_PAGE_HEADER_SUBTEXT "Removing the device service and program files."
!define MUI_UNINSTFILESPAGE_FINISHHEADER_TEXT "Summrise removal finished"
!define MUI_UNINSTFILESPAGE_FINISHHEADER_SUBTEXT "Review the details below. Uninstall log: $TEMP\summrise-uninstall.log"
!define MUI_UNINSTFILESPAGE_ABORTHEADER_TEXT "Summrise removal did not complete"
!define MUI_UNINSTFILESPAGE_ABORTHEADER_SUBTEXT "Review the details below. Uninstall log: $TEMP\summrise-uninstall.log"
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; The existing install's root, from the uninstall entry the runtime writes. A 32-bit NSIS reads the
; 32-bit view by default while the entry lives in the 64-bit one, so `SetRegView 64` before the read
; is not optional: without it this finds nothing and the guard passes on a machine that has an
; install.
;
; `$R9` is the existing root, or "" when there is none.
Function CheckInstallRoot
  SetRegView 64
  ReadRegStr $R9 HKLM "${UNINST_KEY}" "InstallLocation"
  ${If} $R9 == ""
    Return
  ${EndIf}
  ; Windows paths are case-insensitive (`StrCmp` is), and one spelling may carry a trailing
  ; backslash while the other does not. Each comparison that matches jumps past the refusal.
  StrCmp "$INSTDIR" "$R9" equal
  StrCmp "$INSTDIR\" "$R9" equal
  StrCmp "$INSTDIR" "$R9\" equal
  StrCmp "$INSTDIR\" "$R9\" equal
  ; **A DIFFERENT ROOT IS REFUSED BEFORE THE FIRST WRITE OR STOP.** The default is the existing
  ; root; a move is not supported. A silent setup has nobody to click OK, so it reports through the
  ; exit code instead of a box that would hang it.
  SetErrorLevel 1
  ${IfNot} ${Silent}
    MessageBox MB_ICONSTOP "Summrise is already installed in:$\r$\n$R9$\r$\n$\r$\nSetup cannot move it to:$\r$\n$INSTDIR$\r$\n$\r$\nRun setup again using the existing folder (the default)."
  ${EndIf}
  Quit
  equal:
FunctionEnd

; **THE INIT PATH TOUCHES NOTHING THAT IS RUNNING.** It used to stop the service and kill the
; device here, before the directory page and before the setup had checked anything. A second-root
; attempt on a working machine therefore stopped the working service first, and a setup that then
; failed left it stopped. The only thing this function may do to an existing install is read its
; root (and seed the default from it): the stop belongs in the section, after the new generation is
; staged and proven.
Function .onInit
  SetRegView 64
  ; **THE RELAY'S OWN RUN TAKES ITS TRIGGER BACK FIRST.** This process IS the one-shot task; an
  ; onstart task left registered would run the install again at every boot. It is deleted before
  ; the root check, because a check that refuses this run must not leave the task behind either.
  ; A running task can be deleted (measured 2026-11-07: the instance keeps running).
  ;
  ; The existing root is resolved first: the relay is registered without `/D=`, so a relayed
  ; run's install root is the uninstall entry's `InstallLocation`, and that is where the setup
  ; that registered the relay extracted the ops runner. The Task Scheduler API unregister is
  ; locale-independent and `--if-present` makes an absent task exit 0. When no runner exists (for
  ; example an operator running `/RELAYED` by hand on a clean machine) this is skipped: the
  ; section extracts the runner and the dormant sweep below removes the stale task.
  ${StrStr} $R3 "$CMDLINE" "/RELAYED"
  ReadRegStr $R9 HKLM "${UNINST_KEY}" "InstallLocation"
  ${If} $R9 != ""
    ; `InstallDirRegKey` reads the 32-bit view on a 32-bit NSIS and so does not seed a custom root
    ; on a 64-bit machine. Seed it here — but only while the wizard still holds the compile-time
    ; default: an explicit `/D=` is the operator's choice and the check below refuses it, rather
    ; than silently replacing it.
    ${If} $INSTDIR == "${DEFAULT_INSTDIR}"
      StrCpy $INSTDIR "$R9"
    ${EndIf}
  ${EndIf}
  StrCpy $R1 "skipped"
  StrCpy $R2 ""
  ${If} $R3 != ""
    ${If} ${FileExists} "$INSTDIR\summrise-ops.exe"
      ; `--if-present` is exit 0 for healthy remove/absent; a real failure is non-zero and would
      ; leave the boot-time task that just started this run, so refuse before doing any work.
      nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name ${RELAY_TASK} --if-present'
      Pop $R1
      Pop $R2
      ${If} $R1 != "0"
        FileOpen $6 "$TEMP\summrise-setup.log" a
        FileWrite $6 "onInit: could not take back ${RELAY_TASK} (exit $R1); refusing to leave a boot-time repeat install: $R2$\r$\n"
        FileClose $6
        ${IfNot} ${Silent}
          MessageBox MB_ICONSTOP "Summrise could not take back its one-shot setup task (exit $R1); refusing to leave a boot-time repeat install.$\r$\n$\r$\n$R2"
        ${EndIf}
        SetErrorLevel 1
        Quit
      ${EndIf}
    ${Else}
      StrCpy $R1 "runner-missing"
    ${EndIf}
  ${EndIf}
  Call CheckInstallRoot
  ; DIAGNOSTIC: a setup that exits 0 without touching anything is the hardest failure to see from
  ; the outside, so the init path leaves a trace next to the install log.
  ;
  ; **THE RELAYED RUN APPENDS TO THE FIRST RUN'S LOG.** One install, two processes: the supervised
  ; setup that handed itself off (exit 3) writes the header, and the task's run writes the stop, the
  ; copy, the start and the verdict. Truncating here would erase the hand-off that explains why the
  ; first process returned before anything was installed.
  ${If} $R3 == ""
    FileOpen $6 "$TEMP\summrise-setup.log" w
    FileWrite $6 "onInit start (${VERSION}, port ${PORT}) install=$INSTDIR existing=$R9 relayed=0 relay-unregister=$R1$\r$\n"
  ${Else}
    ; The setup that handed itself off is still writing its last line and its caller is still
    ; collecting the answer: let it exit before this run appends to the same log and before
    ; anything here can stop the service. The hand-off's two log lines follow its `task start`,
    ; so this is milliseconds of real work behind a deliberately generous wait.
    Sleep 3000
    FileOpen $6 "$TEMP\summrise-setup.log" a
    FileWrite $6 "onInit start (${VERSION}, port ${PORT}) install=$INSTDIR existing=$R9 relayed=1 relay-unregister=$R1$\r$\n"
  ${EndIf}
  FileClose $6
FunctionEnd

; Stop what is running so its images can be replaced. **CALLED ONLY AFTER THE NEW GENERATION IS
; STAGED AND PROVEN** (or on a first install, where there is nothing to stop): an upgrade that
; cannot prove its candidate must leave the old service serving.
;
; `$R6` is "0" when runtime/desktop cleanup was not verified — the caller aborts before replacing
; root payload images — else "1". `$6` must be the open setup log.
!include "runtime-stop.nsh"

; **THE SERVICE IS THE INSTALL'S VERDICT, NOT ITS SIDE EFFECT.** A setup that ends with
; `${SERVICE}` stopped has installed files and no product: `/S` has no window in which to notice,
; and its caller sees only the exit code. Start it when it is not running, wait for the SCM's
; observable state (bounded), and leave the answer in `$R7`:
;
;   $R7 = "1"  the service reported RUNNING before the wait ran out
;   $R7 = "0"  it did not; `$R2` is the number of start attempts and `$1` the last output
;
; Seeking RUNNING in the SCM rather than trusting a start's exit code is deliberate: an SCM start
; can be accepted and still fail, and a service that is not serving is not RUNNING. `service
; ensure-running` starts a stopped service and answers 0 only when the SCM reports RUNNING (exit 3
; absent, 4 failure/timeout), so no localized `sc query` text is parsed. `$6` must be the open setup
; log. This clobbers `$0`, `$1`, `$R2`, `$R7` and writes `$R2` (the attempt count) and `$R7`
; ("1" running, "0" not). A caller that needs a previous `$0`/`$1` must save them first.
Function EnsureServiceRunning
  StrCpy $R7 "0"
  StrCpy $R2 0
  ${Do}
    IntOp $R2 $R2 + 1
    nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" service ensure-running --name ${SERVICE} --timeout-ms 1000'
    Pop $0
    Pop $1
    ${If} $0 == "0"
      StrCpy $R7 "1"
      ${ExitDo}
    ${EndIf}
    FileWrite $6 "service: ensure-running attempt $R2: exit $0 $1$\r$\n"
    ${If} $R2 >= 15
      ${ExitDo}
    ${EndIf}
    Sleep 1000
  ${Loop}
FunctionEnd

; **A SETUP THAT RUNS UNDER THE SUPERVISOR MAY NOT STOP IT ITSELF.** The supervisor assigns the app
; to a kill-on-close job, so every process the app starts is in that job unless the job carries
; `SILENT_BREAKAWAY_OK`; `sc stop` makes the supervisor exit, closing the job, which terminates the
; app — and, on a launcher that predates the breakaway flag, the setup waiting in the stop loop with
; it. The job was created by the launcher that is *already installed*: an upgrade cannot be
; protected by flags in the launcher the upgrade is installing. Two things follow, and the
; measurement is unambiguous (DESKTOP-9VH92BJ, 2026-11-07, `SummriseSetup-0.3.288.exe /S` through
; `runs.exec`): the setup's log stopped at `stop: sc stop: exit 0` and the next line ("launcher
; waited out") was never written, because the job killed it there; the hub entry's `runs.exec` call
; answered `{"error":"device disconnected"}` because the same stop kills the app that hosts it; and
; the service stayed stopped until an operator started it. A setup that does not stop the service
; cannot be killed by that stop, so a supervised silent upgrade hands the same silent install to a
; one-shot SYSTEM task — the Task Scheduler starts it outside the job — and returns exit 3.
;
; `$R8` must be the install mode (`"0"` is a first install: there is no service to stop and nothing
; to hand off) and `$6` the open setup log. The verdict is left in `$R3`:
;
;   $R3 = "1"   a task was created and started; the caller must exit 3
;   $R3 = "-1"  the task could not be created or started; nothing has been stopped or written
;   $R3 = "0"   no relay is needed; continue in this process
;
; This clobbers `$0`, `$1`, `$R0` and `$R3`.
Function RelaySupervisedSetup
  StrCpy $R3 "0"
  ; Silent is the case this exists for: `runs.exec` has no window to notice a stopped service, and
  ; the caller sees only the exit code. An interactive wizard started from the machine's own desktop
  ; is not under the supervisor at all; one started inside a device session keeps its old behaviour
  ; rather than vanishing after the welcome page.
  ${IfNot} ${Silent}
    Return
  ${EndIf}
  ; The launcher sets this for the app it supervises; a command the app runs inherits the app's
  ; environment, so a `runs.exec` PowerShell and the setup it starts both carry it (measured
  ; 2026-11-07: `SUPERVISED=[1]` in a runs.exec child).
  ReadEnvStr $0 "SUMMRISE_SUPERVISED"
  ${If} $0 != "1"
    Return
  ${EndIf}
  ; The relayed run is outside the job by construction and must not relay again.
  ${StrStr} $0 "$CMDLINE" "/RELAYED"
  ${If} $0 != ""
    Return
  ${EndIf}
  ; A first install has no SummriseLaunch to stop (StopRuntime skips an unregistered service), so
  ; the stop cannot kill anything and the install continues in this process.
  ${If} $R8 == "0"
    Return
  ${EndIf}
  ; The relay exists for the stop; a service that is not RUNNING will not be stopped by it. The
  ; ops runner reports the SCM state as lowercase JSON (`"state":"running"`), which is the same
  ; fact StopRuntime acts on and is independent of the machine language.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" service status --name ${SERVICE}'
  Pop $0
  Pop $1
  ${If} $0 != "0"
    FileWrite $6 "relay: service status failed ($0); there is no stop to hand off; continuing in this process$\r$\n"
    Return
  ${EndIf}
  ${StrStr} $R0 "$1" "$\"state$\":$\"running$\""
  ${If} $R0 == ""
    FileWrite $6 "relay: ${SERVICE} is not RUNNING; there is no stop to hand off; continuing in this process$\r$\n"
    Return
  ${EndIf}
  FileWrite $6 "relay: this setup is inside the supervisor's job (SUMMRISE_SUPERVISED=1); handing the stop-based install to ${RELAY_TASK}$\r$\n"
  ; The same command line the operator gave: silent and the marker. There is no `/D=`: the install
  ; root comes from the uninstall entry's `InstallLocation`, which CheckInstallRoot has already
  ; proven equal. C5e retired installer auto-enrolment; onboarding is the local page's
  ; (Use this machine only / Create a group / Join a group).
  ; **THE TASK ACTION IS THE SETUP EXECUTABLE WITH LITERAL ARGV.** The Task Scheduler API stores
  ; Path and Arguments as separate fields, so a setup path with a space cannot be split at the
  ; first space the way the old `schtasks` `/tr` string was; `--arg` values are joined by the
  ; runner with standard Windows argv quoting. `/S /RELAYED` are the same two argv tokens the old
  ; wrapper carried.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task register --name ${RELAY_TASK} --exe "$EXEDIR\$EXEFILE" --arg /S --arg /RELAYED --principal system --run-level highest --trigger onstart --replace'
  Pop $0
  Pop $1
  FileWrite $6 "relay: task register: exit $0 $1$\r$\n"
  ${If} $0 != "0"
    StrCpy $R3 "-1"
    Return
  ${EndIf}
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task start --name ${RELAY_TASK}'
  Pop $0
  Pop $1
  FileWrite $6 "relay: task start: exit $0 $1$\r$\n"
  ${If} $0 != "0"
    ; A created but unstarted task would complete the install at the next boot, after this setup
    ; reported failure; take it back so the report is true.
    nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name ${RELAY_TASK} --if-present'
    Pop $0
    Pop $1
    FileWrite $6 "relay: task take-back: exit $0 $1$\r$\n"
    StrCpy $R3 "-1"
    Return
  ${EndIf}
  StrCpy $R3 "1"
  FileWrite $6 "relay: ${RELAY_TASK} is running; this setup exits 3 before the first write or stop. Its run appends to this log: the last 'service:' line it writes is the install's verdict$\r$\n"
FunctionEnd

; **SEVEN READY TASKS POINT AT A TREE THAT NO LONGER EXISTS.** The 2.0.10 install found
; `SummriseSetup048`..`053` and `SummriseInstallOnce` registered with one past trigger, all naming
; the retired install tree no release has written since the layout moved. They can never run again,
; and the installer owns task registration, so it owns their removal. It never created them and
; never will: this function only deletes them, by exact name. An absent task is the normal case,
; and a deletion the machine refuses is written to the log and skipped — debris is not a reason to
; fail an install. `SummriseRepair` and `SummriseShellStart` are the install's own and are not
; debris; the supervised hand-off one-shot is swept too, in case a failed run left it behind.
; `$6` must be the open setup log.
Function RemoveDormantSetupTasks
  StrCpy $R9 "SummriseSetup048"
  Call RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseSetup049"
  Call RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseSetup050"
  Call RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseSetup051"
  Call RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseSetup052"
  Call RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseSetup053"
  Call RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseInstallOnce"
  Call RemoveOneDormantSetupTask
  StrCpy $R9 "${RELAY_TASK}"
  Call RemoveOneDormantSetupTask
FunctionEnd

; One task from the list above: `$R9` is its exact name and `$6` the open setup log. `--if-present`
; turns an absent task into success (exit 0, `"removed":false`), so the log can still tell the
; normal absent case from a removal. A real delete failure is non-zero and leaves a line naming the
; exit and the runner's output; the caller continues (debris is never fatal).
Function RemoveOneDormantSetupTask
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name "$R9" --if-present'
  Pop $0
  Pop $1
  ${If} $0 == "0"
    ${StrStr} $R0 "$1" "$\"removed$\":true"
    ${If} $R0 != ""
      FileWrite $6 "dormant setup task: $R9 removed$\r$\n"
    ${Else}
      FileWrite $6 "dormant setup task: $R9 not registered$\r$\n"
    ${EndIf}
  ${Else}
    FileWrite $6 "dormant setup task: $R9 remove failed ($0)$\r$\n"
    FileWrite $6 "$1$\r$\n"
  ${EndIf}
FunctionEnd

Section "Summrise runtime" SecRuntime
  SectionIn RO
  SetShellVarContext all
  ; NSIS is a 32-bit process: without this, HKLM writes land under WOW6432Node and the
  ; "Apps & features" entry is the 32-bit one, not the machine's.
  SetRegView 64
  ; The page's leave check covers the wizard; this covers `/S` and `/D=`, and it is the first thing
  ; the section does, before the first write or stop.
  Call CheckInstallRoot
  FileOpen $6 "$TEMP\summrise-setup.log" a
  FileWrite $6 "section: install to $INSTDIR$\r$\n"

  ; **WHAT THIS SETUP FOUND.** The uninstall entry is the product's "an install is here" fact; the
  ; tree is checked too because a registry entry whose files are gone is a first install, not an
  ; upgrade. Mode 0 = first install, 1 = pre-versioned install, 2 = versioned install.
  ReadRegStr $R9 HKLM "${UNINST_KEY}" "InstallLocation"
  StrCpy $R8 "0"
  ${If} $R9 != ""
  ${AndIf} ${FileExists} "$INSTDIR\summrise-launch.exe"
    StrCpy $R8 "1"
  ${EndIf}
  ${If} ${FileExists} "$INSTDIR\current.txt"
    StrCpy $R8 "2"
  ${EndIf}
  FileWrite $6 "found: mode $R8 (0 first install, 1 pre-versioned install, 2 versioned install)$\r$\n"

  ; **A PERIODIC REPAIR, because losing the service is a state nothing inside the machine can leave:
  ; the process that would rebuild it IS the service.** Two incidents made this: a failed install
  ; removed it once and left the device unreachable until someone walked to it (DESKTOP-CPH4KB2,
  ; 2026-10-28), and on 2026-10-29 the service sat stopped for four hours while the hub entry answered
  ; `device reconnecting` — Windows restarts a service that FAILS three times and then stops trying,
  ; and a service that stopped without failing is not restarted at all. The task runs every five
  ; minutes: it starts the service when it is registered but not running, and re-registers it when
  ; it is gone.
  ;
  ; **IT IS REGISTERED BEFORE ANYTHING THAT CAN END THIS SETUP, AND THAT ORDER IS THE FIX.** The
  ; registration used to sit after the copy and the uninstall entry. An existing install whose setup
  ; ended earlier therefore kept its previous registration: the 9VH's 0.3.288 `/S` log ends at
  ; `stop: sc stop: exit 0` (the supervised stop killed the setup before its next line), and the
  ; 0.3.279 registration — `Command=C:\Program` + `Arguments=Files\Summrise\repair.cmd`, last
  ; result 0x80070002 — survived two releases on DESKTOP-9VH92BJ. **A REPAIR TASK THAT CANNOT START
  ; IS WORSE THAN NONE**: it is the safety net the five-minute repair exists for, so it has to be
  ; right the moment the stop begins, not after the last step that might not run. The runner
  ; extraction and the task now precede the hand-off, the stop and every abort those can take; a
  ; relayed run registers it twice, which `repair register` (an upsert) makes harmless.
  ;
  ; THE COST IS STATED WHERE IT IS FELT: a deliberate stop is undone within five minutes. Someone
  ; taking the machine down on purpose disables `SummriseRepair` in Task Scheduler first — the
  ; runner leaves a matching disabled task alone, so an intentional stop is not re-enabled — and
  ; re-enables it afterwards.
  ;
  ; **THE OPS RUNNER LANDS BEFORE THE REPAIR TASK AND BEFORE ANY STOP OR HAND-OFF.** `repair
  ; register` points `SummriseRepair` at `<install>\summrise-ops.exe`; the file has to exist before
  ; the task does, as `repair.cmd` did before. `File` does not create its directory, and a first
  ; install has no `$INSTDIR` yet; creating it here writes nothing a running product owns (images
  ; are copied later, after the stop).
  ;
  ; An upgrade from a Summrise that already uses the runner can have a five-minute repair tick
  ; executing `summrise-ops.exe` while this copy replaces it. Wait for that tick (and its process)
  ; to finish first; if it is still running after the wait, stop it — the registration right below
  ; re-establishes the repair path with the new runner. A 2.2.15 install has no runner, and its
  ; repair task runs `repair.cmd`, not this image, so the rewrite is never blocked by it.
  CreateDirectory "$INSTDIR"
  ${If} ${FileExists} "$INSTDIR\summrise-ops.exe"
    nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task wait --name SummriseRepair --timeout-ms 5000'
    Pop $0
    Pop $1
    FileWrite $6 "ops: older repair tick wait: exit $0$\r$\n"
    nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" proc wait --name summrise-ops.exe --gone --install "$INSTDIR" --timeout-ms 5000'
    Pop $0
    Pop $1
    FileWrite $6 "ops: older runner wait: exit $0$\r$\n"
    ${If} $0 != "0"
      nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" proc kill --name summrise-ops.exe --install "$INSTDIR"'
      Pop $0
      Pop $1
      FileWrite $6 "ops: older runner kill: exit $0$\r$\n"
      nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" proc wait --name summrise-ops.exe --gone --install "$INSTDIR" --timeout-ms 5000'
      Pop $0
      Pop $1
      FileWrite $6 "ops: older runner wait after kill: exit $0$\r$\n"
    ${EndIf}
  ${EndIf}
  SetOutPath "$INSTDIR"
  ClearErrors
  File /oname=summrise-ops.exe "${SOURCE}\summrise-ops.exe"
  ${If} ${Errors}
  ${OrIfNot} ${FileExists} "$INSTDIR\summrise-ops.exe"
    FileWrite $6 "ops: summrise-ops.exe could not be written; refusing to register the repair task$\r$\n"
    FileClose $6
    SetErrorLevel 1
    Abort
  ${EndIf}
  ; "1" records that the early copy landed; the final payload copy may keep these bytes if a repair
  ; tick still holds the runner open (see the copy below).
  StrCpy $R1 "1"
  ; **THE REPAIR TASK IS THE RUNNER'S `repair` SUBCOMMAND.** `repair register` creates or rewrites
  ; `SummriseRepair` to Path `<install>\summrise-ops.exe` and Arguments `repair --install ...
  ; --data ... --port ... --migrate-from ... --seed-sidecar ...`; the 5-minute trigger, SYSTEM,
  ; highest level and the decision to leave a matching task (even a disabled one) alone are the
  ; runner's Task Scheduler job, and a stale `repair.cmd` action is replaced. No `repair.cmd` is
  ; written. `--migrate-from` is the legacy data root the old `repair.cmd` passed: a tick during a
  ; legacy upgrade must not run the launcher without it and mint a fresh token before migration.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" repair register --install "$INSTDIR" --data "${DATA_DIR}" --port ${PORT} --migrate-from "${LEGACY_DATA_DIR}" --seed-sidecar "$INSTDIR\summrise-device.sidecar.json"'
  Pop $0
  ; No reopen here: `$6` is the section's log handle, still open. Reopening it overwrote the handle
  ; and the `FileClose` after the line closed the log for the rest of the section, which is why the
  ; install-service, install-version and health lines below never reached the file an operator reads.
  Pop $1
  FileWrite $6 "repair task: exit $0 $1$\r$\n"
  ; The old cmd shims are retired once no task points at them. Only remove them after the repair
  ; registration succeeded: if it failed, an existing `SummriseRepair` -> `repair.cmd` stays a
  ; working safety net instead of being left pointing at a deleted file (uninstall still removes
  ; both).
  ${If} $0 == "0"
    Delete "$INSTDIR\repair.cmd"
    Delete "$INSTDIR\start-shell.cmd"
  ${Else}
    FileWrite $6 "repair task: registration failed; keeping any existing repair.cmd/start-shell.cmd$\r$\n"
  ${EndIf}

  ; **THE HAND-OFF COMES BEFORE THE FIRST IMAGE REPLACEMENT OR STOP.** A silent setup started under
  ; the running supervisor cannot stop that supervisor: the stop kills the app that hosts the
  ; caller's `runs.exec` (its answer is lost) and, on a launcher without the child-job breakaway,
  ; this setup too (the service is then left stopped). The task it starts is outside the job and
  ; appends its own install to the same log. Apart from the early `summrise-ops.exe` extraction
  ; and the repair-task registration above (the runner is not a running image at this point; an
  ; older tick is waited out before the copy), nothing above this line has replaced an image or
  ; touched the service; a failed hand-off therefore reports and aborts with the running product
  ; untouched.
  Call RelaySupervisedSetup
  ${If} $R3 == "1"
    FileClose $6
    SetErrorLevel 3
    Quit
  ${EndIf}
  ${If} $R3 == "-1"
    FileWrite $6 "relay: ${RELAY_TASK} could not be started; no image was written and ${SERVICE} was not stopped$\r$\n"
    FileClose $6
    SetErrorLevel 1
    Abort
  ${EndIf}

  ; **THE DEBRIS THE OLD TREE LEFT IS SWEPT BEFORE ANY IMAGE OR STOP.** Seven dormant setup tasks
  ; still point into an install tree that no longer exists; they are Ready with one past trigger and
  ; can never succeed. The sweep is by exact name, idempotent, and logged, never fatal: one task the
  ; machine refuses to delete must not fail an install that is otherwise useful. It runs after the
  ; hand-off branch above, so a relayed run has already exited before this process could touch the
  ; task list, and before the first write or stop. The repair and shell-start tasks are the install's
  ; own, not debris, and the uninstaller keeps its explicit removal of the hand-off task.
  Call RemoveDormantSetupTasks

  ; **THE EVENT TASK IS A SECOND OWNER, AND IT IS DELETED BEFORE ANY IMAGE OR STOP.** An older
  ; full-tray shell registered `SummriseShellOnReconnect` itself on every normal run; the current
  ; shell does not. A session reconnect starts that tray next to the Electron login Run entry,
  ; which is the second owner this round retires. The login Run entry is the one automatic surface;
  ; the task is removed here, after the relay hand-off and before the first image replacement or
  ; service stop, so a failure leaves the running product untouched.
  ;
  ; A TASK THAT CANNOT BE DELETED IS AN ABORT, NOT A WARNING. Continuing would install the new tree
  ; and leave the next RDP reconnect starting a tray this install claims to have removed. An absent
  ; task is the normal first-install path and is logged, not an error. The legacy one-shot tasks
  ; `SummriseShell` and `SummriseShellNow` are not created or deleted by this installer; the copies
  ; found on the reference device were removed in Round 10.
  ; `task unregister --if-present` is exit 0 for both "removed" and "absent"; the runner's JSON
  ; says which (`"removed":true`), so the log keeps the two cases apart. A real delete failure is
  ; non-zero and aborts: continuing would leave the next reconnect starting a second owner.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name SummriseShellOnReconnect --if-present'
  Pop $0
  Pop $1
  ${If} $0 == "0"
    ${StrStr} $R0 "$1" "$\"removed$\":true"
    ${If} $R0 != ""
      FileWrite $6 "reconnect task: removed$\r$\n"
    ${Else}
      FileWrite $6 "reconnect task: not registered$\r$\n"
    ${EndIf}
  ${Else}
    FileWrite $6 "reconnect task: remove failed; refusing to install a second owner$\r$\n$1$\r$\n"
    FileClose $6
    SetErrorLevel 1
    Abort
  ${EndIf}

  ; **THE OLD LOGIN TASK IS A SECOND OWNER.** An earlier Electron install registered
  ; `SummriseDesktop` at login; the login Run entry (`SummriseShell`) is the one automatic surface
  ; now, and leaving this task would start a second owner at the next sign-in. Query first, delete
  ; when present, and abort on a failed delete rather than leaving a second starter behind. An
  ; absent task is the normal first-install path and is logged, not an error. Any legacy Run value
  ; under the old name is removed too; the value name this setup maintains is `SummriseShell`.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name SummriseDesktop --if-present'
  Pop $0
  Pop $1
  ${If} $0 == "0"
    ${StrStr} $R0 "$1" "$\"removed$\":true"
    ${If} $R0 != ""
      FileWrite $6 "desktop task: removed$\r$\n"
    ${Else}
      FileWrite $6 "desktop task: not registered$\r$\n"
    ${EndIf}
  ${Else}
    FileWrite $6 "desktop task: remove failed; refusing to install a second owner$\r$\n$1$\r$\n"
    FileClose $6
    SetErrorLevel 1
    Abort
  ${EndIf}
  DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "SummriseDesktop"

  ; **THE PUBLIC POINTER DIRECTORY HAS THE ONE NARROW ACL THE HELPER NEEDS.** `helper.token` and
  ; `device.port` are per-boot pointers for the logged-in helper/desktop (the durable data root
  ; `<install>\data` is SYSTEM/Administrators only). Pin the directory to SYSTEM/Administrators
  ; full and BUILTIN\Users read+execute, removing inherited entries, so a token is never
  ; world-readable or user-writable. This runs before any image is replaced or the service is
  ; stopped: a failure leaves the running product untouched.
  ;
  ; The `helper-pointers` profile pins the directory ONLY (protected DACL: SYSTEM and
  ; Administrators full, Users read+execute, all inheritable `(OI)(CI)`). It never applies the
  ; inherited-removal ACL recursively to leaf files: on a file the inheritable grants are not
  ; valid and `device.port`/`helper.token` would get an EMPTY protected DACL (even SYSTEM is
  ; denied), and the runtime rewrites those files in place, preserving the broken DACL. The stale
  ; per-boot files are deleted after StopRuntime below, so the restarted device creates fresh
  ; files that inherit the directory's pinned ACEs.
  CreateDirectory "$APPDATA\SummriseHelper"
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" acl apply --path "$APPDATA\SummriseHelper" --profile helper-pointers'
  Pop $0
  Pop $1
  FileWrite $6 "pointer-acl: exit $0$\r$\n$1$\r$\n"
  ${If} $0 != "0"
    FileWrite $6 "pointer-acl: could not pin the public pointer directory ACL; refusing to leave a user-writable helper token directory$\r$\n"
    FileClose $6
    SetErrorLevel 1
    ${IfNot} ${Silent}
      MessageBox MB_ICONSTOP "Setup could not protect $APPDATA\SummriseHelper for the helper pointer files (acl apply exit $0).$\r$\n$\r$\n$1$\r$\n$\r$\nSetup log:$\r$\n$TEMP\summrise-setup.log"
    ${EndIf}
    Abort
  ${EndIf}

  ; **STAGE AND PROVE BEFORE ANY STOP.** An existing install's new generation goes into its own
  ; `versions\<version>\` directory — a new path, so nothing running is touched — and
  ; `--install-version` starts it on a scratch port with a copy of the data directory, requires two
  ; matching `/api/health` answers, and only then moves `current.txt`. A failure here leaves the old
  ; generation serving and the pointer untouched.
  ${If} $R8 != "0"
    ; **THE UPGRADE PROBE READS THE DATA THE INSTALL IS STILL USING.** Before the migration below
    ; that is the legacy ProgramData root; after it, `<install>\data`. A non-empty `<install>\data`
    ; wins (the install is already on the new layout); otherwise the legacy root when present;
    ; otherwise the new path (the launcher reports the missing data cleanly).
    StrCpy $R2 "${DATA_DIR}"
    ${IfNot} ${FileExists} "$INSTDIR\data\*.*"
      ${If} ${FileExists} "${LEGACY_DATA_DIR}\*.*"
        StrCpy $R2 "${LEGACY_DATA_DIR}"
      ${EndIf}
    ${EndIf}
    FileWrite $6 "upgrade: probe data $R2$\r$\n"
    FileWrite $6 "upgrade: staging versions\${VERSION}$\r$\n"
    ; A version directory is immutable once named. Copy only what is missing: an existing binary is
    ; never overwritten (the launcher refuses different bytes), and a half-written directory left by
    ; a crash can still be completed.
    CreateDirectory "$INSTDIR\versions\${VERSION}"
    ${IfNot} ${FileExists} "$INSTDIR\versions\${VERSION}\summrise-device.exe"
      SetOutPath "$INSTDIR\versions\${VERSION}"
      File /oname=summrise-device.exe "${SOURCE}\summrise-device.exe"
      SetOutPath "$INSTDIR"
    ${EndIf}
    ${IfNot} ${FileExists} "$INSTDIR\versions\${VERSION}\summrise-device.json"
      SetOutPath "$INSTDIR\versions\${VERSION}"
      File /oname=summrise-device.json "${SOURCE}\summrise-device.sidecar.json"
      SetOutPath "$INSTDIR"
    ${EndIf}
    ; **PROVE WITH THE NEW LAUNCHER, NOT THE INSTALLED ONE.** An install from 0.3.275/0.3.276 has a
    ; launcher whose `--install-version` accepts only the release key; the setup's sidecar is the
    ; first generation's, signed with the launcher key, so the installed launcher would refuse its
    ; own upgrade. The new launcher is copied beside the install instead: creating a new image is
    ; safe while the service runs, overwriting the running one is not. It is removed once the
    ; pointer has moved (and on failure).
    SetOutPath "$INSTDIR"
    File /oname=summrise-launch-${VERSION}.exe "${SOURCE}\summrise-launch.exe"
    SetOutPath "$INSTDIR"
    nsExec::ExecToStack '"$INSTDIR\summrise-launch-${VERSION}.exe" --install-version "$INSTDIR\versions\${VERSION}" "$INSTDIR\versions\${VERSION}\summrise-device.json" --install "$INSTDIR" --data "$R2" --port ${PORT}'
    Pop $0
    Pop $1
    FileWrite $6 "install-version ${VERSION}: exit $0$\r$\n$1$\r$\n"
    ${If} $0 != "0"
      ; The launcher's contract: a failed probe or pointer move leaves `current.txt` exactly as it
      ; was, and nothing here has stopped the service. Report and abort; do not repair.
      FileWrite $6 "install-version failed; the service was not stopped and $INSTDIR\current.txt is untouched$\r$\n"
      Delete "$INSTDIR\summrise-launch-${VERSION}.exe"
      FileClose $6
      SetErrorLevel 1
      ${IfNot} ${Silent}
        MessageBox MB_ICONSTOP "Summrise ${VERSION} could not be staged and verified (launcher exit $0).$\r$\n$\r$\nThe service was not stopped and still serves the version it booted.$\r$\n$\r$\nReason:$\r$\n$1$\r$\n$\r$\nSetup log:$\r$\n$TEMP\summrise-setup.log"
      ${EndIf}
      Abort
    ${EndIf}
    Delete "$INSTDIR\summrise-launch-${VERSION}.exe"
    FileWrite $6 "install-version ${VERSION}: proven; $INSTDIR\current.txt names it$\r$\n"
    ${If} $R8 == "1"
      ; The pointer exists now, so the one-time migration below is not needed: this install is
      ; versioned and proven, and the stop below replaces its images.
      StrCpy $R8 "2"
    ${EndIf}
  ${EndIf}

  ; **THE STOP COMES AFTER THE PROOF, AND ONLY THEN.** A first install finds no service and the
  ; stop is skipped; a failed proof above never reaches this line.
  Call StopRuntime
  ${If} $R6 == "0"
    ; Runtime/desktop cleanup was not verified. Abort before replacing root payload images and
    ; independently recover the service: a failed cleanup must not also leave it down. If it
    ; reached STOPPED, this starts it again; if it is still stopping, the wait covers that.
    ; Silent mode has no dialog, so the log and exit code carry both cleanup and recovery facts.
    Call EnsureServiceRunning
    ${If} $R7 == "1"
      StrCpy $R4 "The ${SERVICE} service is running again."
    ${Else}
      StrCpy $R4 "The ${SERVICE} service is NOT running and $R2 start attempt(s) did not make it answer RUNNING."
    ${EndIf}
    FileWrite $6 "stop: runtime/desktop cleanup was not verified; root payload images were not replaced. $R4$\r$\n"
    FileClose $6
    SetErrorLevel 1
    ${IfNot} ${Silent}
      ${If} $R8 == "2"
        MessageBox MB_ICONSTOP "Runtime/desktop cleanup was not verified. Root payload images were not replaced.$\r$\n$\r$\n$R4$\r$\n$\r$\n$INSTDIR\current.txt already names ${VERSION}. The serving process uses the version it booted; the pointer can be rolled back with one write.$\r$\n$\r$\nSetup log:$\r$\n$TEMP\summrise-setup.log"
      ${Else}
        MessageBox MB_ICONSTOP "Runtime/desktop cleanup was not verified. Root payload images were not replaced.$\r$\n$\r$\n$R4$\r$\n$\r$\nSetup log:$\r$\n$TEMP\summrise-setup.log"
      ${EndIf}
    ${EndIf}
    Abort
  ${EndIf}
  ; **THE PER-BOOT POINTER FILES ARE RECREATED, NOT TRUNCATED IN PLACE.** Pin the directory above,
  ; wait for the old runtime to stop, then delete the old `device.port`/`helper.token`; the new
  ; device writes fresh files that inherit the pinned ACL. Rewriting existing files would keep
  ; whatever DACL an older installer left on them.
  Delete "$APPDATA\SummriseHelper\device.port"
  Delete "$APPDATA\SummriseHelper\helper.token"

  ; The flat-layout images, replaced only once the supervisor is down.
  SetOutPath "$INSTDIR"
  File /oname=summrise-launch.exe "${SOURCE}\summrise-launch.exe"
  File /oname=summrise-device.exe "${SOURCE}\summrise-device.exe"
  File /oname=summrise-helper.exe "${SOURCE}\summrise-helper.exe"
  ; **THE RUNNER IS REPLACED ONLY WHEN NO REPAIR TICK IS USING IT.** The early copy already wrote
  ; these same bytes. A firing five-minute tick holds `summrise-ops.exe` open, so wait for the tick
  ; and its process (the runner's proc wait excludes its own PID), then retry the rewrite once. If
  ; the file is still busy, the early-copied runner stays: it is the same new binary, and the
  ; early copy's success (`$R1`) was proven above.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task wait --name SummriseRepair --timeout-ms 5000'
  Pop $0
  Pop $1
  FileWrite $6 "ops: repair tick wait before payload copy: exit $0$\r$\n"
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" proc wait --name summrise-ops.exe --gone --install "$INSTDIR" --timeout-ms 5000'
  Pop $0
  Pop $1
  FileWrite $6 "ops: runner wait before payload copy: exit $0$\r$\n"
  ClearErrors
  File /oname=summrise-ops.exe "${SOURCE}\summrise-ops.exe"
  ${If} ${Errors}
    nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task wait --name SummriseRepair --timeout-ms 5000'
    Pop $0
    Pop $1
    nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" proc wait --name summrise-ops.exe --gone --install "$INSTDIR" --timeout-ms 5000'
    Pop $0
    Pop $1
    ClearErrors
    File /oname=summrise-ops.exe "${SOURCE}\summrise-ops.exe"
  ${EndIf}
  ${If} ${Errors}
  ${OrIfNot} ${FileExists} "$INSTDIR\summrise-ops.exe"
    ${If} $R1 == "1"
    ${AndIf} ${FileExists} "$INSTDIR\summrise-ops.exe"
      FileWrite $6 "ops: a repair tick still holds the runner; keeping the early-copied summrise-ops.exe (same bytes)$\r$\n"
    ${Else}
      FileWrite $6 "ops: summrise-ops.exe missing after copy; refusing incomplete install$\r$\n"
      FileClose $6
      SetErrorLevel 1
      Abort
    ${EndIf}
  ${EndIf}
  ${IfNot} ${FileExists} "$INSTDIR\summrise-helper.exe"
    FileWrite $6 "helper: missing after copy; refusing incomplete install$\r$\n"
    FileClose $6
    SetErrorLevel 1
    Abort
  ${EndIf}
  ; **THE RUST SHELL IS RETIRED; A STALE IMAGE FROM AN OLD INSTALL IS REMOVED.** `StopRuntime`
  ; already killed a running `summrise-shell.exe` (and any stale old tray loses the
  ; `Local\SummriseShell` lease to the Electron helper). Deleting the old image here means an
  ; upgrade from 2.0.x/P1 leaves no shell binary that could be started later; a clean install has
  ; nothing to delete. Nothing is copied here: the Electron desktop payload is the surface.
  Delete "$INSTDIR\summrise-shell.exe"
  ; **THE ELECTRON DESKTOP PAYLOAD IS THE SURFACE.** The
  ; desktop directory is replaced as a whole only after StopRuntime proved both `SummriseDesktop.exe`
  ; and `summrise-helper.exe` are gone and their images released (runtime-stop.nsh). Removing the old
  ; directory first prevents old and new DLLs/resources mixing across generations. The payload is
  ; copied from DESKTOP_SOURCE (the electron-builder `win-unpacked` tree: SummriseDesktop.exe +
  ; resources\app.asar), and the logged-in user needs RX on it — a payload the user cannot execute is
  ; a login that shows no tray/window, so an ACL failure aborts before any Run value or shortcut is
  ; written. The runtime guards below prove the executable and app.asar landed, not merely packaged.
  ; Guard the removal: a first install has no desktop directory, and RMDir on an absent path sets
  ; the error flag; only a failed removal of an existing tree is a refusal.
  IfFileExists "$INSTDIR\desktop\*.*" 0 desktop_old_tree_absent
    ClearErrors
    RMDir /r "$INSTDIR\desktop"
    ${If} ${Errors}
      FileWrite $6 "desktop payload: could not remove the old desktop directory; refusing to mix generations$\r$\n"
      FileClose $6
      SetErrorLevel 1
      Abort
    ${EndIf}
  desktop_old_tree_absent:
  SetOutPath "$INSTDIR\desktop"
  File /r "${DESKTOP_SOURCE}\*"
  ; The `desktop-read` profile grants Users `(OI)(CI)(RX)` on the payload in addition to
  ; SYSTEM/Administrators full, recursively inherited by the copied tree — the same requirement the
  ; old recursive grant met, applied through the Win32 ACL API instead of an external command.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" acl apply --path "$INSTDIR\desktop" --profile desktop-read'
  Pop $0
  Pop $1
  FileWrite $6 "desktop-acl: exit $0$\r$\n$1$\r$\n"
  ${If} $0 != "0"
    FileWrite $6 "desktop-acl: granting Users RX on the desktop payload failed; refusing to write Run/shortcuts$\r$\n"
    FileClose $6
    SetErrorLevel 1
    Abort
  ${EndIf}
  SetOutPath "$INSTDIR"
  ${IfNot} ${FileExists} "$INSTDIR\desktop\SummriseDesktop.exe"
    FileWrite $6 "desktop payload: desktop\SummriseDesktop.exe missing after copy; refusing incomplete install$\r$\n"
    FileClose $6
    SetErrorLevel 1
    Abort
  ${EndIf}
  ${IfNot} ${FileExists} "$INSTDIR\desktop\resources\app.asar"
    FileWrite $6 "desktop payload: desktop\resources\app.asar missing after copy; refusing incomplete install$\r$\n"
    FileClose $6
    SetErrorLevel 1
    Abort
  ${EndIf}
  FileWrite $6 "desktop payload: SummriseDesktop.exe and resources\app.asar present$\r$\n"
  ; **WEBVIEW2 IS INFORMATIONAL ONLY.** Electron carries its own Chromium, so the product has no
  ; WebView2 requirement. The setup no longer bundles Microsoft's Evergreen bootstrapper (the
  ; bootstrapper define is gone from CI/publish): it records the runtime state for the operator and
  ; leaves installation to Windows Update. The machine-wide runtime registers under WOW6432Node
  ; even on 64-bit Windows.
  ClearErrors
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${If} ${Errors}
    StrCpy $0 ""
  ${EndIf}
  ${If} $0 == ""
    FileWrite $6 "webview2 runtime: not registered; Electron carries its own Chromium (no WebView2 requirement)$\r$\n"
  ${Else}
    FileWrite $6 "webview2 runtime: '$0'$\r$\n"
  ${EndIf}
  File /oname=summrise-device.sidecar.json "${SOURCE}\summrise-device.sidecar.json"
  ; The browser is a product asset, not a machine prerequisite: a clean Windows machine with only
  ; Edge must still get the headless Chromium the browser capability drives. `current` is stable
  ; across upgrades; the pack's manifest names its version and the installer's digest covers it.
  !ifdef BROWSER_SOURCE
    SetOutPath "$INSTDIR\browser\current"
    File /r "${BROWSER_SOURCE}\*"
    SetOutPath "$INSTDIR"
  !endif
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; The runtime is a headless service; the Electron desktop shell is the visible half. HKLM Run
  ; starts it in the logged-in user's session at every login, with no elevation and no second
  ; credential. Zero arguments: the default is to show the window (`SUMMRISE_START_VISIBLE=0` is the
  ; per-user tray-first switch). The value name stays `SummriseShell` so no old/new pair can both
  ; start; the target is the Electron surface. A stale flat Rust shell is deleted above and never
  ; started.
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "SummriseShell" '"$INSTDIR\desktop\SummriseDesktop.exe"'

  WriteRegStr HKLM "${UNINST_KEY}" "DisplayName" "${PRODUCT}"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINST_KEY}" "Publisher" "${COMPANY}"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoRepair" 1

  ; The one install implementation: seed the baseline, mint the token, harden the data directory,
  ; register the service. A failure aborts the install rather than leaving a half-installed tree.
  ;
  ; A SILENT INSTALL MUST NEVER SHOW A BOX: `/S` has nobody to click OK, so a MessageBox is an
  ; invisible hang (it held a canary install for minutes with the process alive and no output).
  ; Silent mode reports through the exit code and the log instead.
  FileWrite $6 "section: files written, registry $INSTDIR$\r$\n"
  FileWrite $6 "install: $INSTDIR$\r$\n"
  FileWrite $6 "data: ${DATA_DIR}$\r$\n"
  FileWrite $6 "legacy-data: ${LEGACY_DATA_DIR}$\r$\n"
  FileWrite $6 "port: ${PORT}$\r$\n"
  ; DIAGNOSTIC: the uninstall entry is written before this log opens; read it back so the log says
  ; whether the write landed and in which view.
  ReadRegStr $8 HKLM "${UNINST_KEY}" "DisplayVersion"
  FileWrite $6 "registry readback: '$8' (view 64)$\r$\n"

  ; **THE ONE-TIME DATA MIGRATION IS INSIDE `--install-service`.** Before the service is
  ; (re-)registered, the launcher copies a legacy ProgramData root to `<install>\data`, verifies it,
  ; marks the new root, registers the service against it and proves the migrated service answers
  ; health; a failure rolls the service back to the legacy root and removes the new tree. The
  ; legacy root is removed only after the health check below succeeds. Passing `--migrate-from`
  ; every time is idempotent: a missing legacy root or an existing layout marker is a no-op.
  nsExec::ExecToStack '"$INSTDIR\summrise-launch.exe" --install-service --replace-baseline --install "$INSTDIR" --data "${DATA_DIR}" --migrate-from "${LEGACY_DATA_DIR}" --seed-sidecar "$INSTDIR\summrise-device.sidecar.json" --port ${PORT}'
  Pop $0
  Pop $1
  FileWrite $6 "install-service: exit $0$\r$\n$1$\r$\n"
  ${If} $0 != "0"
    ; **THE DIALOG MUST NAME THE LAUNCHER'S FAILURE, NOT THE SERVICE CHECK'S.** `EnsureServiceRunning`
    ; overwrites $0/$1 with the start it tried, so a launcher that refused before registering the
    ; service read as "1060, the service is not installed" — the one sentence that cannot tell a
    ; missing runtime from a seed-sidecar refusal from an AV block (measured 2026-11-06 on a real
    ; install). Keep the launcher's exit and its own message in registers the check does not touch.
    StrCpy $R4 $0
    StrCpy $R5 $1
    ; Leave the machine serving if it can: the registration is still there (the stop above does not
    ; remove it), so starting it runs whatever generation is consistent rather than nothing at all.
    ; A start that does not reach RUNNING is reported here, never swallowed.
    Call EnsureServiceRunning
    ${If} $R7 == "1"
      StrCpy $R0 "The ${SERVICE} service is RUNNING; it is serving the generation it booted."
    ${Else}
      StrCpy $R0 "The ${SERVICE} service is NOT running; $R2 start attempt(s) did not make it answer RUNNING."
    ${EndIf}
    FileWrite $6 "install-service failed; $R0$\r$\n"
    FileClose $6
    ${If} ${Silent}
      SetErrorLevel 1
    ${Else}
      MessageBox MB_ICONSTOP "Summrise Device Runtime could not be installed (launcher exit $R4).$\r$\n$\r$\nReason:$\r$\n$R5$\r$\n$\r$\nService status:$\r$\n$R0$\r$\n$\r$\nSetup log:$\r$\n$TEMP\summrise-setup.log"
    ${EndIf}
    Abort
  ${EndIf}

  ; `--install-service` starts the service when it is not running; asking the runner to ensure it
  ; is running again is success, not a warning. **THE START IS PROVEN, NOT ASSUMED.** The exit code
  ; is logged, then `EnsureServiceRunning` asks the SCM for the state; a service the installer
  ; cannot get to RUNNING is an install failure even though every file is on disk, and silent mode
  ; says so through the exit code and the log instead of a dialog nobody can click.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" service ensure-running --name ${SERVICE} --timeout-ms 5000'
  Pop $0
  Pop $1
  FileWrite $6 "service ensure-running: exit $0$\r$\n$1$\r$\n"
  Call EnsureServiceRunning
  ${If} $R7 != "1"
    FileWrite $6 "service: ${SERVICE} is NOT running after install-service ($R2 start attempt(s))$\r$\n"
    FileClose $6
    SetErrorLevel 1
    ${IfNot} ${Silent}
      MessageBox MB_ICONSTOP "Summrise files are installed, but ${SERVICE} is not running.$\r$\n$\r$\nStart attempts: $R2. Windows never reported RUNNING.$\r$\n$\r$\nSetup log:$\r$\n$TEMP\summrise-setup.log"
    ${EndIf}
    Abort
  ${EndIf}
  FileWrite $6 "service: ${SERVICE} is RUNNING$\r$\n"

  ; **THE INSTALL IS NOT DONE UNTIL THE DEVICE ANSWERS.** A registered service that cannot bind its
  ; port (the legacy agent holds 18080 by default) looks installed and serves nothing. Poll the
  ; health endpoint the app exposes; the installer's verdict is the device's own answer.
  ; BOUNDED. The first version looped until the device answered, which on a port held by another
  ; program meant a setup that never returned: invisible in /S, holding its own file, and every later
  ; install died with "the file is in use by another process".
  ; An upgrade has one more question: the answer must name the version `current.txt` names, or the
  ; setup would recreate the exact symptom the upgrade exists to remove — a pointer naming one
  ; version while another answers.
  ${If} $R8 == "2"
    StrCpy $R5 30000
  ${Else}
    StrCpy $R5 10000
  ${EndIf}
  StrCpy $3 "0"
  StrCpy $4 ""
  ; `http wait` polls the loopback health endpoint and exits 0 only when it answers 200 with
  ; `"version":"${VERSION}"` (both the upgrade and a first install expect the version just
  ; installed); `$R5` is its timeout in milliseconds. The runner caps each response body; the
  ; JSON result is logged as the last answer for diagnostics.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" http wait --url http://127.0.0.1:${PORT}/api/health --expect-version ${VERSION} --timeout-ms $R5'
  Pop $0
  Pop $1
  StrCpy $4 "$1"
  FileWrite $6 "health: http wait: exit $0 $1$\r$\n"
  ${If} $0 == "0"
    StrCpy $3 "1"
  ${EndIf}
  ${If} $3 != "1"
    ; The health answer is the device's verdict, but the service is the thing this setup owns and
    ; this is the last place to leave it running. Ask the SCM, start it if the app's failure took it
    ; down, and put that state in the log and the dialog; a silent install still exits non-zero.
    Call EnsureServiceRunning
    ${If} $R7 == "1"
      StrCpy $R4 "The ${SERVICE} service is RUNNING; the app behind it did not answer."
    ${Else}
      StrCpy $R4 "The ${SERVICE} service is NOT running and $R2 start attempt(s) did not make it answer RUNNING."
    ${EndIf}
    FileWrite $6 "health: no ${VERSION} answer on port ${PORT} after $R5 ms; last answer: $4. $R4$\r$\n"
    FileClose $6
    ${If} ${Silent}
      SetErrorLevel 1
    ${Else}
      ${If} $R8 == "2"
        ; The pointer, the version directory it names and `previous.txt` are all still there, so the
        ; operator can roll back with one pointer write; the old version was never removed. Report,
        ; never repair behind the operator's back, and never call this install a success.
        MessageBox MB_ICONSTOP "Summrise ${VERSION} is current, but the restarted device did not report this version on /api/health.$\r$\n$\r$\nLast answer:$\r$\n$4$\r$\n$\r$\n$R4$\r$\n$\r$\n$INSTDIR\current.txt names ${VERSION}.$\r$\n$INSTDIR\previous.txt still names the version that was running. The pointer can be rolled back.$\r$\n$\r$\nSetup log:$\r$\n$TEMP\summrise-setup.log"
      ${Else}
        MessageBox MB_ICONSTOP "The service is registered, but the device does not answer on port ${PORT}.$\r$\n$\r$\n$R4$\r$\n$\r$\nAnother program may be using that port (the pre-1.3 agent holds 18080). Stop it or rebuild the installer with another port.$\r$\n$\r$\nSetup log:$\r$\n$TEMP\summrise-setup.log"
      ${EndIf}
    ${EndIf}
    Abort
  ${EndIf}
  FileWrite $6 "health: ok on port ${PORT}$\r$\n"
  ; **THE LEGACY ROOT IS REMOVED ONLY AFTER THE MIGRATED SERVICE IS HEALTHY.** Until this point it
  ; was the rollback copy. A failed removal is logged rather than failing an install whose new data
  ; is already serving; the leftover path is named for the operator.
  ;
  ; A temporary local mesh broker from the 2026-12-18/20 canary workaround may still run from
  ; `${LEGACY_DATA_DIR}\broker` (84T's `SummriseLocalBroker` task). Removing the legacy root out
  ; from under that running broker would break the group mesh, so the root is preserved and named
  ; for the operator to relocate the broker and remove it deliberately.
  ${If} ${FileExists} "${LEGACY_DATA_DIR}\broker\*.*"
    FileWrite $6 "legacy-data: preserving ${LEGACY_DATA_DIR} because a local mesh broker workaround lives there; relocate the broker and remove the legacy root manually$\r$\n"
  ${ElseIf} ${FileExists} "${LEGACY_DATA_DIR}\*.*"
    RMDir /r "${LEGACY_DATA_DIR}"
    ${If} ${FileExists} "${LEGACY_DATA_DIR}\*.*"
      FileWrite $6 "legacy-data: remove failed; leftover remains at ${LEGACY_DATA_DIR}$\r$\n"
    ${Else}
      FileWrite $6 "legacy-data: removed ${LEGACY_DATA_DIR} after the migrated service answered healthy$\r$\n"
    ${EndIf}
  ${Else}
    FileWrite $6 "legacy-data: ${LEGACY_DATA_DIR} is absent; nothing to remove$\r$\n"
  ${EndIf}
  ; **THE PRODUCT'S OWN COMMAND IS A BARE NAME, SO THE MACHINE PATH MUST CARRY THE ROOT.** A prompt
  ; opened anywhere else finds `summrise-device.exe` only when its directory is on the machine Path.
  ; This runs after the health check: a setup that could not prove a working device has no business
  ; putting its directory on the machine's Path. An entry already present is left untouched;
  ; otherwise it is appended once, delimited by `;`.
  ;
  ; `ReadRegStr` returns the stored REG_EXPAND_SZ text without expanding it, so other entries'
  ; `%SystemRoot%` spellings survive the write below. It sets the error flag and leaves the variable
  ; empty for a value longer than this setup's 1024-character buffer, or a missing/non-string value;
  ; that is "unreadable", not "empty", and is left alone rather than overwritten.
  ClearErrors
  ReadRegStr $0 HKLM "${MACHINE_ENV}" "Path"
  ${If} ${Errors}
    FileWrite $6 "path: machine Path is unreadable (missing, non-string, or longer than this setup's 1024-character buffer); not written$\r$\n"
  ${Else}
    ; Delimited membership: wrapping the value in `;` turns an entry at either end into a middle
    ; entry, so one search proves `;$INSTDIR;` and never matches a longer path that merely starts or
    ; ends with the same text.
    StrCpy $1 ";$0;"
    ${StrStr} $2 "$1" ";$INSTDIR;"
    ${If} $2 != ""
      FileWrite $6 "path: $INSTDIR is already present; not written$\r$\n"
    ${Else}
      ; Exactly one separator: none before an empty value, none after one that already ends in `;`.
      StrCpy $3 ";"
      ${If} $0 == ""
        StrCpy $3 ""
      ${Else}
        StrCpy $4 $0 1 -1
        ${If} $4 == ";"
          StrCpy $3 ""
        ${EndIf}
      ${EndIf}
      StrLen $5 "$0"
      StrLen $R0 "$INSTDIR"
      IntOp $R0 $5 + $R0
      StrLen $R1 "$3"
      IntOp $R0 $R0 + $R1
      ; 2000 is the ceiling this entry may cost the machine Path. 1023 is the real ceiling of the
      ; setup's own string buffer: `WriteRegExpandStr` writes that buffer, and a longer value would
      ; be silently cut mid-entry. Either way the Path is left alone and the install still succeeds;
      ; a prompt then needs the full path to `summrise-device.exe`.
      ${If} $R0 > 2000
        FileWrite $6 "path: not written; the machine Path would be $R0 characters (over 2000)$\r$\n"
      ${ElseIf} $R0 > 1023
        FileWrite $6 "path: not written; the machine Path would be $R0 characters, over this setup's 1024-character string buffer$\r$\n"
      ${Else}
        StrCpy $R1 "$0$3$INSTDIR"
        WriteRegExpandStr HKLM "${MACHINE_ENV}" "Path" "$R1"
        FileWrite $6 "path: appended $INSTDIR; the machine Path is now $R0 characters$\r$\n"
        !insertmacro BroadcastEnvironmentChange
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ; **AN UPGRADE IS NOT A MIGRATION.** `--migrate-layout` is the one-time move from the flat layout:
  ; once `current.txt` exists it answers "already on the versioned layout" and changes nothing. An
  ; existing install was already staged as `versions\<version>\`, proven, and its pointer moved
  ; above; only a first install (mode 0) reaches this one-time move.
  ${If} $R8 != "2"
    ; THE ONE-TIME MOVE to versions\<name>\ + current.txt, after the flat install has answered
    ; health. The launcher owns the transaction and its fallback: a migration that cannot serve
    ; removes current.txt again and restarts the flat layout, so a failure here is reported, never
    ; fatal.
    nsExec::ExecToStack '"$INSTDIR\summrise-launch.exe" --migrate-layout --install "$INSTDIR" --data "${DATA_DIR}" --port ${PORT}'
    Pop $0
    Pop $1
    FileWrite $6 "migrate-layout: exit $0$\r$\n$1$\r$\n"
    ${If} $0 != "0"
      FileWrite $6 "migrate-layout failed; the flat layout remains in charge$\r$\n"
      ${IfNot} ${Silent}
        MessageBox MB_ICONEXCLAMATION "Summrise was installed, but the one-time migration to the versioned layout failed (exit $0).$\r$\n$\r$\nThe device is still running the flat layout.$\r$\n$\r$\nReason:$\r$\n$1$\r$\n$\r$\nSetup log:$\r$\n$TEMP\summrise-setup.log"
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ; The stop above killed the Electron host and helper so their images could be replaced. The login
  ; Run entry only covers the next sign-in; start the Electron host now in the logged-on user's
  ; session so an upgrade does not look like a vanished product. The one-shot task only supplies
  ; SYSTEM's SeTcb privilege: the launcher itself starts `desktop\SummriseDesktop.exe` with the
  ; user's token, environment and `winsta0\\default`. A failure here is logged, not fatal: the next
  ; sign-in still starts it.
  ; **THE ONE-SHOT START TASK RUNS THE LAUNCHER DIRECTLY.** No `start-shell.cmd` wrapper: the Task
  ; Scheduler API stores Path `<install>\summrise-launch.exe` and Arguments `--start-shell
  ; --install "<install>"` separately (the runner joins the `--arg` values with Windows argv
  ; quoting), so a path with a space cannot be split the way the old `schtasks /tr` string was.
  ; The task is one-shot and removed below; a failure here is logged, not fatal.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task register --name SummriseShellStart --exe "$INSTDIR\summrise-launch.exe" --arg --start-shell --arg --install --arg "$INSTDIR" --principal system --run-level highest --trigger onstart --replace'
  Pop $0
  Pop $1
  FileWrite $6 "shell task create: $0$\r$\n$1$\r$\n"
  ${If} $0 == "0"
    nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task start --name SummriseShellStart'
    Pop $0
    Pop $1
    FileWrite $6 "shell task run: $0$\r$\n$1$\r$\n"
    Sleep 5000
  ${Else}
    ; A failed create leaves no task to run; calling start anyway would log a second, misleading
    ; "not found" instead of surfacing this create line as the cause.
    FileWrite $6 "shell task not created; the tray waits for the login Run entry$\r$\n"
  ${EndIf}
  ; **THE ONE-SHOT TASK IS REMOVED ON EVERY PATH.** A failed start, a create that registered a
  ; task but returned non-zero, or a start that raced the 5 s wait must not leave an onstart task
  ; that starts a second surface at the next boot. The delete result is logged and never fatal:
  ; the login Run entry is the durable owner. (Uninstall removes it too, for an interrupted setup.)
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name SummriseShellStart --if-present'
  Pop $0
  Pop $1
  FileWrite $6 "shell task delete: $0$\r$\n$1$\r$\n"

  ; **THE EXIT CODE IS THE SERVICE'S STATE.** The health check proves the device answered; this
  ; proves the thing the setup stopped, replaced and restarted is still there at the end. Exit 0
  ; therefore means "files installed and ${SERVICE} RUNNING"; a stopped service is exit 1 and, in
  ; silent mode, a log line — the only two channels `/S` has. If it stopped during the steps above,
  ; this starts it again before making that judgement.
  Call EnsureServiceRunning
  ${If} $R7 != "1"
    FileWrite $6 "service: ${SERVICE} is NOT running at the end of the install ($R2 start attempt(s)); exit 1$\r$\n"
    FileClose $6
    SetErrorLevel 1
    ${IfNot} ${Silent}
      MessageBox MB_ICONSTOP "Summrise files are installed, but ${SERVICE} is not running.$\r$\n$\r$\nStart attempts: $R2. Windows never reported RUNNING. The machine will not serve until the service starts:$\r$\n$\r$\n    $\"$INSTDIR\summrise-ops.exe$\" service ensure-running --name ${SERVICE}$\r$\n$\r$\nSetup log:$\r$\n$TEMP\summrise-setup.log"
    ${EndIf}
    Abort
  ${EndIf}
  ; These two common links belong to the installer and are repaired on every successful install.
  ; SetOutPath supplies the shortcut's working directory; targets stay under the stable root.
  ; The target is the Electron desktop app with ZERO arguments (the default is to show the window);
  ; the working directory is the desktop payload beside it. No surface flag is written into a link
  ; (a stale fallback flag on an old link is ignored by the host).
  StrCpy $R0 "$INSTDIR\desktop\SummriseDesktop.exe"
  StrCpy $R1 ""
  SetOutPath "$INSTDIR\desktop"
  ${If} ${FileExists} "$R0"
    ClearErrors
    CreateShortCut "$DESKTOP\Summrise.lnk" "$R0" "$R1" "$R0" 0 SW_SHOWNORMAL "" "Summrise"
    ${If} ${Errors}
      FileWrite $6 "shortcut warning: could not create $DESKTOP\Summrise.lnk$\r$\n"
    ${EndIf}
    ClearErrors
    CreateShortCut "$SMPROGRAMS\Summrise.lnk" "$R0" "$R1" "$R0" 0 SW_SHOWNORMAL "" "Summrise"
    ${If} ${Errors}
      FileWrite $6 "shortcut warning: could not create $SMPROGRAMS\Summrise.lnk$\r$\n"
    ${EndIf}
  ${Else}
    FileWrite $6 "shortcut warning: target $R0 is missing; $DESKTOP\Summrise.lnk and $SMPROGRAMS\Summrise.lnk were not created$\r$\n"
  ${EndIf}
  SetOutPath "$INSTDIR"
  FileWrite $6 "service: ${SERVICE} is RUNNING at the end of the install; exit 0$\r$\n"
  FileClose $6
SectionEnd

; **THE UNINSTALLER SWEEPS THE SAME SEVEN NAMES.** A machine can be uninstalled without a fresh
; install ever having run the install-side sweep, so the uninstaller carries its own copy: exact
; names, `--if-present` unregister, best effort. `$9` is the uninstall log opened at the top of the
; section; an absent task is the normal case and a refused delete is logged and skipped.
Function un.RemoveDormantSetupTasks
  StrCpy $R9 "SummriseSetup048"
  Call un.RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseSetup049"
  Call un.RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseSetup050"
  Call un.RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseSetup051"
  Call un.RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseSetup052"
  Call un.RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseSetup053"
  Call un.RemoveOneDormantSetupTask
  StrCpy $R9 "SummriseInstallOnce"
  Call un.RemoveOneDormantSetupTask
FunctionEnd

; One task from the list above: `$R9` is its exact name and `$9` the open uninstall log.
; `--if-present` makes an absent task exit 0 (`"removed":false`), so the log can tell the normal
; absent case from a removal; a real delete failure is logged and skipped.
Function un.RemoveOneDormantSetupTask
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name "$R9" --if-present'
  Pop $0
  Pop $1
  ${If} $0 == "0"
    ${UnStrStr} $R0 "$1" "$\"removed$\":true"
    ${If} $R0 != ""
      FileWrite $9 "dormant setup task: $R9 removed$\r$\n"
    ${Else}
      FileWrite $9 "dormant setup task: $R9 not registered$\r$\n"
    ${EndIf}
  ${Else}
    FileWrite $9 "dormant setup task: $R9 remove failed ($0)$\r$\n"
    FileWrite $9 "$1$\r$\n"
  ${EndIf}
FunctionEnd

Section "Uninstall"
  SetShellVarContext all
  SetRegView 64
  FileOpen $9 "$TEMP\summrise-uninstall.log" w
  Call un.StopDesktopHelper
  ${If} $R5 != "1"
    FileWrite $9 "desktop helper: cleanup failed; no payload deleted$\r$\n"
    FileClose $9
    SetErrorLevel 1
    Abort
  ${EndIf}
  ; A stale old Rust tray from an upgraded install must not keep running after the Electron surface
  ; is removed; the Electron host and its helper were just stopped by StopDesktopHelper.
  nsExec::Exec '"$INSTDIR\summrise-ops.exe" proc kill --name summrise-shell.exe --install "$INSTDIR"'
  Pop $0
  FileWrite $9 "stale shell kill: exit $0$\r$\n"
  nsExec::ExecToStack '"$INSTDIR\summrise-launch.exe" --uninstall-service'
  Pop $0
  Pop $1
  ; The public pointer files are per-boot runtime pointers for the logged-in helper/desktop, not
  ; product data; the device data below is kept on silent uninstall and asked about interactively.
  Delete "$APPDATA\SummriseHelper\device.port"
  Delete "$APPDATA\SummriseHelper\helper.token"
  RMDir "$APPDATA\SummriseHelper"

  DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "SummriseShell"
  ; An old Electron install may have registered the second owner under its own value; remove it
  ; with the task below so an uninstall never leaves a login surface pointing at a deleted image.
  DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "SummriseDesktop"
  ; The repair task would re-register the service the operator just uninstalled.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name SummriseRepair --if-present'
  Pop $0
  Pop $1
  FileWrite $9 "repair task: exit $0 $1$\r$\n"
  ; The one-shot upgrade starter must not survive an uninstall: its old script is deleted below.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name SummriseShellStart --if-present'
  Pop $0
  Pop $1
  FileWrite $9 "shell task: exit $0 $1$\r$\n"
  ; The legacy login task is a second owner; the Run value above is the only automatic surface.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name SummriseDesktop --if-present'
  Pop $0
  Pop $1
  FileWrite $9 "desktop task: exit $0 $1$\r$\n"
  ; A supervised silent install hands itself to this task; an uninstall in the gap between the
  ; hand-off and the task's run must not leave a boot-time install behind.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name ${RELAY_TASK} --if-present'
  Pop $0
  Pop $1
  FileWrite $9 "relay task: exit $0 $1$\r$\n"
  ; The dormant setup tasks point into a tree no version of this product wrote; they can never run,
  ; and an uninstall must not leave them behind. Best effort, by exact name, logged to `$9`.
  Call un.RemoveDormantSetupTasks
  ; The event task is the retired second owner: the install no longer leaves it behind, and an
  ; uninstall must not leave it pointing at a shell binary this section is about to delete. Best
  ; effort, like the relay task: an absent task is the normal case.
  nsExec::ExecToStack '"$INSTDIR\summrise-ops.exe" task unregister --name SummriseShellOnReconnect --if-present'
  Pop $0
  Pop $1
  FileWrite $9 "reconnect task: exit $0 $1$\r$\n"
  FileClose $9
  ; Remove only the installer's two canonical common links, before their payload is deleted.
  Delete "$DESKTOP\Summrise.lnk"
  Delete "$SMPROGRAMS\Summrise.lnk"
  Delete "$INSTDIR\repair.cmd"
  Delete "$INSTDIR\summrise-launch.exe"
  Delete "$INSTDIR\summrise-ops.exe"
  ; `summrise-shell.exe` is retired and only a stale pre-P2 upgrade can have it; delete defensively.
  Delete "$INSTDIR\summrise-shell.exe"
  Delete "$INSTDIR\summrise-helper.exe"
  Delete "$INSTDIR\summrise-device.exe"
  Delete "$INSTDIR\summrise-device.sidecar.json"
  Delete "$INSTDIR\start-shell.cmd"
  Delete "$INSTDIR\uninstall.exe"
  ; The launcher writes these, so NSIS has no record of them: without this the two generations
  ; (~30 MB) and the repair record survive an uninstall, and a later install inherits a stale
  ; baseline. The device's own data directory is NOT here — it is kept above, on purpose.
  RMDir /r "$INSTDIR\baseline"
  RMDir /r "$INSTDIR\browser"
  RMDir /r "$INSTDIR\desktop"
  Delete "$INSTDIR\repair.log"
  Delete "$INSTDIR\swap.request.json"
  Delete "$INSTDIR\swap.result.json"
  Delete "$INSTDIR\*.json.tmp"
  RMDir "$INSTDIR"

  ; **TAKE EXACTLY ITS OWN DELIMITED ENTRY BACK OUT.** The install appends `$INSTDIR` as a
  ; `;`-delimited entry; an entry that merely contains the same text — a sibling directory or a
  ; longer path — must survive, so every match here is bounded by `;` or by the value's end.
  ; This reads only the registry: the tree above is already gone, and a stale Path entry must not
  ; depend on a file that no longer exists.
  ;
  ; A read that fails (missing, non-string, or longer than this setup's 1024-character buffer) is
  ; left alone: the uninstaller cannot safely rewrite a value it could not read, and a dead entry in
  ; the Path breaks nothing.
  ClearErrors
  ReadRegStr $0 HKLM "${MACHINE_ENV}" "Path"
  ${IfNot} ${Errors}
    StrCpy $1 "$0"
    ; middle: ";$INSTDIR;" -> ";"
    ${UnStrRep} $1 "$1" ";$INSTDIR;" ";"
    StrLen $2 "$INSTDIR"
    IntOp $3 $2 + 1
    ; first: "$INSTDIR;" at the start
    StrCpy $4 "$1" $3
    ${If} $4 == "$INSTDIR;"
      StrCpy $1 "$1" "" $3
    ${EndIf}
    ; last: ";$INSTDIR" at the end
    IntOp $4 $3 * -1
    StrCpy $5 "$1" "" $4
    ${If} $5 == ";$INSTDIR"
      StrLen $5 "$1"
      IntOp $2 $5 - $3
      StrCpy $1 "$1" $2
    ${EndIf}
    ; the whole value was the entry
    ${If} $1 == "$INSTDIR"
      StrCpy $1 ""
    ${EndIf}
    ${If} $1 != "$0"
      WriteRegExpandStr HKLM "${MACHINE_ENV}" "Path" "$1"
      !insertmacro BroadcastEnvironmentChange
    ${EndIf}
  ${EndIf}

  DeleteRegKey HKLM "${UNINST_KEY}"

  ; Silent uninstall keeps the data: nobody can answer the question, and deleting state.json, the
  ; token and the identity behind an operator's back is the worse default. The durable data root is
  ; `${DATA_DIR}` (<install>\data); the legacy ProgramData root can only be a migration leftover
  ; (for example after a refused/failed migration) and gets its own interactive question.
  ${IfNot} ${Silent}
    MessageBox MB_YESNO|MB_ICONQUESTION "Delete the device data in ${DATA_DIR}?$\r$\n$\r$\nThis permanently deletes state.json, the install token and the device identity.$\r$\n$\r$\nChoose No to keep the data so a reinstall can resume, or Yes to delete it." IDNO +2
    RMDir /r "${DATA_DIR}"
    RMDir "$INSTDIR"
    ${If} ${FileExists} "${LEGACY_DATA_DIR}\*.*"
      MessageBox MB_YESNO|MB_ICONQUESTION "Delete the legacy device data in ${LEGACY_DATA_DIR}?$\r$\n$\r$\nThis is the pre-install-directory data root, left only if an automatic migration did not complete.$\r$\n$\r$\nChoose No to keep it so a reinstall or manual rollback can use it, or Yes to delete it." IDNO +2
      RMDir /r "${LEGACY_DATA_DIR}"
    ${EndIf}
  ${EndIf}
SectionEnd
