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

Creates C:\SummriseRollback\2.0.50-<TS>\ (the "rollback kit" for Drill A / D0):
  console\                live console binary, run-console.cmd, operator.token, data\, .bak-*  (NO seed)
  snapshot\data\          read-only state snapshot (NO page/, NO seed)
  audit\audit-export.jsonl audit export fetched from the running console (operator token in memory only)
  console.sha256          "<sha256>  console/<path>" over every file in console\
  backup.json             receipt (hashes, parsed flags, excluded seed names, counts; no secrets)
  console-console.log     optional copy of C:\SummriseConsole\console.log (outside console\, not manifest)

The grant/root seed is NEVER copied into the kit: seed-named files found in the console tree are excluded
and recorded by NAME only. The holder/re-sealed seed is re-injected by restore-console-host.ps1.
The console task is NOT stopped by this script; stop it only in the cutover window (Phase E).

-DryRun      plan and validate read-only (no files written, no audit export request)
-VerifyOnly  verify an existing -KitDir (restorability check; write nothing)
-ExportAuditOnly  audit export step only (console must be running): writes <kit>\audit\audit-export.jsonl
-AuditExportFile  copy a pre-exported audit file into the kit instead of calling /auth + /audit/export
-SkipAuditExport  record the audit gap explicitly (receipt warns; acceptance requires an audit export)

