<#
.SYNOPSIS
    Generates a new Ed25519 key pair for signing the desktop update manifest (desktop.json).

.DESCRIPTION
    Runs `tabellarius-sign keygen` (crates/tabellarius-update-signing, built from this repository;
    no other tool is downloaded) and shows where each half goes:

      TABELLARIUS_UPDATE_SIGNING_KEY   secret key: a SECRET pipeline variable (lock icon) of the
                                       pipeline that builds the desktop app; nowhere else
      TABELLARIUS_UPDATE_PUBLIC_KEY    public key: a plain pipeline variable; compiled into every
                                       desktop build, which then refuses unsigned manifests

    The secret key is never written to a file. By default it is printed once to this console;
    with -SecretToClipboard it is put on the clipboard instead and not printed. Keep an offline
    backup of it (a password manager): losing it means rotating the key (see "Desktop updates" in
    docs/ARCHITECTURE.md).

    Windows PowerShell 5.1 compatible.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/new-update-key.ps1 -SecretToClipboard
#>
[CmdletBinding()]
param(
    [switch]$SecretToClipboard
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3.0

$repo = (Resolve-Path (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) '..')).Path
Push-Location $repo
try {
    $output = & cargo run -q --locked -p tabellarius-update-signing --bin tabellarius-sign -- keygen
    if ($LASTEXITCODE -ne 0) { throw 'new-update-key: tabellarius-sign keygen failed.' }
}
finally {
    Pop-Location
}

$secret = $null
$public = $null
foreach ($line in $output) {
    if ($line -match '^TABELLARIUS_UPDATE_SIGNING_KEY=(.+)$') { $secret = $Matches[1] }
    elseif ($line -match '^TABELLARIUS_UPDATE_PUBLIC_KEY=(.+)$') { $public = $Matches[1] }
}
$output = $null
if (-not $secret -or -not $public) { throw 'new-update-key: unexpected output from tabellarius-sign.' }

Write-Host ''
Write-Host 'Public key (plain pipeline variable TABELLARIUS_UPDATE_PUBLIC_KEY):'
Write-Host "  $public"
Write-Host ''
if ($SecretToClipboard) {
    Set-Clipboard -Value $secret
    Write-Host 'Secret key: copied to the clipboard (not printed).'
}
else {
    Write-Host 'Secret key (SECRET pipeline variable TABELLARIUS_UPDATE_SIGNING_KEY):'
    Write-Host "  $secret"
}
$secret = $null
Write-Host ''
Write-Host 'Next steps:'
Write-Host '  1. In the pipeline that builds the desktop app, add TABELLARIUS_UPDATE_SIGNING_KEY as a'
Write-Host '     secret variable (lock icon) and TABELLARIUS_UPDATE_PUBLIC_KEY as a plain variable.'
Write-Host '  2. Keep an offline backup of the secret key; never commit it or paste it into a file in'
Write-Host '     this repository. Clear the clipboard / console once it is stored.'
Write-Host '  3. Run the pipeline: the guard step checks the pair, desktop.json.sig is published, and'
Write-Host '     builds from now on refuse unsigned manifests. Rotating a key that installed copies'
Write-Host '     already trust: see "Desktop updates" in docs/ARCHITECTURE.md.'
