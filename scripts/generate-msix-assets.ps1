<#
.SYNOPSIS
    Regenerates the MSIX visual assets (apps/desktop/msix/Assets) from the app icon.

.DESCRIPTION
    Draws apps/desktop/src-tauri/icons/icon.png onto transparent canvases at the sizes the
    MSIX manifest needs (scale-100 and scale-200, plus the taskbar "targetsize" variants and
    their "altform-unplated" copies). Run it after changing the app icon and commit the result.
    Windows PowerShell 5.1 compatible (uses System.Drawing).

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/generate-msix-assets.ps1
#>
[CmdletBinding()]
param(
    [string]$Source,
    [string]$OutDir
)

$ErrorActionPreference = 'Stop'
# $PSScriptRoot is not reliable inside param() defaults on Windows PowerShell 5.1.
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not $Source) { $Source = Join-Path $scriptDir '..\apps\desktop\src-tauri\icons\icon.png' }
if (-not $OutDir) { $OutDir = Join-Path $scriptDir '..\apps\desktop\msix\Assets' }
Add-Type -AssemblyName System.Drawing

$Source = (Resolve-Path $Source).Path
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$icon = [System.Drawing.Image]::FromFile($Source)

# Draws the icon centered on a transparent W x H canvas, as a square of (H * fraction) pixels.
function Write-Asset([string]$Name, [int]$Width, [int]$Height, [double]$Fraction) {
    $bitmap = New-Object System.Drawing.Bitmap($Width, $Height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.Clear([System.Drawing.Color]::Transparent)
        $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
        $graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $graphics.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
        $side = [int][Math]::Round([Math]::Min($Width, $Height) * $Fraction)
        $x = [int][Math]::Floor(($Width - $side) / 2)
        $y = [int][Math]::Floor(($Height - $side) / 2)
        $attributes = New-Object System.Drawing.Imaging.ImageAttributes
        $attributes.SetWrapMode([System.Drawing.Drawing2D.WrapMode]::TileFlipXY)
        $graphics.DrawImage($icon, (New-Object System.Drawing.Rectangle($x, $y, $side, $side)),
            0, 0, $icon.Width, $icon.Height, [System.Drawing.GraphicsUnit]::Pixel, $attributes)
        $bitmap.Save((Join-Path $OutDir $Name), [System.Drawing.Imaging.ImageFormat]::Png)
    }
    finally {
        $graphics.Dispose()
        $bitmap.Dispose()
    }
}

try {
    foreach ($scale in 100, 200) {
        $f = $scale / 100
        # App list / taskbar icon.
        Write-Asset "Square44x44Logo.scale-$scale.png" (44 * $f) (44 * $f) 0.92
        # Start tiles: the icon sits on the manifest's tile background colour.
        Write-Asset "Square150x150Logo.scale-$scale.png" (150 * $f) (150 * $f) 0.6
        Write-Asset "Wide310x150Logo.scale-$scale.png" (310 * $f) (150 * $f) 0.6
        # Store and Settings > Apps.
        Write-Asset "StoreLogo.scale-$scale.png" (50 * $f) (50 * $f) 1.0
        Write-Asset "SplashScreen.scale-$scale.png" (620 * $f) (300 * $f) 0.5
    }
    # Taskbar, title bar and Explorer pick an exact pixel size; "unplated" variants are drawn
    # without the tile background.
    foreach ($size in 16, 24, 32, 48, 256) {
        Write-Asset "Square44x44Logo.targetsize-$size.png" $size $size 1.0
        Write-Asset "Square44x44Logo.targetsize-${size}_altform-unplated.png" $size $size 1.0
    }
}
finally {
    $icon.Dispose()
}

Get-ChildItem $OutDir -Filter *.png | Sort-Object Name | ForEach-Object { Write-Host $_.Name }
