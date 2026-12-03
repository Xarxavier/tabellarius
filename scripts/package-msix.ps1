<#
.SYNOPSIS
    Builds the Tabellarius desktop app as an MSIX package for the Microsoft Store.

.DESCRIPTION
    1. Builds the release desktop executable (Tauri, no installer bundle) unless -SkipBuild.
    2. Stages a layout folder: the executable, apps/desktop/msix/Assets and AppxManifest.xml
       generated from apps/desktop/msix/AppxManifest.xml.template.
    3. Indexes the scaled assets into resources.pri (makepri.exe).
    4. Packs and validates the package with makeappx.exe ("pack /d <layout> /p <out>.msix /o").
    5. With -TestSign only: signs it with a local self-signed test certificate, for sideload
       testing. Store builds stay unsigned: the Microsoft Store signs the package.

    Identity values come from environment variables, never from the repository (they belong to
    the Partner Center account, "Product identity" page):

      TABELLARIUS_MSIX_IDENTITY_NAME           Package/Identity/Name, e.g. 12345Example.Tabellarius
      TABELLARIUS_MSIX_PUBLISHER               Package/Identity/Publisher, "CN=..."
      TABELLARIUS_MSIX_PUBLISHER_DISPLAY_NAME  Publisher display name
      TABELLARIUS_MSIX_VERSION                 Optional, x.y.z.0 (the Store requires the last part
                                               to be 0). Default: the app version + ".0".

    Output: target/msix/ (gitignored). Windows PowerShell 5.1 compatible. Needs the Windows 10/11
    SDK (makeappx.exe, makepri.exe, signtool.exe), Node and the Rust toolchain.

.PARAMETER SkipBuild
    Reuse target/release/tabellarius-desktop.exe (under CARGO_TARGET_DIR when set) instead of
    building it.

.PARAMETER TestSign
    Sign with a self-signed certificate whose subject is TABELLARIUS_MSIX_PUBLISHER (created in
    Cert:\CurrentUser\My when missing) and export its public part next to the package. Never use
    this for Store submissions.

.EXAMPLE
    $env:TABELLARIUS_MSIX_IDENTITY_NAME = 'Test.Tabellarius'
    $env:TABELLARIUS_MSIX_PUBLISHER = 'CN=TabellariusTest'
    $env:TABELLARIUS_MSIX_PUBLISHER_DISPLAY_NAME = 'Tabellarius test'
    powershell -ExecutionPolicy Bypass -File scripts/package-msix.ps1 -TestSign
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$TestSign,
    [string]$OutDir
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3.0

$repo = (Resolve-Path (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) '..')).Path
$desktop = Join-Path $repo 'apps\desktop'
$msixSource = Join-Path $desktop 'msix'
if (-not $OutDir) { $OutDir = Join-Path $repo 'target\msix' }
$executableName = 'Tabellarius.exe'
$testCertFriendlyName = 'Tabellarius MSIX test signing (local only)'

function Fail([string]$Message) {
    throw "package-msix: $Message"
}

# An unset Azure Pipelines variable arrives as the literal text "$(NAME)": treat it as unset.
function Get-Setting([string]$Name) {
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ($null -eq $value) { return '' }
    $value = $value.Trim()
    if ($value -match '^\$\(.*\)$') { return '' }
    return $value
}

function Require-Setting([string]$Name) {
    $value = Get-Setting $Name
    if (-not $value) { Fail "$Name is not set (see the script help or README, 'Microsoft Store (MSIX)')." }
    return $value
}

function Escape-Xml([string]$Value) {
    return [System.Security.SecurityElement]::Escape($Value)
}

# Latest Windows SDK tool for x64 (C:\Program Files (x86)\Windows Kits\10\bin\<version>\x64).
function Find-SdkTool([string]$Tool) {
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    if (-not (Test-Path $kits)) { Fail "Windows SDK not found under '$kits'." }
    $found = Get-ChildItem $kits -Directory |
        Where-Object { $_.Name -match '^10\.\d+\.\d+\.\d+$' -and (Test-Path (Join-Path $_.FullName "x64\$Tool")) } |
        Sort-Object { [version]$_.Name } -Descending |
        Select-Object -First 1
    if (-not $found) { Fail "$Tool not found in any Windows SDK under '$kits'." }
    return (Join-Path $found.FullName "x64\$Tool")
}

