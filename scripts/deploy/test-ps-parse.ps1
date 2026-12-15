#requires -Version 5.1
# Parse-check every deploy PowerShell script with the Windows PowerShell 5.1 parser.
# A script that does not parse must never be staged to a host: run this on a Windows
# runner (or 9VH) before copying scripts/deploy/*.ps1 into C:\SummriseRollback\staging.
$ErrorActionPreference = 'Stop'
$scripts = Get-ChildItem -LiteralPath $PSScriptRoot -Filter '*.ps1' -File |
    Where-Object { $_.Name -ne 'test-ps-parse.ps1' } |
    Sort-Object Name
if (-not $scripts) { Write-Host 'PS_PARSE_FAIL no scripts found'; exit 1 }
$failed = @()
foreach ($s in $scripts) {
    $tokens = $null
    $errors = $null
    [void][System.Management.Automation.Language.Parser]::ParseFile($s.FullName, [ref]$tokens, [ref]$errors)
    if ($errors.Count -gt 0) {
        $failed += $s.Name
        foreach ($e in $errors) {
            Write-Host ("FAIL parse {0}:{1}: {2}" -f $s.Name, $e.Extent.StartLineNumber, $e.Message)
        }
    } else {
        Write-Host ("ok parse {0}" -f $s.Name)
    }
}
if ($failed.Count -gt 0) { Write-Host ("PS_PARSE_FAIL " + ($failed -join ', ')); exit 1 }
Write-Host ("PS_PARSE_OK " + $scripts.Count + " scripts")
exit 0
