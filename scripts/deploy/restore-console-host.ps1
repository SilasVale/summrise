#requires -Version 5.1
<#
.SYNOPSIS
Restore the 2.0.50 console rollback kit to C:\SummriseConsole and inject the holder seed (Drill A / rollback).

.DESCRIPTION
Restores a seed-free rollback kit made by backup-console-host.ps1:
  1. verifies the kit through backup-console-host.ps1 -VerifyOnly (exe sha, console + snapshot manifests,
     cmd flags, seed-free, state-only snapshot allowlist/JSON, audit export, receipt); a state-only snapshot
     kit (no console\ tree) is refused — it is not restorable;
  2. refuses while a summrise-console process or a :7736 listener is present;
  3. archives an existing non-empty C:\SummriseConsole as C:\SummriseConsole.pre-restore-<TS> unless -Force
     (never deletes the old tree), copies the kit console\ tree back; the real 9VH layout has the state files
     at the console root (run-console.cmd --data C:\SummriseConsole), so --data equal to -ConsoleDir is valid;
     Parse-RunConsoleCmd expands %VAR% from the kit run-console.cmd's own `set` lines (the real file
     sets DIR=C:\SummriseConsole and passes --data %DIR%, %DIR%\grant.seed, %DIR%\operator.token);
  4. injects the holder-provided seed (-SeedSource, never inside the kit; contents never read or printed) to
     the seed path named by run-console.cmd, and restricts its ACL; the seed is NOT part of the kit;
  5. -Start runs `schtasks /run /tn SummriseConsole` and polls loopback /health + page meta for 2.0.50.

-DryRun      verify everything and print the plan; no files copied, no seed injected, no task started
-VerifyOnly  verify kit + seed source + target/quiescence only; writes nothing
-Force       archive an existing non-empty target (without it, a non-empty target is refused)
-Start       after restoring, start the SummriseConsole task and verify 2.0.50 health/page meta

Never touches the Electron/device install (C:\ProgramData\Summrise, SummriseLaunch, shortcuts, update.json).
Exit codes: 0 ok, 1 failure/refusal, 2 usage.
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)][string]$KitDir,
  [string]$ConsoleDir = 'C:\SummriseConsole',
  [string]$ExpectedConsoleSha256 = 'bf55e3a46b720dd9623aa854e5acf8e658a560d6e5b4af2a7575d69638775303',
  [string]$SeedSource = '',
  [switch]$Force,
  [switch]$Start,
  [switch]$DryRun,
  [switch]$VerifyOnly,
  [string]$LocalOrigin = 'http://127.0.0.1:7736',
  [string]$ExpectedVersion = '2.0.50',
  [int]$StartTimeoutSec = 45
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Fail([string]$Message) { throw $Message }

