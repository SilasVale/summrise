#requires -Version 5.1
<#
.SYNOPSIS
Phase 1 (9VH / DESKTOP-9VH92BJ) seed-free rollback-kit + snapshot + audit export for the 2.0.50 console.

.DESCRIPTION
Two-step flow (taskbook §5.2): while the console is still RUNNING, run `-ExportAuditOnly -KitDir <kit>` to
export the audit (operator token read in memory, never printed); then STOP the console task and run the
full backup against the same -KitDir (it copies the quiesced live tree and snapshot and requires the
console to be stopped). `-AuditExportFile` accepts a pre-exported audit file instead; `-SkipAuditExport`
records the audit gap explicitly (acceptance requires the audit).

The real 9VH store root (survey 2026-12-16) is C:\SummriseConsole itself: run-console.cmd passes
`--data C:\SummriseConsole`, so the state files sit beside the exe (there is no C:\SummriseConsole\data).
The data root is read from run-console.cmd's --data (resolved under -ConsoleDir) or overridden with
-DataDir; it must be the console dir or a subdir of it. A state-only snapshot copies only the present
allowlist state files (workspace.json, tokens.json, devices.json, codes.json, join-codes.json,
connections.json, peer-revocations.json) plus sessions.json, operator.token, console-token.json and
audit.db*; absent join-codes.json/peer-revocations.json is normal (5/7 state files on 9VH).

Creates C:\SummriseRollback\2.0.50-<TS>\ (the "rollback kit" for Drill A / D0):
  console\                live console binary, run-console.cmd, operator.token, present state files, .bak-*  (NO seed, NO page\)
  console.sha256          "<sha256>  console/<path>" over every file in console\ (full kit only)
  snapshot\data\          state-only snapshot: present state files + sessions/operator token/audit db/console-token (NO page/, NO exe, NO seed)
  snapshot.sha256         "<sha256>  snapshot/data/<path>" over every file in snapshot\data\
  audit\audit-export.jsonl audit export fetched from the running console (operator token in memory only)
  backup.json             receipt (mode, data_dir, hashes, parsed flags, excluded seed names, counts; no secrets)
  console-console.log     optional copy of C:\SummriseConsole\console.log (outside console\, not manifest)

  -StateOnly  write only snapshot\, snapshot.sha256, audit\ and backup.json (mode=state-only; no console\
              tree). For a migration snapshot this is smaller and avoids copying exe/page/baks, but it is
              NOT a restorable console kit; restore-console-host.ps1 refuses it.

The grant/root seed is NEVER copied into the kit: seed-named files found in the console tree are excluded
and recorded by NAME only. The holder/re-sealed seed is re-injected by restore-console-host.ps1.
The console task is NOT stopped by this script; stop it only in the cutover window (Phase E).

-DryRun      plan and validate read-only (no files written, no audit export request)
-VerifyOnly  verify an existing -KitDir (full or state-only; write nothing)
-DataDir     override the data root parsed from run-console.cmd --data (must equal or be under -ConsoleDir)
-StateOnly   state-only snapshot kit (no console\ tree; not restorable); cannot combine with -ExportAuditOnly
-ExportAuditOnly  audit export step only (console must be running): writes <kit>\audit\audit-export.jsonl
-AuditExportFile  copy a pre-exported audit file into the kit instead of calling /auth + /audit/export
-SkipAuditExport  record the audit gap explicitly (receipt warns; acceptance requires an audit export)