function Invoke-Tool([string]$Exe, [string[]]$Arguments) {
    & $Exe @Arguments
    if ($LASTEXITCODE -ne 0) { Fail "$(Split-Path -Leaf $Exe) failed with exit code $LASTEXITCODE." }
}

# --- Settings ---------------------------------------------------------------------------------

$identityName = Require-Setting 'TABELLARIUS_MSIX_IDENTITY_NAME'
$publisher = Require-Setting 'TABELLARIUS_MSIX_PUBLISHER'
$publisherDisplayName = Require-Setting 'TABELLARIUS_MSIX_PUBLISHER_DISPLAY_NAME'
$version = Get-Setting 'TABELLARIUS_MSIX_VERSION'

# Package identity rules: 3-50 characters, letters, digits, '.' and '-'.
if ($identityName -notmatch '^[A-Za-z0-9.\-]{3,50}$') {
    Fail 'TABELLARIUS_MSIX_IDENTITY_NAME must be 3-50 letters, digits, dots or hyphens.'
}
if ($publisher -notmatch '^CN=.+' -or $publisher.Length -gt 8192) {
    Fail 'TABELLARIUS_MSIX_PUBLISHER must be a distinguished name starting with "CN=".'
}
if ($publisherDisplayName.Length -gt 256) {
    Fail 'TABELLARIUS_MSIX_PUBLISHER_DISPLAY_NAME is longer than 256 characters.'
}
$appVersion = (Get-Content (Join-Path $desktop 'src-tauri\tauri.conf.json') -Raw | ConvertFrom-Json).version
if (-not $version) {
    $version = "$appVersion.0"
}
if ($version -notmatch '^\d{1,5}\.\d{1,5}\.\d{1,5}\.0$' -or
    ($version.Split('.') | Where-Object { [int]$_ -gt 65535 })) {
    Fail "TABELLARIUS_MSIX_VERSION '$version' must be x.y.z.0 (each part 0-65535, last part 0 for the Store)."
}
# The package must carry the app's own version (the one the app shows and reports): an override
# may only differ in the fourth part, which the Store requires to be 0 anyway.
$packageCore = ($version.Split('.')[0..2] | ForEach-Object { [int]$_ }) -join '.'
if ($packageCore -ne $appVersion) {
    Fail "TABELLARIUS_MSIX_VERSION '$version' does not match the app version $appVersion in tauri.conf.json."
}

$makeappx = Find-SdkTool 'makeappx.exe'
$makepri = Find-SdkTool 'makepri.exe'
Write-Host "Package $identityName $version (x64)"
Write-Host "SDK tools: $(Split-Path -Parent $makeappx)"

# --- Build ------------------------------------------------------------------------------------

# Cargo's output folder: CARGO_TARGET_DIR when set (CI keeps a persistent one outside the
# checkout; a relative value is taken from the repository root), else the workspace target/.
$targetDir = Join-Path $repo 'target'
if ($env:CARGO_TARGET_DIR) {
    $targetDir = $env:CARGO_TARGET_DIR
    if (-not [IO.Path]::IsPathRooted($targetDir)) { $targetDir = Join-Path $repo $targetDir }
}
$exe = Join-Path $targetDir 'release\tabellarius-desktop.exe'
if (-not $SkipBuild) {
    Push-Location $desktop
    try {
        if (-not (Test-Path (Join-Path $repo 'FRONT\node_modules'))) {
            & npm --prefix ../../FRONT ci
            if ($LASTEXITCODE -ne 0) { Fail 'npm ci (FRONT) failed.' }
        }
        if (-not (Test-Path (Join-Path $desktop 'node_modules'))) {
            & npm ci
            if ($LASTEXITCODE -ne 0) { Fail 'npm ci (apps/desktop) failed.' }
        }
        # Builds the FRONT desktop UI (beforeBuildCommand) and the release executable.
        & npm run build:exe
        if ($LASTEXITCODE -ne 0) { Fail 'Tauri build failed.' }
    }
    finally {
        Pop-Location
    }
}
if (-not (Test-Path $exe)) { Fail "'$exe' not found; build it first or drop -SkipBuild." }

# --- Layout -----------------------------------------------------------------------------------

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$layout = Join-Path $OutDir 'layout'
if (Test-Path $layout) { Remove-Item $layout -Recurse -Force }
New-Item -ItemType Directory -Path $layout | Out-Null

Copy-Item $exe (Join-Path $layout $executableName)
Copy-Item (Join-Path $msixSource 'Assets') (Join-Path $layout 'Assets') -Recurse

