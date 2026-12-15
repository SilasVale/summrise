#requires -Version 5.1
<#
.SYNOPSIS
Retire the old 2.0.50 console on DESKTOP-9VH92BJ after hub acceptance / S6 PASS (Phase K).

.DESCRIPTION
Guards and actions (read-only until -ConfirmRetire):
  - origin /health must be the 2.1.0 hub: status ok, version 2.1.0, role hub, scope hub;
  - the rollback kit must still verify (backup-console-host.ps1 -VerifyOnly: exe hash, manifests,
    seed-free, cmd flags, state-only snapshot JSON, audit export, receipt) and must be a full kit with
    a console\ tree (a state-only snapshot kit is not restorable → refused);
  - a summrise-console process and a :7736 listener must be gone (refuse otherwise);
  - -DryRun / -VerifyOnly stop after the checks and print the plan (no mutation, exit 0/1);
  - actual retirement requires -ConfirmRetire: end the SummriseConsole task if present, verify it is
    quiesced, delete the task (schtasks /delete /tn SummriseConsole /f), verify it is gone, move
    C:\SummriseConsole to the archive dir (outside the live path), verify the live path is absent,
    and write retire.json evidence (no secrets).
  - ONLY the old console task and C:\SummriseConsole are touched. The device / Electron install
    (C:\ProgramData\Summrise, SummriseLaunch service, shortcuts, update.json) is preserved and never
    touched by this script; their current state is recorded in retire.json.

-KitDir      seed-free rollback kit verified before retirement (required)
-ArchiveDir  where the live console tree is moved (default C:\SummriseRollback\retired-<TS>)
-Origin      hub origin (default https://console.saisi.online)
-ConfirmRetire  explicit confirmation required for mutation
-DryRun / -VerifyOnly  preconditions + plan only, writes nothing

Exit codes: 0 ok, 1 failure/refusal, 2 usage.
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)][string]$KitDir,
  [string]$ConsoleDir = 'C:\SummriseConsole',
  [string]$ArchiveDir = '',
  [string]$ExpectedConsoleSha256 = 'bf55e3a46b720dd9623aa854e5acf8e658a560d6e5b4af2a7575d69638775303',
  [string]$Origin = 'https://console.saisi.online',
  [string]$ExpectedVersion = '2.1.0',
  [switch]$ConfirmRetire,
  [switch]$DryRun,
  [switch]$VerifyOnly,
  [int]$QuiesceTimeoutSec = 10
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$script:Utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Fail([string]$Message) { throw $Message }

