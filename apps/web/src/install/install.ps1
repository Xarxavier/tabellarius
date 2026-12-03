<#
.SYNOPSIS
    Installs, updates or removes the Tabellarius desktop app for the current Windows user.

.DESCRIPTION
    Served by a Tabellarius website at /install.ps1, with that website's URL filled in. Run it with
        irm https://tabellarius.example.com/install.ps1 | iex
    or, to pass options,
        & ([scriptblock]::Create((irm https://tabellarius.example.com/install.ps1))) -NoDefenderExclusion

    It downloads the build published by the same website (/downloads/desktop.json), verifies its
    size and SHA-256, installs Tabellarius.exe in %LOCALAPPDATA%\Programs\Tabellarius, adds a Start
    menu shortcut and an entry in Settings > Apps (current user only). Running it again updates the
    app in place (same path).

    Microsoft Defender exclusion (skip with -NoDefenderExclusion): new, unsigned builds are sometimes
    quarantined by mistake. The script can exclude EXACTLY ONE FILE, the installed Tabellarius.exe,
    from Defender scans. It never excludes a folder, the app's data or the process, so everything
    the app opens or saves (for example mail attachments) is still scanned. Adding the exclusion
    needs administrator rights: only that single command is elevated (a UAC prompt); declining it
    or a Defender policy that forbids exclusions does not stop the installation.

    Everything else needs no administrator rights and changes nothing outside your user profile.

.PARAMETER Uninstall
    Remove the app, its shortcut, its Settings > Apps entry and (if this script added it) the
    Defender exclusion. The app's data (%LOCALAPPDATA%\org.tabellarius.desktop) is kept unless
    you confirm its removal.

.PARAMETER NoDefenderExclusion
    Do not add (or, with -Uninstall, do not remove) the Defender exclusion.

.PARAMETER DryRun
    Show what would be done without downloading the app or changing anything.
#>
param(
    [switch]$Uninstall,
    [switch]$NoDefenderExclusion,
    [switch]$DryRun
)

# Everything runs inside this script block so that "irm | iex", which executes in the caller's
# scope, leaves no variables, preferences or functions behind in the user's session.
& {
    param(
        [bool]$Uninstall,
        [bool]$NoDefenderExclusion,
        [bool]$DryRun
    )

    Set-StrictMode -Version 2
    $ErrorActionPreference = 'Stop'
    # Windows PowerShell 5.1 renders a progress bar per downloaded chunk, which slows downloads down.
    $ProgressPreference = 'SilentlyContinue'

    # Filled in by the website that served this script (apps/web/src/endpoints/install.rs).
    $ServerUrl = '{{SERVER_URL}}'

    $AppName = 'Tabellarius'
    $InstallDir = Join-Path $env:LOCALAPPDATA "Programs\$AppName"
    $ExePath = Join-Path $InstallDir "$AppName.exe"
    $UninstallScriptPath = Join-Path $InstallDir 'uninstall.ps1'
    $DataDir = Join-Path $env:LOCALAPPDATA 'org.tabellarius.desktop'
    $ShortcutPath = Join-Path ([Environment]::GetFolderPath('Programs')) "$AppName.lnk"
    $UninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$AppName"
    # Remembers that this script added the Defender exclusion, so updates do not ask again and
    # -Uninstall knows to remove it.
    $ExclusionMarker = 'TabellariusDefenderExclusion'

    function Write-Step([string]$Message) { Write-Host "==> $Message" -ForegroundColor Cyan }
    function Write-Note([string]$Message) { Write-Host "    $Message" }
    function Write-Warn([string]$Message) { Write-Host "    warning: $Message" -ForegroundColor Yellow }
    function Write-Plan([string]$Message) { Write-Host "    [dry run] would $Message" -ForegroundColor DarkGray }

    function Assert-ServerUrl {
        $uri = $null
        if ($ServerUrl -like '*{{*' -or -not [Uri]::TryCreate($ServerUrl, [UriKind]::Absolute, [ref]$uri)) {
            throw 'This script was not rendered by a Tabellarius website. Run: irm https://<website>/install.ps1 | iex'
        }
        if ($uri.Scheme -ne 'https' -and -not ($uri.Scheme -eq 'http' -and $uri.IsLoopback)) {
            throw "Refusing to install from $ServerUrl : the website must use https (http is allowed for localhost only)."
        }
    }

    function Get-Field($Object, [string]$Name) {
        # Strict mode throws on a missing property; a missing or blank field reads as $null instead.
        if ($null -eq $Object) { return $null }
        $property = $Object.PSObject.Properties[$Name]
        if ($null -eq $property -or [string]::IsNullOrWhiteSpace([string]$property.Value)) { return $null }
        return [string]$property.Value
    }

    function Save-Download([string]$Uri, [string]$Path) {
        # Invoke-WebRequest on Windows PowerShell 5.1 waits up to 5 minutes on a stalled body read.
        # Fail fast on a stall (30 s without bytes, not a cap on total time) and retry a few times,
        # since a website that is redeploying can stall or refuse for a moment.
        $attempts = 3
        for ($attempt = 1; ; $attempt++) {
            try {
                $request = [Net.HttpWebRequest]::Create($Uri)
                $request.Timeout = 30000
                $request.ReadWriteTimeout = 30000
                $response = $request.GetResponse()
                try {
                    $source = $response.GetResponseStream()
                    $target = [IO.File]::Create($Path)
                    try { $source.CopyTo($target) } finally { $target.Dispose(); $source.Dispose() }
                } finally {
                    $response.Dispose()
                }
                return
            } catch {
                $status = $null
                $webError = $_.Exception.GetBaseException()
                if ($webError -is [Net.WebException] -and $null -ne $webError.Response) {
                    $status = [int]$webError.Response.StatusCode
                }
                # A 4xx answer will not change on retry.
                if ($attempt -ge $attempts -or ($null -ne $status -and $status -ge 400 -and $status -lt 500)) {
                    throw "Download of $Uri failed: $($webError.Message)"
                }
                Write-Warn "download attempt $attempt failed ($($webError.Message)); retrying"
                Remove-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
                Start-Sleep -Seconds (2 * $attempt)
            }
        }
    }

    function Confirm-Choice([string]$Question) {
        $answer = Read-Host "$Question [y/N]"
        return ($answer -match '^(y|yes)$')
    }

    function Stop-App {
        # Only the copy installed here: a developer build elsewhere is left alone.
        $running = @(Get-Process -Name $AppName -ErrorAction SilentlyContinue | Where-Object {
                $_.Path -and ([IO.Path]::GetFullPath($_.Path) -ieq [IO.Path]::GetFullPath($ExePath))
            })
        foreach ($process in $running) {
            Write-Note "Closing the running app (process $($process.Id))"
            $null = $process.CloseMainWindow()
            if (-not $process.WaitForExit(10000)) { Stop-Process -Id $process.Id -Force }
        }
    }

    # --- Microsoft Defender exclusion of the single executable file -------------------------------

    # A PowerShell single-quoted literal: nothing inside it is expanded; quote characters (PowerShell
    # also accepts the typographic ones) are escaped by doubling them.
    function ConvertTo-SingleQuoted([string]$Value) {
        return "'" + ($Value -replace "(['\u2018\u2019\u201A\u201B])", '$1$1') + "'"
    }

    # The only command ever run elevated: Add-/Remove-MpPreference -ExclusionPath <the exe file>.
    # Exit codes: 0 done, 2 refused (for example a policy), anything else unexpected.
    function Get-ExclusionCommand([string]$Verb, [string]$Path) {
        $cmdlet = if ($Verb -eq 'Add') { 'Add-MpPreference' } else { 'Remove-MpPreference' }
        return "try { $cmdlet -ExclusionPath $(ConvertTo-SingleQuoted $Path) -ErrorAction Stop; exit 0 } catch { exit 2 }"
    }

    function Test-DefenderAvailable {
        if (-not (Get-Command Add-MpPreference -ErrorAction SilentlyContinue)) { return $false }
        $service = Get-Service -Name WinDefend -ErrorAction SilentlyContinue
        return ($null -ne $service -and $service.Status -eq 'Running')
    }

    function Invoke-ElevatedExclusion([string]$Verb, [string]$Path) {
        $command = Get-ExclusionCommand $Verb $Path
        $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
        try {
            $process = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru -WindowStyle Hidden `
                -ArgumentList @('-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', $encoded)
        } catch {
            # The UAC prompt was declined (or elevation is not possible).
            return 'declined'
        }
        if ($process.ExitCode -eq 0) { return 'done' }
        return 'refused'
    }

    function Write-QuarantineHelp {
        Write-Note 'If Microsoft Defender quarantines Tabellarius.exe by mistake, restore it from'
        Write-Note '  Windows Security > Virus & threat protection > Protection history > Restore,'
        Write-Note 'then run this installer again. You can also report a false positive to Microsoft.'
    }

    function Add-DefenderExclusion {
        if ($NoDefenderExclusion) { return 'skipped (-NoDefenderExclusion)' }
        if (-not (Test-DefenderAvailable)) { return 'skipped (Microsoft Defender is not active)' }
        if ((Get-ItemProperty -Path $UninstallKey -Name $ExclusionMarker -ErrorAction SilentlyContinue)) {
            return 'kept (added on an earlier install, same path)'
        }

        Write-Step 'Microsoft Defender exclusion'
        Write-Note 'New, unsigned Tabellarius builds are sometimes quarantined by mistake. To prevent that,'
        Write-Note 'exactly ONE FILE will be excluded from Defender scans:'
        Write-Host "      $ExePath" -ForegroundColor White
        Write-Note 'Not excluded: its folder, its data, or anything it opens or saves (mail attachments'
        Write-Note 'stay scanned). Windows will ask for administrator rights for this one command only.'
        Write-Note 'Skip it with -NoDefenderExclusion; -Uninstall removes it.'
        if ($DryRun) {
            Write-Plan "run elevated: $(Get-ExclusionCommand 'Add' $ExePath)"
            return 'dry run'
        }

        switch (Invoke-ElevatedExclusion 'Add' $ExePath) {
            'done' {
                if (-not (Test-Path -LiteralPath $UninstallKey)) { New-Item -Path $UninstallKey | Out-Null }
                Set-ItemProperty -Path $UninstallKey -Name $ExclusionMarker -Value $ExePath
                return 'added (this file only)'
            }
            'declined' {
                Write-Warn 'Administrator rights were declined: no exclusion added. The installation continues.'
                Write-QuarantineHelp
                return 'not added (declined)'
            }
            default {
                Write-Warn 'Defender refused the exclusion (it may be managed by your organization). The installation continues.'
                Write-QuarantineHelp
                return 'not added (refused by Defender)'
            }
        }
    }

    function Remove-DefenderExclusion {
        $added = Get-ItemProperty -Path $UninstallKey -Name $ExclusionMarker -ErrorAction SilentlyContinue
        if (-not $added) { return }
        $path = [string]$added.$ExclusionMarker
        if ($NoDefenderExclusion) {
            Write-Note "Defender exclusion kept (-NoDefenderExclusion): $path"
            return
        }
        Write-Note "Removing the Defender exclusion of $path (administrator rights needed for this one command)"
        if ($DryRun) { Write-Plan "run elevated: $(Get-ExclusionCommand 'Remove' $path)"; return }
        if ((Invoke-ElevatedExclusion 'Remove' $path) -ne 'done') {
            Write-Warn 'The exclusion was not removed. Remove it in Windows Security > Virus & threat protection >'
            Write-Warn "Manage settings > Exclusions, or as administrator: Remove-MpPreference -ExclusionPath '$path'"
        }
    }

    # --- Shortcut and Settings > Apps entry --------------------------------------------------------

    function Set-Shortcut {
        $shell = New-Object -ComObject WScript.Shell
        try {
            $link = $shell.CreateShortcut($ShortcutPath)
            $link.TargetPath = $ExePath
            $link.WorkingDirectory = $InstallDir
            $link.IconLocation = "$ExePath,0"
            $link.Description = 'Tabellarius mail client'
            $link.Save()
        } finally {
            [void][Runtime.InteropServices.Marshal]::ReleaseComObject($shell)
        }
    }

    function Set-UninstallEntry([string]$Version, [long]$SizeBytes) {
        if (-not (Test-Path -LiteralPath $UninstallKey)) { New-Item -Path $UninstallKey | Out-Null }
        $uninstall = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$UninstallScriptPath`" -Uninstall"
        $values = @{
            DisplayName     = $AppName
            DisplayVersion  = $Version
            Publisher       = 'Tabellarius contributors'
            InstallLocation = $InstallDir
            DisplayIcon     = "$ExePath,0"
            UninstallString = $uninstall
            URLInfoAbout    = $ServerUrl
        }
        foreach ($name in $values.Keys) { Set-ItemProperty -Path $UninstallKey -Name $name -Value $values[$name] }
        New-ItemProperty -Path $UninstallKey -Name NoModify -Value 1 -PropertyType DWord -Force | Out-Null
        New-ItemProperty -Path $UninstallKey -Name NoRepair -Value 1 -PropertyType DWord -Force | Out-Null
        New-ItemProperty -Path $UninstallKey -Name EstimatedSize -Value ([int][Math]::Ceiling($SizeBytes / 1KB)) -PropertyType DWord -Force | Out-Null
    }

    # --- Install / update --------------------------------------------------------------------------

    function Install-App {
        Assert-ServerUrl
        Write-Step "Installing Tabellarius from $ServerUrl"

        # Windows PowerShell 5.1 may default to TLS 1.0/1.1, which servers refuse.
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

        try {
            $manifest = Invoke-RestMethod -UseBasicParsing -Uri "$ServerUrl/downloads/desktop.json"
        } catch {
            throw "This website publishes no Windows build yet ($ServerUrl/downloads/desktop.json: $($_.Exception.Message)). Try again later, or build it from source."
        }

        # The manifest decides a file name, a size and a hash: accept only the expected shapes, so it
        # can neither point outside /downloads nor skip the checks.
        $version = Get-Field $manifest 'version'
        $file = [string](Get-Field $manifest 'file')
        $expectedHash = [string](Get-Field $manifest 'sha256')
        $sizeText = [string](Get-Field $manifest 'size')
        if ($file -notmatch '^tabellarius-[0-9A-Za-z.+-]+-win-x64\.zip$' -or $expectedHash -notmatch '^[0-9a-fA-F]{64}$' -or
            $sizeText -notmatch '^[0-9]{1,12}$' -or [string]$version -notmatch '^[0-9A-Za-z.+-]{1,64}$') {
            throw "$ServerUrl/downloads/desktop.json is malformed."
        }
        $expectedSize = [long]$sizeText
        Write-Note "Version $version"

        if ($DryRun) {
            Write-Plan "download $ServerUrl/downloads/$file ($expectedSize bytes) and check SHA-256 $expectedHash"
            Write-Plan "install Tabellarius.exe in $InstallDir"
            $exclusion = Add-DefenderExclusion
            Write-Plan "create the Start menu shortcut $ShortcutPath"
            Write-Plan "register $UninstallKey (Settings > Apps)"
            Write-Note "Defender:    $exclusion"
            Write-Host 'Dry run finished: nothing was downloaded or changed.' -ForegroundColor Green
            return
        }

        $temp = Join-Path ([IO.Path]::GetTempPath()) ('tabellarius-' + [Guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $temp | Out-Null
        try {
            $zip = Join-Path $temp $file
            Save-Download "$ServerUrl/downloads/$file" $zip
            $actualSize = (Get-Item -LiteralPath $zip).Length
            $actualHash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
            if ($actualSize -ne $expectedSize -or $actualHash -ne $expectedHash.ToUpperInvariant()) {
                throw "Verification failed for $file (expected $expectedSize bytes, SHA-256 $expectedHash; got $actualSize bytes, $actualHash). Nothing was installed."
            }
            Write-Note 'Size and SHA-256 verified'

            $extracted = Join-Path $temp 'extracted'
            Expand-Archive -LiteralPath $zip -DestinationPath $extracted
            if (-not (Test-Path -LiteralPath (Join-Path $extracted "$AppName.exe"))) {
                throw "$file does not contain $AppName.exe."
            }

            # Before the executable lands in its final place, so Defender does not quarantine it there.
            $exclusion = Add-DefenderExclusion

            Stop-App
            New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
            # Windows may hold the closed app's executable open for a moment after the process exits.
            for ($attempt = 1; ; $attempt++) {
                try {
                    Copy-Item -Path (Join-Path $extracted '*') -Destination $InstallDir -Recurse -Force -ErrorAction Stop
                    break
                } catch [System.IO.IOException] {
                    if ($attempt -ge 10) { throw }
                    Start-Sleep -Seconds 1
                }
            }
            # A fresh copy supersedes an interrupted in-app update: drop its journal (so the app
            # never rolls back over this install) and its tagged leftover files.
            Remove-Item -LiteralPath (Join-Path $InstallDir 'update.pending') -Force -ErrorAction SilentlyContinue
            Get-ChildItem -LiteralPath $InstallDir -File -Recurse -ErrorAction SilentlyContinue |
                Where-Object { $_.Name -cmatch '\.[0-9a-f]{32}\.(old|new)$' } |
                Remove-Item -Force -ErrorAction SilentlyContinue
            if (-not (Test-Path -LiteralPath $ExePath)) {
                Write-Warn "$ExePath is missing after copying: it may have been quarantined."
                Write-QuarantineHelp
                throw 'Installation incomplete.'
            }
            Write-Note "Installed in $InstallDir"
        } finally {
            Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
        }

        # Keep a copy of this installer next to the app for Settings > Apps > Uninstall (it runs
        # from the file, without downloading anything).
        try {
            Save-Download "$ServerUrl/install.ps1" $UninstallScriptPath
        } catch {
            Write-Warn "Could not save the uninstaller ($($_.Exception.Message)); uninstall later with: irm $ServerUrl/install.ps1 | iex with -Uninstall"
        }

        Set-Shortcut
        Set-UninstallEntry $version $expectedSize
        Write-Host ''
        Write-Host "Tabellarius $version installed." -ForegroundColor Green
        Write-Note "Executable:  $ExePath"
        Write-Note "Start menu:  $ShortcutPath"
        Write-Note "Defender:    $exclusion"
        Write-Note 'Run this command again to update; add -Uninstall to remove.'
    }

    # --- Uninstall ---------------------------------------------------------------------------------

    function Uninstall-App {
        Write-Step 'Removing Tabellarius'
        if ($DryRun) {
            Write-Plan "close Tabellarius and delete $InstallDir, $ShortcutPath and $UninstallKey"
        } else {
            Stop-App
        }

        Remove-DefenderExclusion

        if (-not $DryRun) {
            # Settings > Apps may start the uninstaller inside the folder it is about to delete.
            if ((Get-Location).ProviderPath -like "$InstallDir*") { Set-Location -LiteralPath ([IO.Path]::GetTempPath()) }
            if (Test-Path -LiteralPath $ShortcutPath) { Remove-Item -LiteralPath $ShortcutPath -Force; Write-Note 'Removed the Start menu shortcut' }
            if (Test-Path -LiteralPath $InstallDir) { Remove-Item -LiteralPath $InstallDir -Recurse -Force; Write-Note "Removed $InstallDir" }
            if (Test-Path -LiteralPath $UninstallKey) { Remove-Item -LiteralPath $UninstallKey -Recurse -Force; Write-Note 'Removed the Settings > Apps entry' }
        }

        if (Test-Path -LiteralPath $DataDir) {
            if ($DryRun) {
                Write-Plan "ask whether to delete the app data in $DataDir"
            } elseif (Confirm-Choice "Also delete the app's data and settings ($DataDir)?") {
                Remove-Item -LiteralPath $DataDir -Recurse -Force
                Write-Note "Removed $DataDir"
            } else {
                Write-Note "Kept $DataDir"
            }
        }
        if ($DryRun) { Write-Host 'Dry run finished: nothing was changed.' -ForegroundColor Green }
        else { Write-Host 'Tabellarius removed.' -ForegroundColor Green }
    }

    if ($Uninstall) { Uninstall-App } else { Install-App }
} -Uninstall ([bool]$Uninstall) -NoDefenderExclusion ([bool]$NoDefenderExclusion) -DryRun ([bool]$DryRun)
