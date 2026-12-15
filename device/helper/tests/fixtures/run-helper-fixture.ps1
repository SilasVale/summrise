param(
  [Parameter(Mandatory=$true)][string]$BundleUrl,
  [Parameter(Mandatory=$true)][ValidatePattern('^[a-fA-F0-9]{64}$')][string]$BundleSha256,
  [Parameter(Mandatory=$true)][string]$FixtureRoot,
  [Parameter(Mandatory=$true)][string]$InstalledLauncher,
  [Parameter(Mandatory=$true)][int]$ExpectedSessionId
)
$ErrorActionPreference = 'Stop'
# This runner is for controller-inspected execution only. It never accesses helper credentials,
# installed payloads, SCM, tasks, production namespaces or browser profiles.
$root = [IO.Path]::GetFullPath($FixtureRoot).TrimEnd('\')
if ([IO.Path]::GetDirectoryName($root) -ine 'C:\ProgramData\SummriseHelperFixture' -or [IO.Path]::GetFileName($root) -notmatch '^round27-[a-zA-Z0-9-]+$') { throw 'FixtureRoot must be a fresh private round27 directory' }
$ancestor = [IO.Path]::GetDirectoryName($root)
while ($ancestor) {
  if (Test-Path -LiteralPath $ancestor) {
    if ((Get-Item -LiteralPath $ancestor -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'private fixture path has a reparse point' }
  }
  $ancestor = [IO.Path]::GetDirectoryName($ancestor)
}
if (Test-Path -LiteralPath $root) { throw 'FixtureRoot already exists; use a fresh run-id' }
$launcher = Get-Item -LiteralPath $InstalledLauncher
if ($launcher.Name -ne 'summrise-launch.exe' -or $launcher.FullName.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) { throw 'InstalledLauncher must name the separately verified installed launcher' }
if ($ExpectedSessionId -le 0) { throw 'ExpectedSessionId must name the observed active interactive session' }
New-Item -ItemType Directory -Path $root | Out-Null
$archive = Join-Path $root 'download.zip'
Invoke-WebRequest -UseBasicParsing -Uri $BundleUrl -OutFile $archive
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $BundleSha256) { throw 'bundle SHA256 mismatch; nothing executed' }
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
  foreach ($entry in $zip.Entries) {
    $destination = [IO.Path]::GetFullPath((Join-Path $root $entry.FullName))
    if (-not $destination.StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'bundle contains an escaping path' }
  }
} finally { $zip.Dispose() }
Expand-Archive -LiteralPath $archive -DestinationPath $root
$inventory = Get-Content -LiteralPath (Join-Path $root 'inventory.json') -Raw | ConvertFrom-Json
foreach ($entry in $inventory.files) {
  if ($entry.path -match '[/\\]|\.\.') { throw 'inventory path is not a simple private filename' }
  $file = Get-Item -LiteralPath (Join-Path $root $entry.path)
  if ($file.Length -ne $entry.size -or (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash -ne $entry.sha256) { throw "inventory mismatch: $($entry.path)" }
}
$driver = Join-Path $root 'helper-lifecycle.exe'
$runId = Split-Path $root -Leaf
@{ run_id=$runId; device_addr='127.0.0.1:9' } | ConvertTo-Json -Compress | Set-Content -LiteralPath (Join-Path $root 'fixture-inputs.json') -Encoding ASCII
function Invoke-Fixture([string[]]$Arguments, [int]$TimeoutMs) {
  $child = Start-Process -FilePath $driver -ArgumentList $Arguments -WorkingDirectory $root -PassThru
  if (-not $child.WaitForExit($TimeoutMs)) { $child.Kill(); throw 'private driver deadline exceeded' }
  if ($child.ExitCode -ne 0) { throw "private driver failed: $($child.ExitCode); diagnostics retained in $root" }
}
function Stop-PrivateProcesses {
  # Snapshot identities, then retain each process handle and recheck creation/path before killing
  # exactly that process. No tree kill, global image kill, or process outside this root is allowed.
  $prefix = $root + '\'
  foreach ($row in @(Get-CimInstance Win32_Process)) {
    if (-not $row.ExecutablePath -or -not $row.ExecutablePath.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { continue }
    try {
      $process = Get-Process -Id $row.ProcessId -ErrorAction Stop
      $handle = $process.Handle
      if ($process.Path -ne $row.ExecutablePath -or [Math]::Abs(($process.StartTime.ToUniversalTime() - $row.CreationDate.ToUniversalTime()).TotalSeconds) -gt 0.01) { throw 'private process identity changed' }
      $process.Kill()
      if (-not $process.WaitForExit(5000)) { throw 'private process did not exit' }
      $process.Dispose()
    } catch [Microsoft.PowerShell.Commands.ProcessCommandException] { }
  }
}
try {
  # Native strict/session0/shared-NSIS cases are separate from the WTS interactive suite.
  $sessionId = [Diagnostics.Process]::GetCurrentProcess().SessionId
  if ($sessionId -eq 0) { Invoke-Fixture @('--system-checks') 180000 }
  else { 'UNEXECUTED: system/session0 cases; runner is interactive' | Set-Content (Join-Path $root 'system-unexecuted.txt') }
  Invoke-Fixture @('--eligible-sessions') 10000
  $eligible = @(Get-Content -LiteralPath (Join-Path $root 'eligible-sessions.json') -Raw | ConvertFrom-Json)
  if ($eligible.Count -ne 1 -or $eligible[0].id -ne $ExpectedSessionId -or $eligible[0].state -ne 0) {
    'UNEXECUTED: WTS suite requires exactly one eligible session, the expected active session; launcher not invoked' | Set-Content (Join-Path $root 'interactive-unexecuted.txt')
    return
  }
  # The Electron desktop shell is the only owner: stage the owner driver where the launcher
  # and the helper expect the installed surface, `desktop\SummriseDesktop.exe`.
  New-Item -ItemType Directory -Path (Join-Path $root 'desktop') | Out-Null
  Copy-Item -LiteralPath $driver -Destination (Join-Path $root 'desktop\SummriseDesktop.exe')
  # Private synthetic artifacts only: the selected interactive user must be able to write results.
  & icacls.exe $root /grant '*S-1-5-32-545:(OI)(CI)(M)' | Out-File (Join-Path $root 'private-acl.log')
  if ($LASTEXITCODE -ne 0) { throw 'private fixture ACL unavailable; launcher not invoked' }
  $launcherHash = (Get-FileHash -LiteralPath $launcher.FullName -Algorithm SHA256).Hash
  "launcher=$($launcher.FullName) sha256=$launcherHash expected_session=$ExpectedSessionId" | Set-Content (Join-Path $root 'launcher-proof.txt')
  # Existing launcher API starts ALL eligible sessions; the preflight above is mandatory.
  $launch = Start-Process -FilePath $launcher.FullName -ArgumentList @('--start-shell', '--install', ('"' + $root + '"')) -PassThru
  if (-not $launch.WaitForExit(15000) -or $launch.ExitCode -ne 0) { throw 'existing launcher could not start private WTS suite' }
  $deadline = [DateTime]::UtcNow.AddSeconds(120)
  while (-not (Test-Path -LiteralPath (Join-Path $root 'interactive-results.json'))) {
    if (Test-Path -LiteralPath (Join-Path $root 'fixture-failure.txt')) { throw 'interactive fixture failed; diagnostics retained' }
    if ([DateTime]::UtcNow -gt $deadline) { throw 'interactive fixture result deadline exceeded' }
    Start-Sleep -Milliseconds 200
  }
  Get-Content -LiteralPath (Join-Path $root 'interactive-results.json')
} finally { Stop-PrivateProcesses }