function Get-FullPath([string]$Path) {
  return [System.IO.Path]::GetFullPath($Path).TrimEnd('\')
}

function Test-Under([string]$Root, [string]$Path) {
  $r = Get-FullPath $Root
  $p = Get-FullPath $Path
  return ($p.StartsWith($r + '\', [System.StringComparison]::OrdinalIgnoreCase))
}

function Write-Utf8NoBom([string]$Path, [string]$Text) {
  [System.IO.File]::WriteAllText($Path, $Text, $script:Utf8NoBom)
}

function Get-Prop($Object, [string]$Name) {
  if ($null -ne $Object -and $Object.PSObject.Properties.Name -contains $Name) { return $Object.$Name }
  return $null
}

function Get-OriginHealth([string]$Base) {
  try {
    $h = Invoke-RestMethod -Method Get -Uri ($Base.TrimEnd('/') + '/health') -TimeoutSec 15
  } catch {
    Fail "origin /health unreachable or invalid ($($Base.TrimEnd('/'))/health): $($_.Exception.GetType().Name); candidate retirement requires a healthy 2.1.0 hub origin"
  }
  $st = [string](Get-Prop $h 'status'); $ver = [string](Get-Prop $h 'version'); $role = [string](Get-Prop $h 'role'); $scope = [string](Get-Prop $h 'scope')
  $problems = @()
  if ($st -ne 'ok') { $problems += "status=$st" }
  if ($ver -ne $ExpectedVersion) { $problems += "version=$ver != $ExpectedVersion" }
  if ($role -ne 'hub') { $problems += "role=$role != hub" }
  if ($scope -ne 'hub') { $problems += "scope=$scope != hub" }
  if ($problems.Count -gt 0) { Fail ("origin is not the 2.1.0 hub entry: " + ($problems -join '; ') + '; do not retire the console until acceptance passes') }
  return [pscustomobject]@{ status = $st; version = $ver; role = $role; scope = $scope; devices = (Get-Prop $h 'devices') }
}

function Get-ConsoleTaskState {
  & schtasks.exe /query /tn SummriseConsole *> $null
  return ($LASTEXITCODE -eq 0)
}

function Assert-ConsoleQuiesced {
  $procs = @(Get-Process -Name 'summrise-console' -ErrorAction SilentlyContinue)
  if ($procs.Count -gt 0) { Fail "summrise-console is still running (pid $(($procs | ForEach-Object { $_.Id }) -join ',')); stop the SummriseConsole task before retiring" }
  $listeners = @(Get-NetTCPConnection -State Listen -LocalPort 7736 -ErrorAction SilentlyContinue)
  if ($listeners.Count -gt 0) { Fail ":7736 is still listening (pid $(($listeners | ForEach-Object { $_.OwningProcess }) -join ',')); the console is not quiesced" }
}

# ----------------------------------------------------------------------------- main
try {
  $consoleFull = Get-FullPath $ConsoleDir
  $kitFull = Get-FullPath $KitDir
  if ($consoleFull -notmatch '^[A-Za-z]:\\SummriseConsole$') {
    Fail "refusing to retire an unexpected path '$consoleFull' (ConsoleDir must be <drive>:\SummriseConsole)"
  }
  if ($kitFull -eq $consoleFull -or (Test-Under -Root $consoleFull -Path $kitFull)) { Fail "kit dir '$kitFull' must not be the console dir or inside it" }
  if (-not (Test-Path -LiteralPath $kitFull -PathType Container)) { Fail "kit dir does not exist: $kitFull" }
  $stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmZ')
  if ([string]::IsNullOrWhiteSpace($ArchiveDir)) { $ArchiveDir = Join-Path 'C:\SummriseRollback' ("retired-" + $stamp) }
  $archiveFull = Get-FullPath $ArchiveDir
  if ($archiveFull -eq $consoleFull -or (Test-Under -Root $consoleFull -Path $archiveFull) -or (Test-Under -Root $archiveFull -Path $consoleFull)) {
    Fail "archive dir '$archiveFull' must be outside the live console tree (and not contain it)"
  }
  if (@(Get-ChildItem -LiteralPath $consoleFull -Force -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^SummriseLaunch$|^desktop$' }).Count -gt 0) {
    Fail "console dir contains device/Electron paths; refusing (the old console tree must not contain the device install)"
  }

  # 1. origin must be the 2.1.0 hub
  $health = Get-OriginHealth -Base $Origin
  Write-Host "PASS origin: status=$($health.status) version=$($health.version) role=$($health.role) scope=$($health.scope)"

  # 2. rollback kit must still verify (seed-free, exe hash, manifest, data, audit)
  $verifyScript = Join-Path $PSScriptRoot 'backup-console-host.ps1'
  if (-not (Test-Path -LiteralPath $verifyScript -PathType Leaf)) { Fail "backup-console-host.ps1 must sit beside console-retire.ps1 in $PSScriptRoot (needed to verify the kit)" }
  & $verifyScript -VerifyOnly -KitDir $kitFull -ExpectedConsoleSha256 $ExpectedConsoleSha256
  if ($LASTEXITCODE -ne 0) { Fail "rollback kit verification failed (exit $LASTEXITCODE); keep the console until a verified kit exists" }
  if (-not (Test-Path -LiteralPath (Join-Path (Join-Path $kitFull 'console') 'run-console.cmd') -PathType Leaf)) {
    Fail "rollback kit '$kitFull' has no console\run-console.cmd tree (a state-only snapshot kit is not restorable); retirement requires a full rollback kit"
  }
  $auditFile = Join-Path $kitFull 'audit\audit-export.jsonl'
  if (-not (Test-Path -LiteralPath $auditFile -PathType Leaf) -or (Get-Item -LiteralPath $auditFile).Length -le 0) {
    Fail "rollback kit '$kitFull' has no non-empty audit\audit-export.jsonl; restore/keep the console until the audit export is secured"
  }

  # 3. current console state
  $taskBefore = Get-ConsoleTaskState
  $treeExists = Test-Path -LiteralPath $consoleFull -PathType Container
  $alreadyRetired = (-not $taskBefore) -and (-not $treeExists)
  Write-Host "console state: task-present=$taskBefore live-tree-present=$treeExists archive=$archiveFull"

  if ($alreadyRetired) {
    Write-Host 'PASS console already retired: no SummriseConsole task and no live console tree'
    exit 0
  }

  Assert-ConsoleQuiesced

  if ($DryRun -or $VerifyOnly) {
    Write-Host "DRY-RUN retire plan: schtasks /end /tn SummriseConsole (if running); quiesce check; schtasks /delete /tn SummriseConsole /f; verify task gone; move '$consoleFull' -> '$archiveFull\console'; verify live path absent; write '$archiveFull\retire.json'"
    Write-Host "DRY-RUN preserved (never touched): C:\ProgramData\Summrise (device/Electron/update.json), SummriseLaunch service, shortcuts, helper"
    if ($VerifyOnly) { Write-Host 'PASS READY_TO_RETIRE (no task deleted, no tree moved, nothing written)' } else { Write-Host 'DRY-RUN: nothing changed' }
    exit 0
  }
  if (-not $ConfirmRetire) {
    Fail 'retirement mutates the host (deletes the SummriseConsole task and moves C:\SummriseConsole); pass -ConfirmRetire after reviewing the plan, or run -DryRun/-VerifyOnly'
  }

  # 4. stop + verify quiesced, then delete the task
  if ($taskBefore) {
    & schtasks.exe /end /tn SummriseConsole *> $null
    $deadline = (Get-Date).AddSeconds($QuiesceTimeoutSec)
    $quiesced = $false
    while ((Get-Date) -lt $deadline) {
      try { Assert-ConsoleQuiesced; $quiesced = $true; break } catch { Start-Sleep -Milliseconds 500 }
    }
    if (-not $quiesced) { Assert-ConsoleQuiesced }
    & schtasks.exe /delete /tn SummriseConsole /f *> $null
    if ($LASTEXITCODE -ne 0) { Fail "schtasks /delete /tn SummriseConsole failed (exit $LASTEXITCODE); task not retired" }
    if (Get-ConsoleTaskState) { Fail 'SummriseConsole task still answers /query after delete; not retired' }
    Write-Host 'PASS SummriseConsole task deleted and verified gone'
  } else {
    Write-Host 'PASS SummriseConsole task was already absent'
  }
  Assert-ConsoleQuiesced

  # 5. archive the live tree outside the live path (never delete it here)
  $archiveConsole = Join-Path $archiveFull 'console'
  if (Test-Path -LiteralPath $archiveFull) {
    if (@(Get-ChildItem -LiteralPath $archiveFull -Force | Measure-Object).Count -gt 0) { Fail "archive dir '$archiveFull' already exists and is not empty" }
  } else {
    New-Item -ItemType Directory -Force -Path $archiveFull | Out-Null
  }
  $treeMoved = $false
  if ($treeExists) {
    Move-Item -LiteralPath $consoleFull -Destination $archiveConsole
    $treeMoved = $true
    if (Test-Path -LiteralPath $consoleFull) { Fail "live console path '$consoleFull' still exists after archival; inspect before claiming decommission" }
    if (-not (Test-Path -LiteralPath (Join-Path $archiveConsole 'summrise-console.exe') -PathType Leaf)) { Fail "archived console tree '$archiveConsole' has no summrise-console.exe" }
    Write-Host "PASS live console tree archived -> $archiveConsole and live path is absent"
  } else {
    Write-Host 'PASS live console tree was already absent'
  }
  if (Get-ConsoleTaskState) { Fail 'SummriseConsole task reappeared after retirement' }
  Assert-ConsoleQuiesced

  # 6. evidence receipt (preserved paths recorded, never touched)
  $preserved = [ordered]@{
    'C:\ProgramData\Summrise'        = $(if (Test-Path -LiteralPath 'C:\ProgramData\Summrise') { 'present (untouched)' } else { 'not present' })
    'C:\ProgramData\Summrise\update.json' = $(if (Test-Path -LiteralPath 'C:\ProgramData\Summrise\update.json' -PathType Leaf) { 'present (untouched)' } else { 'not present' })
    'SummriseLaunch service'         = $(if (Get-Service -Name 'SummriseLaunch' -ErrorAction SilentlyContinue) { 'present (untouched)' } else { 'not present' })
    'C:\SummriseConsole'             = $(if (Test-Path -LiteralPath $consoleFull) { 'STILL PRESENT' } else { 'absent' })
  }
  $receipt = [ordered]@{
    schema                  = 1
    tool                    = 'console-retire.ps1'
    at                      = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    computer                = $env:COMPUTERNAME
    user                    = $env:USERNAME
    origin                  = $Origin
    origin_health           = $health
    expected_version        = $ExpectedVersion
    rollback_kit            = $kitFull
    expected_console_sha256 = $ExpectedConsoleSha256.ToLowerInvariant()
    task_present_before     = $taskBefore
    task_deleted            = $taskBefore
    task_present_after      = (Get-ConsoleTaskState)
    console_tree_moved      = $treeMoved
    live_console_path       = $consoleFull
    archive_path            = $archiveFull
    archived_console_tree   = $archiveConsole
    live_path_absent        = (-not (Test-Path -LiteralPath $consoleFull))
    preserved               = $preserved
    untouched_note          = 'Only the SummriseConsole task and C:\SummriseConsole were changed; device/Electron install, service, shortcuts and update state were not touched.'
    evidence                = 'retire.json (this file)'
  }
  Write-Utf8NoBom -Path (Join-Path $archiveFull 'retire.json') -Text (($receipt | ConvertTo-Json -Depth 6) + "`n")
  Write-Host "PASS console retired: task gone, live path absent, archive=$archiveFull (retire.json written)"
  Write-Host ("preserved (untouched): " + (($preserved.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join '; '))
  exit 0
} catch {
  Write-Host ("console-retire: FAILED: " + $_.Exception.Message)
  exit 1
}