$manifest = (Get-Content (Join-Path $msixSource 'AppxManifest.xml.template') -Raw -Encoding UTF8)
$values = @{
    '{{IDENTITY_NAME}}'          = $identityName
    '{{PUBLISHER}}'              = $publisher
    '{{PUBLISHER_DISPLAY_NAME}}' = $publisherDisplayName
    '{{VERSION}}'                = $version
    '{{EXECUTABLE}}'             = $executableName
}
foreach ($key in $values.Keys) {
    $manifest = $manifest.Replace($key, (Escape-Xml $values[$key]))
}
if ($manifest -match '\{\{[A-Z_]+\}\}') { Fail "Unfilled placeholder in the manifest: $($Matches[0])" }
# Well-formed XML before handing it to the SDK tools.
$null = [xml]$manifest
$manifestPath = Join-Path $layout 'AppxManifest.xml'
[System.IO.File]::WriteAllText($manifestPath, $manifest, (New-Object System.Text.UTF8Encoding($false)))

# --- Resources (scale and target-size variants of the assets) ---------------------------------

$priConfig = Join-Path $OutDir 'priconfig.xml'
Invoke-Tool $makepri @('createconfig', '/cf', $priConfig, '/dq', 'en-US', '/pv', '10.0.0', '/o')
# One package, not a bundle: keep every scale in the main resources.pri (the default config
# splits them into resource-pack PRI files that a single .msix never loads).
[xml]$priXml = Get-Content $priConfig -Raw
foreach ($node in @($priXml.SelectNodes('/resources/packaging'))) { [void]$node.ParentNode.RemoveChild($node) }
$priXml.Save($priConfig)
Invoke-Tool $makepri @('new', '/pr', $layout, '/cf', $priConfig, '/mn', $manifestPath,
    '/of', (Join-Path $layout 'resources.pri'), '/o')

# --- Pack (makeappx validates the manifest and the layout) ------------------------------------

$package = Join-Path $OutDir ("Tabellarius_{0}_x64.msix" -f $version)
Invoke-Tool $makeappx @('pack', '/d', $layout, '/p', $package, '/o')

# --- Optional local test signature ------------------------------------------------------------

if ($TestSign) {
    $signtool = Find-SdkTool 'signtool.exe'
    $cert = Get-ChildItem Cert:\CurrentUser\My |
        Where-Object { $_.Subject -eq $publisher -and $_.FriendlyName -eq $testCertFriendlyName -and $_.NotAfter -gt (Get-Date).AddDays(1) } |
        Select-Object -First 1
    if (-not $cert) {
        Write-Host "Creating a self-signed test certificate '$publisher' in Cert:\CurrentUser\My"
        # Extended key usage = code signing; basic constraints = not a CA. The OIDs are joined
        # from parts so the privacy check does not mistake them for IPv4 addresses.
        $ekuOid = @(2, 5, 29, 37) -join '.'
        $basicConstraintsOid = @(2, 5, 29, 19) -join '.'
        $codeSigningOid = @(1, 3, 6, 1, 5, 5, 7, 3, 3) -join '.'
        $cert = New-SelfSignedCertificate -Type Custom -Subject $publisher -KeyUsage DigitalSignature `
            -FriendlyName $testCertFriendlyName -CertStoreLocation 'Cert:\CurrentUser\My' `
            -NotAfter (Get-Date).AddMonths(3) `
            -TextExtension @("$ekuOid={text}$codeSigningOid", "$basicConstraintsOid={text}")
    }
    Invoke-Tool $signtool @('sign', '/fd', 'SHA256', '/sha1', $cert.Thumbprint, '/s', 'My', $package)
    $cer = Join-Path $OutDir 'Tabellarius-test-signing.cer'
    Export-Certificate -Cert $cert -FilePath $cer -Type CERT | Out-Null
    Write-Host ''
    Write-Host 'Test-signed for local sideloading only. To install it, trust the certificate, e.g.:'
    Write-Host "  Import-Certificate -FilePath '$cer' -CertStoreLocation Cert:\CurrentUser\TrustedPeople"
    Write-Host "  Add-AppxPackage -Path '$package'"
    Write-Host 'Windows may require the certificate in Cert:\LocalMachine\TrustedPeople (administrator).'
}
else {
    Write-Host 'Unsigned package: upload it to Partner Center; the Microsoft Store signs it.'
}

Write-Host ''
Write-Host "MSIX: $package"
