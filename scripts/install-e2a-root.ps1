# Install the Summrise E2a internal code-signing root on a managed Windows device and verify
# the publisher on the installed payload (and optionally a downloaded Setup).
#
# Run from an elevated PowerShell on 9VH/84T during a rollout window:
#   powershell -ExecutionPolicy Bypass -File scripts\install-e2a-root.ps1 -InstallDir "C:\Program Files\Summrise"
#   powershell -ExecutionPolicy Bypass -File scripts\install-e2a-root.ps1 -Setup "C:\Users\op\Downloads\SummriseSetup-2.2.16-canary.exe"
#
# The root is committed at device/installer/signing/summrise-internal-root.cer. The expected
# SHA-256 is pinned here so a swapped root cannot be installed silently. External machines do not
# trust this root; E2b public trust is a separate OWNER decision.
param(
  [string]$RootPath = (Join-Path $PSScriptRoot '..\device\installer\signing\summrise-internal-root.cer'),
  [string]$InstallDir = 'C:\Program Files\Summrise',
  [string]$Setup = '',
  [string]$ExpectedRootSha256 = '6b67429e20201ba7a214cde0497c001898d3afc2d31084ad8331993d745adc40',
  [string]$ExpectedSubject = 'CN=Summrise Internal Code Signing'
)

$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $RootPath -PathType Leaf)) {
  throw "root certificate not found: $RootPath"
}
$actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $RootPath).Hash.ToLowerInvariant()
if ($actual -ne $ExpectedRootSha256.ToLowerInvariant()) {
  throw "root certificate SHA-256 mismatch: expected $ExpectedRootSha256, got $actual"
}

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
  throw 'install-e2a-root.ps1 must run elevated (Administrator) to write the machine trust stores'
}

foreach ($store in @('Cert:\LocalMachine\Root', 'Cert:\LocalMachine\TrustedPublisher')) {
  $existing = Get-ChildItem $store | Where-Object { $_.Thumbprint -eq (New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($RootPath)).Thumbprint }
  if ($null -eq $existing) {
    Import-Certificate -FilePath $RootPath -CertStoreLocation $store | Out-Null
    Write-Host "installed root into $store"
  } else {
    Write-Host "root already present in $store"
  }
}
$root = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($RootPath)
Write-Host "E2a root: subject=$($root.Subject) thumbprint=$($root.Thumbprint) sha256=$actual"

$targets = @()
if ($InstallDir -ne '' -and (Test-Path -LiteralPath $InstallDir -PathType Container)) {
  foreach ($name in @('summrise-launch.exe', 'summrise-device.exe', 'summrise-helper.exe')) {
    $candidate = Join-Path $InstallDir $name
    if (Test-Path -LiteralPath $candidate -PathType Leaf) { $targets += $candidate }
  }
  $desktop = Join-Path $InstallDir 'desktop\SummriseDesktop.exe'
  if (Test-Path -LiteralPath $desktop -PathType Leaf) { $targets += $desktop }
}
if ($Setup -ne '') {
  if (-not (Test-Path -LiteralPath $Setup -PathType Leaf)) { throw "setup not found: $Setup" }
  $targets += $Setup
}
if ($targets.Count -eq 0) {
  throw 'no installed payload or Setup was found to verify; pass -InstallDir or -Setup'
}

foreach ($file in $targets) {
  $sig = Get-AuthenticodeSignature -LiteralPath $file
  if ($sig.Status -ne 'Valid') {
    throw "signature is $($sig.Status) for $file"
  }
  if ($sig.SignerCertificate.Subject -notlike "*$ExpectedSubject*") {
    throw "unexpected signer for ${file}: $($sig.SignerCertificate.Subject)"
  }
  Write-Host "verified: $file ($($sig.SignerCertificate.Subject))"
}
Write-Host 'E2a internal-trust verification passed. SmartScreen/public trust (E2b) remains open.'
