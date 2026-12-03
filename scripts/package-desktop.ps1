<#
.SYNOPSIS
    Packages the Tabellarius desktop app for the one-line installer (/install.ps1).

.DESCRIPTION
    Builds the release executable (Tauri, no installer bundle) unless -SkipBuild, then writes to
    -OutDir (normally the website's wwwroot/downloads):

      tabellarius-<version>-win-x64.zip   Tabellarius.exe (portable: the UI is embedded and the
                                          C runtime is linked statically), LICENSE.txt, README.txt
      desktop.json                        { version, file, sha256, size, date }, read by
                                          /install.ps1 and the app's update check (both verify
                                          the size and SHA-256) and by the website's download page

    Build-time app settings are taken from the environment, as for any desktop build:
    TABELLARIUS_STATS_URL, TABELLARIUS_PRIVACY_URL, TABELLARIUS_UPDATE_URL,
    TABELLARIUS_UPDATE_PUBLIC_KEY, TABELLARIUS_GRAPH_CLIENT_ID.
    The manifest is signed afterwards (CI step "Sign the update manifest"):
    cargo run -p tabellarius-update-signing --bin tabellarius-sign -- sign <OutDir>/desktop.json
    Windows PowerShell 5.1 compatible.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/package-desktop.ps1 -OutDir target/downloads
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$OutDir,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3.0

$repo = (Resolve-Path (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) '..')).Path
$desktop = Join-Path $repo 'apps\desktop'
# Cargo's output folder: CARGO_TARGET_DIR when set (CI keeps a persistent one outside the
# checkout; a relative value is taken from the repository root), else the workspace target/.
$targetDir = Join-Path $repo 'target'
if ($env:CARGO_TARGET_DIR) {
    $targetDir = $env:CARGO_TARGET_DIR
    if (-not [IO.Path]::IsPathRooted($targetDir)) { $targetDir = Join-Path $repo $targetDir }
}
$exe = Join-Path $targetDir 'release\tabellarius-desktop.exe'

function Fail([string]$Message) { throw "package-desktop: $Message" }

$version = [string]((Get-Content (Join-Path $desktop 'src-tauri\tauri.conf.json') -Raw | ConvertFrom-Json).version)
if ($version -notmatch '^[0-9A-Za-z.+-]+$') { Fail "unexpected version '$version' in tauri.conf.json" }

# Unset Azure Pipelines variables arrive as the literal "$(NAME)": never compile those in.
foreach ($name in 'TABELLARIUS_STATS_URL', 'TABELLARIUS_PRIVACY_URL', 'TABELLARIUS_UPDATE_URL', 'TABELLARIUS_UPDATE_PUBLIC_KEY', 'TABELLARIUS_GRAPH_CLIENT_ID', 'TABELLARIUS_GRAPH_SCOPES') {
    $value = [Environment]::GetEnvironmentVariable($name)
    if ($null -ne $value -and $value.Trim() -match '^\$\(.*\)$') {
        [Environment]::SetEnvironmentVariable($name, $null)
    }
}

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
        & npm run build:exe
        if ($LASTEXITCODE -ne 0) { Fail 'Tauri build failed.' }
    }
    finally {
        Pop-Location
    }
}
if (-not (Test-Path $exe)) { Fail "'$exe' not found; build it first or drop -SkipBuild." }

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$file = "tabellarius-$version-win-x64.zip"
$zip = Join-Path $OutDir $file

$stage = Join-Path ([IO.Path]::GetTempPath()) ('tabellarius-package-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    Copy-Item $exe (Join-Path $stage 'Tabellarius.exe')
    Copy-Item (Join-Path $repo 'LICENSE') (Join-Path $stage 'LICENSE.txt')
    $readme = @"
Tabellarius $version (Windows x64)

Recommended: install and update with the one-line installer from the Tabellarius website:

    irm https://<website>/install.ps1 | iex

It verifies this download, installs it for your user only, adds a Start menu shortcut and an
entry in Settings > Apps, and removes everything with -Uninstall.

Manual use: Tabellarius.exe is portable; run it from any folder. It keeps its data in
%LOCALAPPDATA%\org.tabellarius.desktop. Requires the Microsoft Edge WebView2 Runtime
(included in Windows 11 and current Windows 10).
"@
    # CRLF for Notepad.
    [IO.File]::WriteAllText((Join-Path $stage 'README.txt'), ($readme -replace "`r?`n", "`r`n"))

    if (Test-Path $zip) { Remove-Item $zip -Force }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip, [IO.Compression.CompressionLevel]::Optimal, $false)
}
finally {
    Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
}

$sha256 = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
$size = (Get-Item -LiteralPath $zip).Length
$date = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ', [Globalization.CultureInfo]::InvariantCulture)
$manifest = [ordered]@{ version = $version; file = $file; sha256 = $sha256; size = $size; date = $date }
[IO.File]::WriteAllText((Join-Path $OutDir 'desktop.json'), ($manifest | ConvertTo-Json), (New-Object Text.UTF8Encoding($false)))

Write-Host "package-desktop: $zip ($size bytes, sha256 $sha256)"