Exit codes: 0 ok, 1 verification/operation failure, 2 usage. Never prints tokens or seed contents.
Quiesce the console before a state snapshot: tokens.json drifts while the console runs. Run elevated (the
console tree/data are administrator-owned). Requires -Version 5.1 (Windows PowerShell). No Python on 9VH:
verify on 9VH with -VerifyOnly, or copy the kit to vm2 and run scripts/deploy/verify-rollback-kit.py.
#>
[CmdletBinding()]
param(
  [string]$ConsoleDir = 'C:\SummriseConsole',
  [string]$DataDir = '',
  [string]$KitDir = '',
  [string]$ExpectedConsoleSha256 = 'bf55e3a46b720dd9623aa854e5acf8e658a560d6e5b4af2a7575d69638775303',
  [string]$AuditOrigin = 'http://127.0.0.1:7736',
  [string]$AuthRoute = '/auth',
  [string]$AuditExportRoute = '/audit/export',
  [string[]]$ExcludedSeedNames = @('grant.seed', 'grant.key', 'subkey.seed', 'subkey.cert.json'),
  [string]$AuditExportFile = '',
  [switch]$ExportAuditOnly,
  [switch]$StateOnly,
  [switch]$SkipAuditExport,
  [switch]$DryRun,
  [switch]$VerifyOnly
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$script:Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$script:ExcludedDirNames = @('page')
$script:ShaPattern = '^[0-9a-fA-F]{64}$'
$script:StateFileNames = @('workspace.json', 'tokens.json', 'devices.json', 'codes.json',
  'join-codes.json', 'connections.json', 'peer-revocations.json')
$script:StateAuxNames = @('sessions.json', 'operator.token', 'console-token.json')

function Fail([string]$Message) { throw $Message }

function Get-Sha256Hex([string]$Path) {
  (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

function Write-Utf8NoBom([string]$Path, [string]$Text) {
  [System.IO.File]::WriteAllText($Path, $Text, $script:Utf8NoBom)
}

function Get-FullPath([string]$Path) {
  return [System.IO.Path]::GetFullPath($Path).TrimEnd('\')
}

function Get-RelPath([string]$Root, [string]$Path) {
  $r = [System.IO.Path]::GetFullPath($Root).TrimEnd('\')
  $p = [System.IO.Path]::GetFullPath($Path)
  if ($p.StartsWith($r + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
    return $p.Substring($r.Length + 1)
  }
  return $p
}

function Test-SeedName([string]$Name, [string[]]$Extra) {
  $low = $Name.ToLowerInvariant()
  foreach ($e in @($ExcludedSeedNames) + @($Extra)) {
    if (-not [string]::IsNullOrWhiteSpace($e) -and $low -eq $e.ToLowerInvariant()) { return $true }
  }
  if ($low -like '*.seed') { return $true }
  if ($low -like 'grant.*' -or $low -like 'subkey.*' -or $low -like 'root.*') { return $true }
  return $false
}

function Parse-RunConsoleCmd([string]$Path) {
  if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { Fail "run-console.cmd not found: $Path" }
  $text = Get-Content -LiteralPath $Path -Raw
  $flags = @{}
  foreach ($flag in @('--data', '--grant-key-file', '--grant-seed-file', '--operator-token-file', '--bind', '--port')) {
    $pattern = [regex]::Escape($flag) + '\s+"?([^"\r\n]+?)"?(?=\s|$)'
    $m = [regex]::Match($text, $pattern, [System.Text.RegularExpressions.RegexOptions]::IgnoreCase)
    if ($m.Success) { $flags[$flag] = $m.Groups[1].Value.Trim() }
  }
  $seedFlag = $null
  if ($flags.ContainsKey('--grant-key-file')) { $seedFlag = '--grant-key-file' }
  elseif ($flags.ContainsKey('--grant-seed-file')) { $seedFlag = '--grant-seed-file' }
  $seedPath = if ($seedFlag) { [string]$flags[$seedFlag] } else { '' }
  $seedBase = if ($seedPath) { [System.IO.Path]::GetFileName($seedPath.Replace('/', '\')) } else { '' }
  return [ordered]@{
    data_dir           = [string]$flags['--data']
    seed_flag          = $seedFlag
    seed_path          = $seedPath
    seed_basename      = $seedBase
    operator_token_file = [string]$flags['--operator-token-file']
    bind               = [string]$flags['--bind']
    port               = [string]$flags['--port']
  }
}

function Copy-TreeFiltered([string]$Source, [string]$Dest, [string[]]$SeedExtras) {
  if (-not (Test-Path -LiteralPath $Source -PathType Container)) { Fail "source directory missing: $Source" }
  if (-not (Test-Path -LiteralPath $Dest -PathType Container)) { New-Item -ItemType Directory -Force -Path $Dest | Out-Null }
  foreach ($item in @(Get-ChildItem -LiteralPath $Source -Force)) {
    if ($item.PSIsContainer) {
      if ($script:ExcludedDirNames -contains $item.Name) { continue }
      Copy-TreeFiltered -Source $item.FullName -Dest (Join-Path $Dest $item.Name) -SeedExtras $SeedExtras
    } else {
      if (Test-SeedName -Name $item.Name -Extra $SeedExtras) { continue }
      if ($item.Name -match '^console\.log') { continue }
      Copy-Item -LiteralPath $item.FullName -Destination (Join-Path $Dest $item.Name) -Force
    }
  }
}

function Get-FilesUnder([string]$Root) {
  if (-not (Test-Path -LiteralPath $Root -PathType Container)) { return @() }
  return @(Get-ChildItem -LiteralPath $Root -Recurse -File -Force | Sort-Object FullName)
}

function Get-DetectedSeedNames([string]$Root, [string[]]$Extra) {
  $names = @()
  foreach ($f in @(Get-FilesUnder -Root $Root)) {
    if (Test-SeedName -Name $f.Name -Extra $Extra) {
      $names += (Get-RelPath -Root $Root -Path $f.FullName)
    }
  }
  return @($names | Sort-Object -Unique)
}

function Get-ManifestRows([string]$ManifestPath) {
  $rows = @()
  $n = 0
  foreach ($line in @(Get-Content -LiteralPath $ManifestPath)) {
    $n++
    if ([string]::IsNullOrWhiteSpace($line)) { continue }
    $m = [regex]::Match($line.Trim(), '^([0-9a-fA-F]{64})\s+\*?(.+)$')
    if (-not $m.Success) { Fail "$(Split-Path -Leaf $ManifestPath) line ${n} is not '<sha256>  <path>'" }
    $rows += [pscustomobject]@{ Hash = $m.Groups[1].Value.ToLowerInvariant(); Path = $m.Groups[2].Value.Trim().Replace('\', '/') }
  }
  return $rows
}

function Get-ConsoleState([string]$Dir) {
  $exe = Join-Path $Dir 'summrise-console.exe'
  $cmd = Join-Path $Dir 'run-console.cmd'
  if (-not (Test-Path -LiteralPath $Dir -PathType Container)) { Fail "console dir not found: $Dir" }
  if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { Fail "live console exe not found: $exe" }
  if (-not (Test-Path -LiteralPath $cmd -PathType Leaf)) { Fail "run-console.cmd not found: $cmd" }
  $actual = Get-Sha256Hex -Path $exe
  if ($actual -ne $ExpectedConsoleSha256.ToLowerInvariant()) {
    Fail "live console sha256 $actual != expected $($ExpectedConsoleSha256.ToLowerInvariant()); reconcile the live binary and expected hash before making a kit (STOP)"
  }
  $parsed = Parse-RunConsoleCmd -Path $cmd
  if (-not $parsed.data_dir) { Fail "run-console.cmd does not name --data" }
  if (-not $parsed.seed_flag) { Fail "run-console.cmd has no --grant-key-file/--grant-seed-file; holder seed re-injection path unknown (STOP)" }
  if (-not $parsed.operator_token_file) { Fail "run-console.cmd does not name --operator-token-file" }
  return [pscustomobject]@{ Exe = $exe; Cmd = $cmd; Sha256 = $actual; Size = (Get-Item -LiteralPath $exe).Length; Parsed = $parsed }
}

function Get-ObjProp($Obj, [string]$Name) {
  if ($null -eq $Obj) { return $null }
  if ($Obj.PSObject.Properties.Name -contains $Name) { return $Obj.$Name }
  return $null
}

function Resolve-DataRoot([string]$ConsoleRoot, $Parsed, [string]$Override) {
  $raw = ''
  if (-not [string]::IsNullOrWhiteSpace($Override)) { $raw = $Override }
  elseif ($Parsed -and $Parsed.data_dir) { $raw = [string]$Parsed.data_dir }
  else { $raw = $ConsoleRoot }
  if (-not [System.IO.Path]::IsPathRooted($raw)) { $raw = Join-Path $ConsoleRoot $raw }
  $full = Get-FullPath $raw
  if (-not (Test-Path -LiteralPath $full -PathType Container)) {
    Fail "console data dir not found: $full (from run-console.cmd --data or -DataDir); the real 9VH store root is C:\SummriseConsole"
  }
  if (-not ($full.Equals($ConsoleRoot, [System.StringComparison]::OrdinalIgnoreCase) -or $full.StartsWith($ConsoleRoot + '\', [System.StringComparison]::OrdinalIgnoreCase))) {
    Fail "console data dir '$full' is outside the console dir '$ConsoleRoot'; refusing to snapshot outside the console tree"
  }
  return $full
}

function Get-StateSnapshotPlan([string]$ConsoleRoot, [string]$DataRoot) {
  $plan = @()
  $seen = @{}
  foreach ($n in @($script:StateFileNames + $script:StateAuxNames)) {
    $src = Join-Path $DataRoot $n
    if (-not (Test-Path -LiteralPath $src -PathType Leaf) -and $n -eq 'operator.token') {
      $alt = Join-Path $ConsoleRoot $n
      if (Test-Path -LiteralPath $alt -PathType Leaf) { $src = $alt }
    }
    if ((Test-Path -LiteralPath $src -PathType Leaf) -and -not $seen.ContainsKey($n)) {
      $kind = if ($script:StateFileNames -contains $n) { 'state' } else { 'aux' }
      $plan += [pscustomobject]@{ Source = $src; Name = $n; Kind = $kind }
      $seen[$n] = $true
    }
  }
  foreach ($f in @(Get-ChildItem -LiteralPath $DataRoot -File -Force | Sort-Object Name)) {
    if ($f.Name -like 'audit.db*' -and -not $seen.ContainsKey($f.Name)) {
      $plan += [pscustomobject]@{ Source = $f.FullName; Name = $f.Name; Kind = 'audit-db' }
      $seen[$f.Name] = $true
    }
  }
  return @($plan)
}

function Copy-StateSnapshot([string]$ConsoleRoot, [string]$DataRoot, [string]$Dest) {
  $plan = @(Get-StateSnapshotPlan -ConsoleRoot $ConsoleRoot -DataRoot $DataRoot)
  if ($plan.Count -eq 0) { Fail "no state files found under data dir '$DataRoot' (run-console.cmd --data)" }
  if (-not (Test-Path -LiteralPath $Dest -PathType Container)) { New-Item -ItemType Directory -Force -Path $Dest | Out-Null }
  foreach ($p in $plan) { Copy-Item -LiteralPath $p.Source -Destination (Join-Path $Dest $p.Name) -Force }
  return @($plan)
}

function Write-ManifestFile([string]$Root, [string]$KitRoot, [string]$OutPath) {
  $lines = @()
  foreach ($f in @(Get-ChildItem -LiteralPath $Root -Recurse -File -Force | Sort-Object FullName)) {
    $rel = (Get-RelPath -Root $KitRoot -Path $f.FullName).Replace('\', '/')
    $lines += ((Get-Sha256Hex -Path $f.FullName) + '  ' + $rel)
  }
  if ($lines.Count -eq 0) { Fail "no files to manifest under $Root" }
  Write-Utf8NoBom -Path $OutPath -Text (($lines -join "`n") + "`n")
  return @($lines)
}

function Test-KitManifest([string]$ManifestPath, [string]$KitRoot, [string]$BaseRel, [string[]]$MustCover, [string[]]$MustList) {
  if (-not (Test-Path -LiteralPath $ManifestPath -PathType Leaf)) {
    return [pscustomobject]@{ Ok = $false; Problems = @("missing $(Split-Path -Leaf $ManifestPath)"); Rows = @() }
  }
  try { $rows = @(Get-ManifestRows -ManifestPath $ManifestPath) } catch {
    return [pscustomobject]@{ Ok = $false; Problems = @($_.Exception.Message); Rows = @() }
  }
  $problems = @()
  $names = @()
  foreach ($row in $rows) {
    $names += $row.Path.Split('/')[-1]
    $candidates = @((Join-Path $KitRoot ($row.Path.Replace('/', '\'))))
    if ($BaseRel -and -not $row.Path.StartsWith($BaseRel + '/')) {
      $candidates += @((Join-Path (Join-Path $KitRoot $BaseRel.Replace('/', '\')) ($row.Path.Replace('/', '\'))))
    }
    $found = $null
    foreach ($c in $candidates) { if (Test-Path -LiteralPath $c -PathType Leaf) { $found = $c; break } }
    if (-not $found) { $problems += "missing $($row.Path)"; continue }
    $h = Get-Sha256Hex -Path $found
    if ($h -ne $row.Hash) { $problems += "sha mismatch $($row.Path)" }
  }
  foreach ($need in @($MustCover)) { if ($names -notcontains $need) { $problems += "manifest does not cover $need" } }
  foreach ($need in @($MustList)) { if ($names -notcontains $need) { $problems += "manifest does not list $need" } }
  return [pscustomobject]@{ Ok = ($problems.Count -eq 0); Problems = @($problems); Rows = @($rows) }
}

function Test-Kit([string]$Dir, [switch]$RequireAudit, [string]$ConsoleDir = 'C:\SummriseConsole') {
  if (-not (Test-Path -LiteralPath $Dir -PathType Container)) { Fail "kit dir does not exist: $Dir" }
  $console = Join-Path $Dir 'console'
  $exe = Join-Path $console 'summrise-console.exe'
  $cmd = Join-Path $console 'run-console.cmd'
  $token = Join-Path $console 'operator.token'
  $consoleManifest = Join-Path $Dir 'console.sha256'
  $snapshot = Join-Path $Dir 'snapshot\data'
  $snapshotManifest = Join-Path $Dir 'snapshot.sha256'
  $receiptPath = Join-Path $Dir 'backup.json'
  $audit = Join-Path $Dir 'audit\audit-export.jsonl'
  $problems = @()
  $receipt = $null
  if (Test-Path -LiteralPath $receiptPath -PathType Leaf) {
    try { $receipt = Get-Content -LiteralPath $receiptPath -Raw | ConvertFrom-Json } catch { $problems += 'backup.json is not a valid receipt' }
  } else { $problems += 'missing backup.json' }

  $hasConsole = Test-Path -LiteralPath $console -PathType Container
  $mode = 'full'
  $receiptMode = [string](Get-ObjProp $receipt 'mode')
  if (-not [string]::IsNullOrWhiteSpace($receiptMode)) { $mode = $receiptMode }
  elseif (-not $hasConsole) { $mode = 'state-only' }
  if (($mode -ne 'full') -and ($mode -ne 'state-only')) { $problems += "receipt mode '$mode' is not full|state-only" }
  if (($mode -eq 'full') -and (-not $hasConsole)) { $problems += 'mode=full but console\ is missing' }
  if (($mode -eq 'state-only') -and $hasConsole) { $problems += 'mode=state-only but console\ is present (layout mismatch)' }

  if (-not (Test-Path -LiteralPath $snapshot -PathType Container)) { $problems += 'missing snapshot\data\' }
  if (-not (Test-Path -LiteralPath $snapshotManifest -PathType Leaf)) { $problems += 'missing snapshot.sha256' }
  if ($mode -eq 'full') {
    foreach ($p in @($exe, $cmd, $token, $consoleManifest)) {
      if (-not (Test-Path -LiteralPath $p -PathType Leaf)) { $problems += "missing $(Get-RelPath -Root $Dir -Path $p)" }
    }
  } elseif (-not (Test-Path -LiteralPath (Join-Path $snapshot 'operator.token') -PathType Leaf)) {
    $problems += 'missing snapshot\data\operator.token'
  }

  # State object: full kit re-reads console/run-console.cmd; state-only reads the receipt record.
  $state = $null
  for ($i = 0; $i -lt 1; $i++) {
    if ($mode -eq 'full') {
      if ($hasConsole) { try { $state = Get-ConsoleState -Dir $console } catch { $problems += $_.Exception.Message } }
      break
    }
    $recSha = [string](Get-ObjProp $receipt 'live_console_sha256')
    if (-not $recSha) { $recSha = [string](Get-ObjProp $receipt 'expected_console_sha256') }
    $receiptCmd = Get-ObjProp $receipt 'run_console_cmd'
    if (-not $recSha) { $problems += 'state-only receipt has no live_console_sha256' }
    if ($null -eq $receiptCmd) { $problems += 'state-only receipt has no run_console_cmd'; break }
    # The backup receipt records the parsed run-console.cmd fields (data_dir, seed_flag, ...);
    # accept a raw flag map too so a hand-built or older receipt still verifies.
    $dataArg = [string](Get-ObjProp $receiptCmd 'data_dir')
    if (-not $dataArg) { $dataArg = [string](Get-ObjProp $receiptCmd '--data') }
    $seedKey = [string](Get-ObjProp $receiptCmd 'seed_path')
    $seedFl = [string](Get-ObjProp $receiptCmd 'seed_flag')
    if (-not $seedKey) { $seedKey = [string](Get-ObjProp $receiptCmd '--grant-key-file'); $seedFl = '--grant-key-file' }
    if (-not $seedKey) { $seedKey = [string](Get-ObjProp $receiptCmd '--grant-seed-file'); $seedFl = '--grant-seed-file' }
    if ($seedKey -and -not $seedFl) { $seedFl = '--grant-key-file' }
    $tokenArg = [string](Get-ObjProp $receiptCmd 'operator_token_file')
    if (-not $tokenArg) { $tokenArg = [string](Get-ObjProp $receiptCmd '--operator-token-file') }
    $bindArg = [string](Get-ObjProp $receiptCmd 'bind')
    if (-not $bindArg) { $bindArg = [string](Get-ObjProp $receiptCmd '--bind') }
    $portArg = [string](Get-ObjProp $receiptCmd 'port')
    if (-not $portArg) { $portArg = [string](Get-ObjProp $receiptCmd '--port') }
    $parsedObj = [ordered]@{
      data_dir = $dataArg; seed_flag = $(if ($seedKey) { $seedFl } else { '' }); seed_path = $seedKey
      seed_basename = $(if ($seedKey) { [System.IO.Path]::GetFileName($seedKey.Replace('/', '\')) } else { '' })
      operator_token_file = $tokenArg; bind = $bindArg; port = $portArg
    }
    if (-not $dataArg) { $problems += 'receipt run_console_cmd has no --data' }
    if (-not $seedKey) { $problems += 'receipt run_console_cmd has no --grant-key-file/--grant-seed-file' }
    if (-not $tokenArg) { $problems += 'receipt run_console_cmd has no --operator-token-file' }
    $state = [pscustomobject]@{
      Sha256 = $recSha
      Size = $(if ($null -ne (Get-ObjProp $receipt 'console_size_bytes')) { [int64](Get-ObjProp $receipt 'console_size_bytes') } else { 0 })
      Parsed = [pscustomobject]$parsedObj
    }
  }

  # Manifests: snapshot.sha256 always; console.sha256 only for a full kit.
  $manifestEntries = 0
  $snapHashes = @()
  if (Test-Path -LiteralPath $snapshot -PathType Container) {
    $snapFilesForManifest = @(Get-FilesUnder -Root $snapshot)
    $snapHashes = @($snapFilesForManifest | ForEach-Object { $_.Name })
  }
  if (Test-Path -LiteralPath $snapshotManifest -PathType Leaf) {
    $sm = Test-KitManifest -ManifestPath $snapshotManifest -KitRoot $Dir -BaseRel 'snapshot/data' -MustCover @() -MustList $snapHashes
    if (-not $sm.Ok) { $problems += @($sm.Problems | ForEach-Object { "snapshot.sha256: $_" }) }
    foreach ($row in @($sm.Rows)) {
      if (-not $row.Path.StartsWith('snapshot/data/')) { $problems += "snapshot.sha256 entry outside snapshot/data: $($row.Path)" }
    }
    $rSnapSha = [string](Get-ObjProp $receipt 'snapshot_manifest_sha256')
    if ($rSnapSha -and ((Get-Sha256Hex -Path $snapshotManifest) -ne $rSnapSha.ToLowerInvariant())) {
      $problems += 'snapshot.sha256 does not match backup.json snapshot_manifest_sha256'
    }
  }
  if (($mode -eq 'full') -and (Test-Path -LiteralPath $consoleManifest -PathType Leaf)) {
    $cm = Test-KitManifest -ManifestPath $consoleManifest -KitRoot $Dir -BaseRel 'console' -MustCover @('summrise-console.exe', 'run-console.cmd', 'operator.token') -MustList @()
    if (-not $cm.Ok) { $problems += @($cm.Problems | ForEach-Object { "console.sha256: $_" }) }
    $manifestEntries = @($cm.Rows).Count
    $rConSha = [string](Get-ObjProp $receipt 'console_manifest_sha256')
    if ($rConSha -and ((Get-Sha256Hex -Path $consoleManifest) -ne $rConSha.ToLowerInvariant())) {
      $problems += 'console.sha256 does not match backup.json console_manifest_sha256'
    }
  }

  # Snapshot must be state-only; JSON decodes; required state files present (real 5/7 is valid).
  $jsonNames = @()
  if (Test-Path -LiteralPath $snapshot -PathType Container) {
    $snapNames = @(Get-ChildItem -LiteralPath $snapshot -File -Force | ForEach-Object { $_.Name })
    foreach ($n in $snapNames) {
      if (-not (($script:StateFileNames -contains $n) -or ($script:StateAuxNames -contains $n) -or ($n -like 'audit.db*'))) {
        $problems += "snapshot\data contains non-state file: $n"
      }
    }
    foreach ($f in @(Get-ChildItem -LiteralPath $snapshot -Filter '*.json' -File -Force)) {
      try { $null = Get-Content -LiteralPath $f.FullName -Raw | ConvertFrom-Json } catch { $problems += "snapshot\data\$($f.Name) is not valid JSON" }
      if ($f.Name -ne 'console-token.json') { $jsonNames += $f.Name }
    }
    foreach ($need in @('workspace.json', 'tokens.json', 'devices.json')) {
      if ($snapNames -notcontains $need) { $problems += "snapshot\data\$need missing" }
    }
  }

  # Seed-free: names only, never contents.
  $seedExtras = @()
  if ($state) { $seedExtras += @($state.Parsed.seed_basename) }
  $seedHits = @()
  foreach ($root in @($console, (Join-Path $Dir 'snapshot'), (Join-Path $Dir 'audit'))) {
    foreach ($f in @(Get-FilesUnder -Root $root)) {
      if (Test-SeedName -Name $f.Name -Extra $seedExtras) {
        $rel = Get-RelPath -Root $Dir -Path $f.FullName
        if ($seedHits -notcontains $rel) { $seedHits += $rel }
      }
    }
  }
  if ($seedHits.Count -gt 0) { $problems += ('SEED FILE(S) IN KIT (remove before use): ' + ($seedHits -join ', ')) }

  # Audit export.
  if (-not (Test-Path -LiteralPath $audit -PathType Leaf)) {
    if ($RequireAudit) { $problems += 'audit\audit-export.jsonl absent (required)' } else { Write-Host 'WARN audit\audit-export.jsonl absent (verify again with -RequireAudit for the acceptance gate)' }
  } elseif ((Get-Item -LiteralPath $audit).Length -le 0) { $problems += 'audit\audit-export.jsonl is empty' }

  # Receipt.
  if ($receipt) {
    $rs = [string](Get-ObjProp $receipt 'live_console_sha256')
    if (-not $rs) { $rs = [string](Get-ObjProp $receipt 'expected_console_sha256') }
    if (-not $rs) { $problems += 'backup.json has no live_console_sha256/expected_console_sha256' }
    elseif ($state -and ($rs.ToLowerInvariant() -ne $state.Sha256.ToLowerInvariant())) { $problems += 'backup.json receipt sha does not match the kit console exe' }
    if ($receipt.PSObject.Properties.Name -notcontains 'excluded_seed_files') { $problems += 'backup.json has no excluded_seed_files' }
    if ($receipt.PSObject.Properties.Name -notcontains 'state_files_present') { $problems += 'backup.json has no state_files_present' }
    if ($receipt.PSObject.Properties.Name -notcontains 'snapshot_files') { $problems += 'backup.json has no snapshot_files' }
  }

  if ($problems.Count -gt 0) { Fail ("kit verification failed: " + ($problems -join '; ')) }
  $snapCount = @(Get-FilesUnder -Root $snapshot).Count
  return [pscustomobject]@{
    Sha256 = $state.Sha256; Size = $state.Size; Parsed = $state.Parsed; Mode = $mode
    ManifestEntries = $manifestEntries; DataJson = $jsonNames.Count; SnapshotFiles = $snapCount
    AuditBytes = $(if (Test-Path -LiteralPath $audit -PathType Leaf) { (Get-Item -LiteralPath $audit).Length } else { 0 })
    ExcludedSeeds = @($receipt.excluded_seed_files)
  }
}

function Get-ConsoleRunningReason {
  $procs = @(Get-Process -Name 'summrise-console' -ErrorAction SilentlyContinue)
  if ($procs.Count -gt 0) { return "summrise-console process running (pid $(($procs | ForEach-Object { $_.Id }) -join ','))" }
  $listeners = @(Get-NetTCPConnection -State Listen -LocalPort 7736 -ErrorAction SilentlyContinue)
  if ($listeners.Count -gt 0) { return ":7736 still listening (pid $(($listeners | ForEach-Object { $_.OwningProcess }) -join ','))" }
  return ''
}

function Assert-ConsoleStopped {
  $reason = Get-ConsoleRunningReason
  if ($reason) { Fail "console is not quiesced ($reason); stop the SummriseConsole task and record the stop time before copying the tree (export the audit first with -ExportAuditOnly while it is running)" }
}

function Invoke-AuditExport([string]$ConsoleTree, [string]$OutFile) {
  $tokenPath = Join-Path $ConsoleTree 'operator.token'
  if (-not (Test-Path -LiteralPath $tokenPath -PathType Leaf)) { Fail "operator.token not found: $tokenPath" }
  $opToken = $null; $sessionToken = $null; $authBody = $null; $auth = $null
  try {
    $opToken = ([System.IO.File]::ReadAllText($tokenPath)).Trim()
    if ([string]::IsNullOrWhiteSpace($opToken)) { Fail 'operator.token is empty; cannot export audit' }
    $authBody = @{ token = $opToken } | ConvertTo-Json -Compress
    $authUri = $AuditOrigin.TrimEnd('/') + $AuthRoute
    try {
      $auth = Invoke-RestMethod -Method Post -Uri $authUri -ContentType 'application/json' -Body $authBody -TimeoutSec 15
    } catch {
      $code = ''
      try { if ($_.Exception.Response) { $code = [string][int]$_.Exception.Response.StatusCode } } catch { $code = '' }
      Fail ("audit auth failed (HTTP $code); no export written. Do not paste the token; check the console task/route")
    }
    $sessionToken = [string]$auth.token
    if ([string]::IsNullOrWhiteSpace($sessionToken)) { Fail 'audit auth returned no session token' }
    $exportUri = $AuditOrigin.TrimEnd('/') + $AuditExportRoute
    try {
      Invoke-WebRequest -UseBasicParsing -Method Get -Uri $exportUri -Headers @{ authorization = "Bearer $sessionToken" } -OutFile $OutFile -TimeoutSec 120 | Out-Null
    } catch {
      $code = ''
      try { if ($_.Exception.Response) { $code = [string][int]$_.Exception.Response.StatusCode } } catch { $code = '' }
      Fail ("audit export failed (HTTP $code); inspect the console audit route and retry before decommission")
    }
  } finally {
    Remove-Variable -Name opToken, sessionToken, authBody, auth -ErrorAction SilentlyContinue
    $opToken = $null; $sessionToken = $null; $authBody = $null; $auth = $null
  }
  if (-not (Test-Path -LiteralPath $OutFile -PathType Leaf)) { Fail 'audit export produced no file' }
  $bytes = (Get-Item -LiteralPath $OutFile).Length
  if ($bytes -le 0) { Fail 'audit export is empty' }
  return $bytes
}

# ----------------------------------------------------------------------------- main
if ($VerifyOnly) {
  if ([string]::IsNullOrWhiteSpace($KitDir)) { Write-Host 'backup-console-host: -VerifyOnly requires -KitDir'; exit 2 }
  try {
    $v = Test-Kit -Dir $KitDir -RequireAudit:$false
    Write-Host ("PASS kit $KitDir (mode=$($v.Mode)): console manifest $($v.ManifestEntries) entries, $($v.DataJson) state JSON files, $($v.SnapshotFiles) snapshot files, audit $($v.AuditBytes) bytes; live console sha $($v.Sha256)")
    Write-Host ("PASS seed-free: excluded seeds recorded by name only: " + (($v.ExcludedSeeds | ForEach-Object { [string]$_ }) -join ', '))
    exit 0
  } catch {
    Write-Host ("FAIL verify: " + $_.Exception.Message)
    exit 1
  }
}

try {
  if ([string]::IsNullOrWhiteSpace($KitDir)) {
    $stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmZ')
    $KitDir = Join-Path 'C:\SummriseRollback' ("2.0.50-" + $stamp)
  }
  $consoleFull = [System.IO.Path]::GetFullPath($ConsoleDir).TrimEnd('\')
  $kitFull = [System.IO.Path]::GetFullPath($KitDir).TrimEnd('\')
  if ($kitFull.Equals($consoleFull, [System.StringComparison]::OrdinalIgnoreCase) -or $kitFull.StartsWith($consoleFull + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
    Fail "kit dir '$kitFull' must not be the console dir or inside it (the live tree must not be able to delete the kit)"
  }
  if ($consoleFull.StartsWith($kitFull + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
    Fail "console dir '$consoleFull' must not be inside the kit dir '$kitFull'"
  }
  if ($StateOnly -and $ExportAuditOnly) { Fail '-StateOnly cannot be combined with -ExportAuditOnly' }
  $existing = Test-Path -LiteralPath $kitFull
  $preAudit = Join-Path $kitFull 'audit\audit-export.jsonl'
  if ($existing) {
    foreach ($c in @(Get-ChildItem -LiteralPath $kitFull -Force)) {
      if ($c.PSIsContainer -and $c.Name -eq 'audit') {
        foreach ($ac in @(Get-ChildItem -LiteralPath $c.FullName -Force)) {
          if ($ac.Name -ne 'audit-export.jsonl') { Fail "kit dir '$kitFull' already exists with unexpected contents (audit\$($ac.Name)); choose a new timestamped -KitDir" }
        }
      } else {
        Fail "kit dir '$kitFull' already exists and is not empty; choose a new timestamped -KitDir (never overwrite a rollback kit)"
      }
    }
  }

  if ($ExportAuditOnly) {
    if ($SkipAuditExport) { Fail '-ExportAuditOnly cannot be combined with -SkipAuditExport' }
    if ($DryRun) {
      Write-Host "DRY-RUN audit export only: console=$consoleFull -> $preAudit via $($AuditOrigin.TrimEnd('/'))$AuthRoute + $AuditExportRoute (operator token read in memory; never printed)"
      Write-Host 'DRY-RUN: no request sent, no files written, console untouched'
      exit 0
    }
    $runningReason = Get-ConsoleRunningReason
    if (-not $runningReason) { Fail 'audit export needs the console running; start SummriseConsole and run -ExportAuditOnly before stopping it (or use -AuditExportFile after stopping)' }
    New-Item -ItemType Directory -Force -Path (Join-Path $kitFull 'audit') | Out-Null
    $bytes = Invoke-AuditExport -ConsoleTree $consoleFull -OutFile $preAudit
    Write-Host "PASS audit export: $bytes bytes -> $preAudit (token/session never printed)"
    Write-Host "NEXT: stop the SummriseConsole task and run the full backup against the same -KitDir '$kitFull'"
    exit 0
  }

  $state = Get-ConsoleState -Dir $consoleFull
  $dataRoot = Resolve-DataRoot -ConsoleRoot $consoleFull -Parsed $state.Parsed -Override $DataDir
  $statePlanPreview = @(Get-StateSnapshotPlan -ConsoleRoot $consoleFull -DataRoot $dataRoot)
  $seedNames = @(Get-DetectedSeedNames -Root $consoleFull -Extra @($state.Parsed.seed_basename))
  $excludedSeedList = @((@($seedNames) + @($state.Parsed.seed_basename)) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) } | Sort-Object -Unique)
  if ($DryRun) {
    $runningReason = Get-ConsoleRunningReason
    $quiesced = if ($runningReason) { 'NO: ' + $runningReason } else { 'yes' }
    $auditPlan = if (-not [string]::IsNullOrWhiteSpace($AuditExportFile)) { "-AuditExportFile $AuditExportFile" } elseif (Test-Path -LiteralPath $preAudit -PathType Leaf) { 'pre-exported kit\audit\audit-export.jsonl' } elseif ($SkipAuditExport) { 'SKIPPED by -SkipAuditExport' } else { 'MISSING: run -ExportAuditOnly while the console is up, or pass -AuditExportFile' }
    Write-Host "DRY-RUN backup-console-host: mode=$(if ($StateOnly) { 'state-only snapshot (no console tree; not restorable)' } else { 'full' }); console=$consoleFull (exe sha $($state.Sha256), $($state.Size) bytes)"
    Write-Host "DRY-RUN kit=$kitFull (existing=$(if ($existing) { 'yes' } else { 'no' }); pre-exported-audit=$(if (Test-Path -LiteralPath $preAudit -PathType Leaf) { 'yes' } else { 'no' }))"
    Write-Host "DRY-RUN console-quiesced=$quiesced (the state snapshot and full backup refuse while the console is running; tokens.json drifts while it runs)"
    Write-Host "DRY-RUN run-console.cmd: data=$($state.Parsed.data_dir) seed=$($state.Parsed.seed_flag) -> $($state.Parsed.seed_basename) operator-token=$($state.Parsed.operator_token_file) bind=$($state.Parsed.bind) port=$($state.Parsed.port)"
    Write-Host "DRY-RUN data root=$dataRoot (real 9VH root is C:\SummriseConsole, from run-console.cmd --data; -DataDir overrides); state plan=$(@($statePlanPreview).Count) file(s): $((@($statePlanPreview | ForEach-Object { $_.Name })) -join ', ')"
    Write-Host "DRY-RUN excluded seeds (names only): $(if ($excludedSeedList.Count) { $excludedSeedList -join ', ' } else { 'none detected' })"
    Write-Host "DRY-RUN excluded dirs: $($script:ExcludedDirNames -join ', '); console.log copied outside console\"
    if ($StateOnly) {
      Write-Host "DRY-RUN plan: state-only snapshot -> kit\snapshot\data\; snapshot.sha256; audit <- $auditPlan; backup.json (mode=state-only; no console\; not restorable)"
    } else {
      Write-Host "DRY-RUN plan: console\ -> kit\console\; state-only snapshot -> kit\snapshot\data\; console.sha256; snapshot.sha256; audit <- $auditPlan; backup.json (mode=full)"
    }
    Write-Host 'DRY-RUN: nothing written, no audit request sent, console untouched'
    exit 0
  }

  Assert-ConsoleStopped

  if (-not $existing) { New-Item -ItemType Directory -Force -Path $kitFull | Out-Null }
  $consoleOut = Join-Path $kitFull 'console'
  $snapshotOut = Join-Path $kitFull 'snapshot\data'
  $auditOut = Join-Path $kitFull 'audit'
  $mode = if ($StateOnly) { 'state-only' } else { 'full' }
  if (-not $StateOnly) {
    New-Item -ItemType Directory -Force -Path $consoleOut, $snapshotOut, $auditOut | Out-Null
    Copy-TreeFiltered -Source $consoleFull -Dest $consoleOut -SeedExtras @($state.Parsed.seed_basename)
  } else {
    New-Item -ItemType Directory -Force -Path $snapshotOut, $auditOut | Out-Null
  }
  $statePlan = @(Copy-StateSnapshot -ConsoleRoot $consoleFull -DataRoot $dataRoot -Dest $snapshotOut)
  $stateFilePresent = @($statePlan | Where-Object { $script:StateFileNames -contains $_.Name } | ForEach-Object { $_.Name } | Sort-Object)
  $stateFileAbsent = @($script:StateFileNames | Where-Object { $stateFilePresent -notcontains $_ })
  $logSrc = Join-Path $consoleFull 'console.log'
  if ((-not $StateOnly) -and (Test-Path -LiteralPath $logSrc -PathType Leaf)) { Copy-Item -LiteralPath $logSrc -Destination (Join-Path $kitFull 'console-console.log') -Force }

  # audit export: pre-exported (while the console was running), a supplied file, or explicitly skipped
  $auditPath = Join-Path $auditOut 'audit-export.jsonl'
  $auditStatus = 'skipped'
  $auditBytes = 0
  $warnings = @()
  if (-not [string]::IsNullOrWhiteSpace($AuditExportFile)) {
    $auditSrc = Get-FullPath $AuditExportFile
    if (-not (Test-Path -LiteralPath $auditSrc -PathType Leaf)) { Fail "audit export file not found: $auditSrc" }
    if ((Get-Item -LiteralPath $auditSrc).Length -le 0) { Fail "audit export file is empty: $auditSrc" }
    if ($auditSrc -eq $kitFull -or $auditSrc.StartsWith($kitFull + '\', [System.StringComparison]::OrdinalIgnoreCase)) { Fail "-AuditExportFile must not be inside the kit dir '$kitFull'" }
    Copy-Item -LiteralPath $auditSrc -Destination $auditPath -Force
    $auditBytes = (Get-Item -LiteralPath $auditPath).Length
    $auditStatus = 'provided-file'
    Write-Host "audit export: $auditBytes bytes copied from -AuditExportFile -> audit\audit-export.jsonl (contents not printed)"
  } elseif (Test-Path -LiteralPath $auditPath -PathType Leaf) {
    $auditBytes = (Get-Item -LiteralPath $auditPath).Length
    if ($auditBytes -le 0) { Fail 'pre-exported audit\audit-export.jsonl is empty' }
    $auditStatus = 'pre-exported'
    Write-Host "audit export: $auditBytes bytes already exported -> audit\audit-export.jsonl"
  } elseif ($SkipAuditExport) {
    $auditStatus = 'skipped'
    $warnings += 'audit export skipped by -SkipAuditExport; acceptance requires an audit export (run -ExportAuditOnly with the console up, or pass -AuditExportFile)'
    Write-Host 'WARN audit export skipped by -SkipAuditExport'
  } else {
    Fail 'audit export missing: while the console is running run -ExportAuditOnly against this -KitDir, stop the console, then re-run; or pass -AuditExportFile / -SkipAuditExport'
  }

  # Manifests: console.sha256 for a full kit; snapshot.sha256 always (state-only snapshot).
  $manifestOut = Join-Path $kitFull 'console.sha256'
  $snapshotManifestOut = Join-Path $kitFull 'snapshot.sha256'
  $manifestLines = @()
  $consoleManifestSha = $null
  if (-not $StateOnly) {
    $manifestLines = @(Write-ManifestFile -Root $consoleOut -KitRoot $kitFull -OutPath $manifestOut)
    $consoleManifestSha = Get-Sha256Hex -Path $manifestOut
  }
  $snapshotManifestLines = @(Write-ManifestFile -Root $snapshotOut -KitRoot $kitFull -OutPath $snapshotManifestOut)
  $snapshotManifestSha = Get-Sha256Hex -Path $snapshotManifestOut

  $snapshotCount = @(Get-FilesUnder -Root $snapshotOut).Count
  $dataJsonCount = @(Get-ChildItem -LiteralPath $snapshotOut -Filter '*.json' -File | Where-Object { $_.Name -ne 'console-token.json' }).Count
  $receipt = [ordered]@{
    schema                     = 1
    tool                       = 'backup-console-host.ps1'
    at                         = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    computer                   = $env:COMPUTERNAME
    user                       = $env:USERNAME
    mode                       = $mode
    kit_dir                    = $kitFull
    console_dir                = $consoleFull
    data_dir                   = $dataRoot
    data_dir_source            = $(if (-not [string]::IsNullOrWhiteSpace($DataDir)) { '-DataDir override' } else { 'run-console.cmd --data' })
    expected_console_sha256    = $ExpectedConsoleSha256.ToLowerInvariant()
    live_console_sha256        = $state.Sha256
    console_size_bytes         = $state.Size
    run_console_cmd            = $state.Parsed
    excluded_seed_files        = @($excludedSeedList)
    excluded_dir_names         = @($script:ExcludedDirNames)
    excluded_log_patterns      = @('console.log*')
    state_only_allowlist       = @($script:StateFileNames)
    state_present_files        = @($stateFilePresent)
    state_absent_files         = @($stateFileAbsent)
    snapshot_state_file_names  = @($script:StateFileNames)
    snapshot_aux_names         = @($script:StateAuxNames + @('audit.db*'))
    console_files              = @($manifestLines).Count
    manifest_entries           = @($manifestLines).Count
    manifest_path              = $(if ($StateOnly) { $null } else { 'console.sha256' })
    console_manifest_sha256    = $consoleManifestSha
    snapshot_path              = 'snapshot\data'
    snapshot_files             = $snapshotCount
    snapshot_manifest_path     = 'snapshot.sha256'
    snapshot_manifest_sha256   = $snapshotManifestSha
    snapshot_manifest_entries  = @($snapshotManifestLines).Count
    state_files_present        = @($stateFilePresent)
    state_files_absent         = @($stateFileAbsent)
    data_json_files            = $dataJsonCount
    audit_export_status        = $auditStatus
    audit_export_path          = 'audit\audit-export.jsonl'
    audit_export_bytes         = $auditBytes
    console_log_copy           = $(if (Test-Path -LiteralPath (Join-Path $kitFull 'console-console.log') -PathType Leaf) { 'console-console.log' } else { $null })
    warnings                   = @($warnings)
    seed_in_kit                = $false
  }
  Write-Utf8NoBom -Path (Join-Path $kitFull 'backup.json') -Text (($receipt | ConvertTo-Json -Depth 6) + "`n")

  # verify what was just made (restorability now, not after failure)
  $v = Test-Kit -Dir $kitFull -RequireAudit:($auditStatus -ne 'skipped')
  Write-Host ("PASS backup kit: $kitFull (mode=$mode)")
  Write-Host ("PASS live console exe sha256 $($v.Sha256) ($($v.Size) bytes) matches expected")
  Write-Host ("PASS manifests: console $($v.ManifestEntries) entries, snapshot $($v.SnapshotFiles) files; state JSON $($v.DataJson); state files present $($stateFilePresent.Count)/7 (absent: $(if ($stateFileAbsent.Count) { $stateFileAbsent -join ', ' } else { 'none' })); audit $($v.AuditBytes) bytes")
  Write-Host ("PASS seed-free kit: excluded by name only: " + $(if ($excludedSeedList.Count) { $excludedSeedList -join ', ' } else { 'none detected' }))
  if ($StateOnly) {
    Write-Host 'NEXT: copy snapshot\data (state only, secret) to vm2 for migration; this is a state-only snapshot kit, NOT a restorable console kit; keep the holder seed offline'
  } else {
    Write-Host 'NEXT: copy snapshot\data (state only, secret) to vm2 for migration; keep the full kit on C:\SummriseRollback; holder seed stays offline'
  }
  exit 0
} catch {
  Write-Host ("backup-console-host: FAILED: " + $_.Exception.Message)
  exit 1
}