function Get-Sha256Hex([string]$Path) {
  (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

function Get-FullPath([string]$Path) {
  return [System.IO.Path]::GetFullPath($Path).TrimEnd('\')
}

function Test-Under([string]$Root, [string]$Path) {
  $r = Get-FullPath $Root
  $p = Get-FullPath $Path
  return ($p.StartsWith($r + '\', [System.StringComparison]::OrdinalIgnoreCase))
}

function Expand-CmdText([string]$Text) {
  # Expand %VAR% from the file's own `set VAR=value` / `set "VAR=value"` lines, as cmd.exe does
  # before the console is launched. Real 9VH run-console.cmd: set DIR=C:\SummriseConsole, then
  # --data %DIR% (and %DIR%\grant.seed, %DIR%\operator.token). Iterate for nested set values; leave
  # unknown %VAR% literal so the caller fails clearly instead of resolving to a host env value.
  $vars = @{}
  foreach ($line in ($Text -split "`r?`n")) {
    $m = [regex]::Match($line, '^\s*@?set\s+(?:"([^=]+)=(.*)"|([^=\s/][^=\s]*)=(.*))\s*$', [System.Text.RegularExpressions.RegexOptions]::IgnoreCase)
    if (-not $m.Success) { continue }
    $name = if ($m.Groups[1].Success) { $m.Groups[1].Value } else { $m.Groups[3].Value }
    $value = if ($m.Groups[1].Success) { $m.Groups[2].Value } else { $m.Groups[4].Value }
    if ([string]::IsNullOrWhiteSpace($name)) { continue }
    $vars[$name.Trim().ToLowerInvariant()] = $value.Trim()
  }
  $out = $Text
  for ($pass = 0; $pass -lt 8; $pass++) {
    $changed = $false
    $sb = New-Object System.Text.StringBuilder
    $pos = 0
    foreach ($m in [regex]::Matches($out, '%([A-Za-z_][A-Za-z0-9_]*)%')) {
      [void]$sb.Append($out.Substring($pos, $m.Index - $pos))
      $key = $m.Groups[1].Value.ToLowerInvariant()
      if ($vars.ContainsKey($key)) { [void]$sb.Append($vars[$key]); $changed = $true }
      else { [void]$sb.Append($m.Value) }
      $pos = $m.Index + $m.Length
    }
    [void]$sb.Append($out.Substring($pos))
    $out = $sb.ToString()
    if (-not $changed) { break }
  }
  return $out
}

function Parse-RunConsoleCmd([string]$Path) {
  if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { Fail "run-console.cmd not found: $Path" }
  $text = Get-Content -LiteralPath $Path -Raw
  $text = Expand-CmdText -Text $text
  $flags = @{}
  foreach ($flag in @('--data', '--grant-key-file', '--grant-seed-file', '--operator-token-file')) {
    $m = [regex]::Match($text, [regex]::Escape($flag) + '\s+(?:"([^"\r\n]+)"|([^\s"\r\n]+))', [System.Text.RegularExpressions.RegexOptions]::IgnoreCase)
    if ($m.Success) {
      $flags[$flag] = if ($m.Groups[1].Success) { $m.Groups[1].Value.Trim() } else { $m.Groups[2].Value.Trim() }
    }
  }
  foreach ($flag in @('--data', '--grant-key-file', '--grant-seed-file', '--operator-token-file')) {
    if ($flags.ContainsKey($flag) -and ([string]$flags[$flag] -match '%[A-Za-z_][A-Za-z0-9_]*%')) {
      Fail "run-console.cmd $flag value '$($flags[$flag])' still contains an unexpanded %VAR% after expanding set lines; fix the kit's run-console.cmd before restoring"
    }
  }
  $seedFlag = $null
  if ($flags.ContainsKey('--grant-key-file')) { $seedFlag = '--grant-key-file' }
  elseif ($flags.ContainsKey('--grant-seed-file')) { $seedFlag = '--grant-seed-file' }
  $seedPath = if ($seedFlag) { [string]$flags[$seedFlag] } else { '' }
  return [ordered]@{
    data_dir            = [string]$flags['--data']
    seed_flag           = $seedFlag
    seed_path           = $seedPath
    seed_basename       = $(if ($seedPath) { [System.IO.Path]::GetFileName($seedPath.Replace('/', '\')) } else { '' })
    operator_token_file = [string]$flags['--operator-token-file']
  }
}

function Assert-ConsoleStopped([string]$Dir) {
  $procs = @(Get-Process -Name 'summrise-console' -ErrorAction SilentlyContinue)
  if ($procs.Count -gt 0) {
    Fail "summrise-console is running (pid $(($procs | ForEach-Object { $_.Id }) -join ',')); stop the SummriseConsole task and confirm quiescence before restoring"
  }
  $listeners = @(Get-NetTCPConnection -State Listen -LocalPort 7736 -ErrorAction SilentlyContinue)
  if ($listeners.Count -gt 0) {
    Fail ":7736 is still listening (pid $(($listeners | ForEach-Object { $_.OwningProcess }) -join ',')); the old console is not quiesced"
  }
}

function Start-ConsoleAndWait([string]$Origin, [string]$Version, [int]$TimeoutSec, [string]$ConsoleDir) {
  & schtasks.exe /run /tn SummriseConsole *> $null
  if ($LASTEXITCODE -ne 0) { Fail "schtasks /run /tn SummriseConsole failed (exit $LASTEXITCODE); start the task manually and verify /health" }
  $deadline = (Get-Date).AddSeconds($TimeoutSec)
  $last = ''
  while ((Get-Date) -lt $deadline) {
    try {
      $h = Invoke-RestMethod -Method Get -Uri ($Origin.TrimEnd('/') + '/health') -TimeoutSec 3
      $last = "status=$($h.status) version=$($h.version)"
      if ([string]$h.status -eq 'ok' -and [string]$h.version -eq $Version) {
        $page = Invoke-WebRequest -UseBasicParsing -Method Get -Uri ($Origin.TrimEnd('/') + '/') -TimeoutSec 5
        $m = [regex]::Match([string]$page.Content, 'name=["'']console-version["'']\s+content=["'']([^"'']+)["'']')
        if (-not $m.Success) { Fail 'restored console page has no console-version meta' }
        if ($m.Groups[1].Value -ne $Version) { Fail "restored console page meta $($m.Groups[1].Value) != $Version" }
        if ((Get-Process -Name 'summrise-console' -ErrorAction SilentlyContinue | Measure-Object).Count -lt 1) { Fail 'restored console /health answered but no summrise-console process is running' }
        Write-Host "PASS restored console: /health $last; page meta $($m.Groups[1].Value); console dir $ConsoleDir"
        return
      }
    } catch {
      $last = $_.Exception.Message
    }
    Start-Sleep -Milliseconds 750
  }
  Fail "restored console did not reach $Version on $Origin within ${TimeoutSec}s (last: $last); check the SummriseConsole task/log and the injected seed"
}

# ----------------------------------------------------------------------------- main
try {
  $kitFull = Get-FullPath $KitDir
  $consoleFull = Get-FullPath $ConsoleDir
  if ($kitFull -eq $consoleFull -or (Test-Under -Root $consoleFull -Path $kitFull)) {
    Fail "kit dir '$kitFull' must not be inside the console dir '$consoleFull'"
  }
  if (Test-Under -Root $kitFull -Path $consoleFull) { Fail "console dir '$consoleFull' must not be inside the kit dir '$kitFull'" }
  if (-not (Test-Path -LiteralPath $kitFull -PathType Container)) { Fail "kit dir does not exist: $kitFull" }

  $verifyScript = Join-Path $PSScriptRoot 'backup-console-host.ps1'
  if (-not (Test-Path -LiteralPath $verifyScript -PathType Leaf)) { Fail "backup-console-host.ps1 must sit beside restore-console-host.ps1 in $PSScriptRoot (needed to verify the kit)" }
  & $verifyScript -VerifyOnly -KitDir $kitFull -ExpectedConsoleSha256 $ExpectedConsoleSha256
  if ($LASTEXITCODE -ne 0) { Fail "kit verification failed (backup-console-host.ps1 -VerifyOnly exit $LASTEXITCODE); do not restore from this kit" }

  $kitConsole = Join-Path $kitFull 'console'
  if (-not (Test-Path -LiteralPath $kitConsole -PathType Container)) {
    Fail "kit '$kitFull' has no console\ tree (a state-only snapshot kit is not restorable); use a full rollback kit with console\run-console.cmd"
  }
  $kitCmd = Join-Path $kitConsole 'run-console.cmd'
  $parsed = Parse-RunConsoleCmd -Path $kitCmd
  if (-not $parsed.seed_flag -or -not $parsed.seed_path) { Fail 'kit run-console.cmd has no --grant-key-file/--grant-seed-file; cannot inject the holder seed' }
  if (-not $parsed.operator_token_file) { Fail 'kit run-console.cmd has no --operator-token-file' }
  if (-not $parsed.data_dir) { Fail 'kit run-console.cmd has no --data' }
  $seedDest = Get-FullPath $parsed.seed_path
  if (-not (Test-Under -Root $consoleFull -Path $seedDest)) { Fail "run-console.cmd seed path '$seedDest' is outside the console dir '$consoleFull'; refusing to inject a seed elsewhere" }
  $dataDest = Get-FullPath $parsed.data_dir
  # Real 9VH layout: --data C:\SummriseConsole is the console dir itself, not a data\ subdir.
  if (-not ($dataDest.Equals($consoleFull, [System.StringComparison]::OrdinalIgnoreCase) -or (Test-Under -Root $consoleFull -Path $dataDest))) {
    Fail "run-console.cmd --data '$dataDest' is outside the console dir '$consoleFull' (allowed: the console dir itself, as on 9VH, or a subdir)"
  }

  if ([string]::IsNullOrWhiteSpace($SeedSource)) { Fail '-SeedSource is required (path to the holder/re-sealed seed file; the kit is seed-free by design)' }
  $seedSrcFull = Get-FullPath $SeedSource
  if (-not (Test-Path -LiteralPath $seedSrcFull -PathType Leaf)) { Fail "seed source not found: $seedSrcFull" }
  if ((Get-Item -LiteralPath $seedSrcFull).Length -le 0) { Fail "seed source is empty: $seedSrcFull" }
  if ($seedSrcFull -eq $kitFull -or (Test-Under -Root $kitFull -Path $seedSrcFull)) { Fail "seed source must not be inside the kit dir '$kitFull' (the kit stays seed-free)" }

  $existsNonEmpty = $false
  if (Test-Path -LiteralPath $consoleFull -PathType Container) {
    $existsNonEmpty = (@(Get-ChildItem -LiteralPath $consoleFull -Force | Measure-Object).Count -gt 0)
  }
  if ($existsNonEmpty -and -not $Force) {
    Fail "console dir '$consoleFull' exists and is not empty; pass -Force to archive it as '$consoleFull.pre-restore-<TS>' and restore over it"
  }
  Assert-ConsoleStopped -Dir $consoleFull

  $stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmZ')
  $archiveDir = "$consoleFull.pre-restore-$stamp"
  if ($DryRun) {
    Write-Host "DRY-RUN restore-console-host: kit=$kitFull (verified; exe $ExpectedConsoleSha256)"
    Write-Host "DRY-RUN run-console.cmd: data=$($parsed.data_dir) seed=$($parsed.seed_flag)->$seedDest operator-token=$($parsed.operator_token_file)"
    Write-Host "DRY-RUN holder seed: $seedSrcFull ($((Get-Item -LiteralPath $seedSrcFull).Length) bytes; contents not read/printed) -> $seedDest (ACL restricted)"
    Write-Host "DRY-RUN target: $consoleFull exists-nonempty=$existsNonEmpty; archive=$(if ($existsNonEmpty) { $archiveDir } else { '(not needed)' })"
    Write-Host "DRY-RUN start: $(if ($Start) { "schtasks /run /tn SummriseConsole; poll $LocalOrigin/health for $ExpectedVersion" } else { 'not started (use -Start or schtasks /run /tn SummriseConsole manually)' })"
    Write-Host 'DRY-RUN: nothing copied, no seed injected, no task started'
    exit 0
  }
  if ($VerifyOnly) {
    Write-Host "PASS restore preconditions: kit verified; seed source present ($((Get-Item -LiteralPath $seedSrcFull).Length) bytes; contents not read); console stopped; target exists-nonempty=$existsNonEmpty force=$([bool]$Force)"
    Write-Host 'PASS READY_TO_RESTORE (no files copied, no seed injected, no task started)'
    exit 0
  }

  if ($existsNonEmpty) {
    if (Test-Path -LiteralPath $archiveDir) { Fail "archive target already exists: $archiveDir; choose a new timestamp or clean it manually" }
    Move-Item -LiteralPath $consoleFull -Destination $archiveDir
    Write-Host "archived existing console tree -> $archiveDir"
  }
  New-Item -ItemType Directory -Force -Path $consoleFull | Out-Null
  Copy-Item -Path (Join-Path $kitConsole '*') -Destination $consoleFull -Recurse -Force
  if (-not (Test-Path -LiteralPath (Join-Path $consoleFull 'summrise-console.exe') -PathType Leaf)) { Fail 'restored tree has no summrise-console.exe' }
  $restoredSha = Get-Sha256Hex -Path (Join-Path $consoleFull 'summrise-console.exe')
  if ($restoredSha -ne $ExpectedConsoleSha256.ToLowerInvariant()) { Fail "restored console exe sha $restoredSha != expected $($ExpectedConsoleSha256.ToLowerInvariant())" }

  New-Item -ItemType Directory -Force -Path (Split-Path -Parent $seedDest) | Out-Null
  Copy-Item -LiteralPath $seedSrcFull -Destination $seedDest -Force
  if ((Get-Item -LiteralPath $seedDest).Length -le 0) { Fail 'seed injection produced an empty file' }
  $aclResult = 'applied'
  try {
    & icacls.exe $seedDest /inheritance:r /grant:r "*S-1-5-18:(F)" "*S-1-5-32-544:(F)" "$($env:USERNAME):(F)" *> $null
    if ($LASTEXITCODE -ne 0) { $aclResult = "icacls-exit-$LASTEXITCODE" }
  } catch { $aclResult = 'icacls-failed' }
  Write-Host "restored console tree -> $consoleFull (exe $restoredSha); seed injected to $seedDest ($((Get-Item -LiteralPath $seedDest).Length) bytes; contents not read/printed; acl=$aclResult)"
  if ($aclResult -ne 'applied') { Write-Host "WARN seed ACL not confirmed ($aclResult); restrict '$seedDest' manually to SYSTEM/Administrators/the operator account before starting" }

  if ($Start) {
    Start-ConsoleAndWait -Origin $LocalOrigin -Version $ExpectedVersion -TimeoutSec $StartTimeoutSec -ConsoleDir $consoleFull
  } else {
    Write-Host "NEXT: start the console task (schtasks /run /tn SummriseConsole) and verify http://127.0.0.1:7736/health = $ExpectedVersion + page meta; the rollback origin switch is a separate step (hub-nginx-switch.sh --to console)"
  }
  Write-Host 'PASS restore-console-host complete (device/Electron install untouched)'
  exit 0
} catch {
  Write-Host ("restore-console-host: FAILED: " + $_.Exception.Message)
  exit 1
}