Exit codes: 0 ok, 1 verification/operation failure, 2 usage. Never prints tokens or seed contents.
Run elevated (the console tree/data are administrator-owned). Requires -Version 5.1 (Windows PowerShell).
#>
[CmdletBinding()]
param(
  [string]$ConsoleDir = 'C:\SummriseConsole',
  [string]$KitDir = '',
  [string]$ExpectedConsoleSha256 = 'bf55e3a46b720dd9623aa854e5acf8e658a560d6e5b4af2a7575d69638775303',
  [string]$AuditOrigin = 'http://127.0.0.1:7736',
  [string]$AuthRoute = '/auth',
  [string]$AuditExportRoute = '/audit/export',
  [string[]]$ExcludedSeedNames = @('grant.seed', 'grant.key', 'subkey.seed', 'subkey.cert.json'),
  [string]$AuditExportFile = '',
  [switch]$ExportAuditOnly,
  [switch]$SkipAuditExport,
  [switch]$DryRun,
  [switch]$VerifyOnly
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$script:Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$script:ExcludedDirNames = @('page')
$script:ShaPattern = '^[0-9a-fA-F]{64}$'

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
    if (-not $m.Success) { Fail "console.sha256 line ${n} is not '<sha256>  <path>'" }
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

function Test-Kit([string]$Dir, [switch]$RequireAudit, [string]$ConsoleDir = 'C:\SummriseConsole') {
  if (-not (Test-Path -LiteralPath $Dir -PathType Container)) { Fail "kit dir does not exist: $Dir" }
  $console = Join-Path $Dir 'console'
  $exe = Join-Path $console 'summrise-console.exe'
  $cmd = Join-Path $console 'run-console.cmd'
  $token = Join-Path $console 'operator.token'
  $dataDir = Join-Path $console 'data'
  $manifest = Join-Path $Dir 'console.sha256'
  $receiptPath = Join-Path $Dir 'backup.json'
  $audit = Join-Path $Dir 'audit\audit-export.jsonl'
  $snapshot = Join-Path $Dir 'snapshot\data'
  $problems = @()
  foreach ($p in @($exe, $cmd, $token, $manifest, $receiptPath)) {
    if (-not (Test-Path -LiteralPath $p -PathType Leaf)) { $problems += "missing $(Get-RelPath -Root $Dir -Path $p)" }
  }
  if (-not (Test-Path -LiteralPath $dataDir -PathType Container)) { $problems += 'missing console\data\' }
  if ($problems.Count -gt 0) { Fail ("kit layout incomplete: " + ($problems -join '; ')) }
  $state = Get-ConsoleState -Dir $console
  if (-not (Test-Path -LiteralPath $token -PathType Leaf) -or (Get-Item -LiteralPath $token).Length -le 0) { $problems += 'console\operator.token missing or empty' }
  if (-not (Test-Path -LiteralPath $audit -PathType Leaf)) {
    if ($RequireAudit) { $problems += 'audit\audit-export.jsonl absent (required)' } else { Write-Host 'WARN audit\audit-export.jsonl absent (verify again with -RequireAudit for the acceptance gate)' }
  } elseif ((Get-Item -LiteralPath $audit).Length -le 0) { $problems += 'audit\audit-export.jsonl is empty' }

  # seed-free: names only, never contents
  $seedExtras = @($state.Parsed.seed_basename)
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

  # manifest: every row hashes the file it names; covers exe/cmd/token
  $rows = @(Get-ManifestRows -ManifestPath $manifest)
  $listed = @()
  foreach ($row in $rows) {
    $p = Join-Path $Dir ($row.Path.Replace('/', '\'))
    if (-not (Test-Path -LiteralPath $p -PathType Leaf)) { $p = Join-Path $console ($row.Path.Replace('/', '\')) }
    if (-not (Test-Path -LiteralPath $p -PathType Leaf)) { $problems += "manifest entry missing: $($row.Path)"; continue }
    $listed += $row.Path.ToLowerInvariant()
    $h = Get-Sha256Hex -Path $p
    if ($h -ne $row.Hash) { $problems += "manifest hash mismatch: $($row.Path)" }
  }
  foreach ($need in @('summrise-console.exe', 'run-console.cmd', 'operator.token')) {
    $covered = $false
    foreach ($l in $listed) {
      if ($l -eq $need -or $l -eq "console/$need") { $covered = $true }
    }
    if (-not $covered) { $problems += "manifest does not cover $need" }
  }

  # data JSON decodes; required state files present
  $jsonNames = @()
  foreach ($f in @(Get-ChildItem -LiteralPath $dataDir -Filter '*.json' -File)) {
    try { $null = Get-Content -LiteralPath $f.FullName -Raw | ConvertFrom-Json } catch { $problems += "console\data\$($f.Name) is not valid JSON" }
    $jsonNames += $f.Name
  }
  foreach ($need in @('workspace.json', 'tokens.json', 'devices.json')) {
    if ($jsonNames -notcontains $need) { $problems += "console\data\$need missing" }
  }

  # receipt
  $receipt = $null
  try {
    $receipt = Get-Content -LiteralPath $receiptPath -Raw | ConvertFrom-Json
    $rs = ''
    if ($receipt.PSObject.Properties.Name -contains 'live_console_sha256') { $rs = [string]$receipt.live_console_sha256 }
    if (-not $rs -and ($receipt.PSObject.Properties.Name -contains 'expected_console_sha256')) { $rs = [string]$receipt.expected_console_sha256 }
    if ($rs.ToLowerInvariant() -ne $state.Sha256) { $problems += 'backup.json receipt sha does not match the kit console exe' }
    if ($receipt.PSObject.Properties.Name -notcontains 'excluded_seed_files') { $problems += 'backup.json has no excluded_seed_files' }
  } catch {
    $problems += 'backup.json is not a valid receipt'
  }

  if ($problems.Count -gt 0) { Fail ("kit verification failed: " + ($problems -join '; ')) }
  $snapCount = @(Get-FilesUnder -Root $snapshot).Count
  return [pscustomobject]@{
    Sha256 = $state.Sha256; Size = $state.Size; Parsed = $state.Parsed
    ManifestEntries = $rows.Count; DataJson = $jsonNames.Count; SnapshotFiles = $snapCount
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
    Write-Host ("PASS kit $KitDir: $($v.ManifestEntries) manifest entries, $($v.DataJson) data JSON files, $($v.SnapshotFiles) snapshot files, audit $($v.AuditBytes) bytes; console exe $($v.Sha256)")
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
  $seedNames = @(Get-DetectedSeedNames -Root $consoleFull -Extra @($state.Parsed.seed_basename))
  $excludedSeedList = @((@($seedNames) + @($state.Parsed.seed_basename)) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) } | Sort-Object -Unique)
  if ($DryRun) {
    $runningReason = Get-ConsoleRunningReason
    $quiesced = if ($runningReason) { 'NO: ' + $runningReason } else { 'yes' }
    $auditPlan = if (-not [string]::IsNullOrWhiteSpace($AuditExportFile)) { "-AuditExportFile $AuditExportFile" } elseif (Test-Path -LiteralPath $preAudit -PathType Leaf) { 'pre-exported kit\audit\audit-export.jsonl' } elseif ($SkipAuditExport) { 'SKIPPED by -SkipAuditExport' } else { 'MISSING: run -ExportAuditOnly while the console is up, or pass -AuditExportFile' }
    Write-Host "DRY-RUN backup-console-host: console=$consoleFull (exe sha $($state.Sha256), $($state.Size) bytes)"
    Write-Host "DRY-RUN kit=$kitFull (existing=$(if ($existing) { 'yes' } else { 'no' }); pre-exported-audit=$(if (Test-Path -LiteralPath $preAudit -PathType Leaf) { 'yes' } else { 'no' }))"
    Write-Host "DRY-RUN console-quiesced=$quiesced (the full backup refuses while the console is running)"
    Write-Host "DRY-RUN run-console.cmd: data=$($state.Parsed.data_dir) seed=$($state.Parsed.seed_flag) -> $($state.Parsed.seed_basename) operator-token=$($state.Parsed.operator_token_file) bind=$($state.Parsed.bind) port=$($state.Parsed.port)"
    Write-Host "DRY-RUN excluded seeds (names only): $(if ($excludedSeedList.Count) { $excludedSeedList -join ', ' } else { 'none detected' })"
    Write-Host "DRY-RUN excluded dirs: $($script:ExcludedDirNames -join ', '); console.log copied outside console\"
    Write-Host "DRY-RUN plan: copy console\ -> kit\console\; data\ -> kit\snapshot\data\; console.sha256; audit <- $auditPlan; backup.json"
    Write-Host 'DRY-RUN: nothing written, no audit request sent, console untouched'
    exit 0
  }

  Assert-ConsoleStopped

  if (-not $existing) { New-Item -ItemType Directory -Force -Path $kitFull | Out-Null }
  $consoleOut = Join-Path $kitFull 'console'
  $snapshotOut = Join-Path $kitFull 'snapshot\data'
  $auditOut = Join-Path $kitFull 'audit'
  New-Item -ItemType Directory -Force -Path $consoleOut, $snapshotOut, $auditOut | Out-Null

  Copy-TreeFiltered -Source $consoleFull -Dest $consoleOut -SeedExtras @($state.Parsed.seed_basename)
  $dataSrc = Join-Path $consoleFull 'data'
  if (-not (Test-Path -LiteralPath $dataSrc -PathType Container)) { Fail "console data dir not found: $dataSrc" }
  Copy-TreeFiltered -Source $dataSrc -Dest $snapshotOut -SeedExtras @($state.Parsed.seed_basename)
  $logSrc = Join-Path $consoleFull 'console.log'
  if (Test-Path -LiteralPath $logSrc -PathType Leaf) { Copy-Item -LiteralPath $logSrc -Destination (Join-Path $kitFull 'console-console.log') -Force }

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

  # manifest over console\ only (kit-relative, forward slashes); UTF-8 without BOM
  $manifestOut = Join-Path $kitFull 'console.sha256'
  $manifestLines = @()
  foreach ($f in @(Get-ChildItem -LiteralPath $consoleOut -Recurse -File -Force | Sort-Object FullName)) {
    $rel = (Get-RelPath -Root $kitFull -Path $f.FullName).Replace('\', '/')
    $manifestLines += ((Get-Sha256Hex -Path $f.FullName) + '  ' + $rel)
  }
  if ($manifestLines.Count -eq 0) { Fail 'no files were copied into the kit console\ dir' }
  Write-Utf8NoBom -Path $manifestOut -Text (($manifestLines -join "`n") + "`n")

  $snapshotCount = @(Get-FilesUnder -Root $snapshotOut).Count
  $dataJsonCount = @(Get-ChildItem -LiteralPath (Join-Path $consoleOut 'data') -Filter '*.json' -File).Count
  $receipt = [ordered]@{
    schema                     = 1
    tool                       = 'backup-console-host.ps1'
    at                         = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    computer                   = $env:COMPUTERNAME
    user                       = $env:USERNAME
    kit_dir                    = $kitFull
    console_dir                = $consoleFull
    expected_console_sha256    = $ExpectedConsoleSha256.ToLowerInvariant()
    live_console_sha256        = $state.Sha256
    console_size_bytes         = $state.Size
    run_console_cmd            = $state.Parsed
    excluded_seed_files        = @($excludedSeedList)
    excluded_dir_names         = @($script:ExcludedDirNames)
    excluded_log_patterns      = @('console.log*')
    console_files              = @($manifestLines).Count
    manifest_entries           = @($manifestLines).Count
    manifest_path              = 'console.sha256'
    snapshot_path              = 'snapshot\data'
    snapshot_files             = $snapshotCount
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
  Write-Host ("PASS backup kit: $kitFull")
  Write-Host ("PASS live console exe sha256 $($v.Sha256) ($($v.Size) bytes) matches expected")
  Write-Host ("PASS manifest $($v.ManifestEntries) entries; data JSON $($v.DataJson); snapshot files $($v.SnapshotFiles); audit $($v.AuditBytes) bytes")
  Write-Host ("PASS seed-free kit: excluded by name only: " + $(if ($excludedSeedList.Count) { $excludedSeedList -join ', ' } else { 'none detected' }))
  Write-Host 'NEXT: copy snapshot\data (state only, secret) to vm2 for migration; keep the kit on C:\SummriseRollback; holder seed stays offline'
  exit 0
} catch {
  Write-Host ("backup-console-host: FAILED: " + $_.Exception.Message)
  exit 1
}
