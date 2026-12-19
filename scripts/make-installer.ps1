# Builds the installer, target\dist\memoR-<version>-windows-x64-setup.exe, with Inno Setup 7
# from scripts/memor.iss. It runs make-dist.ps1 first, so the installer holds the same files
# as the distribution zip, built the same way.
# Needs Inno Setup 7, installed for all users or for the current user:
#   winget install --id JRSoftware.InnoSetup.7 -e
# Run from anywhere: pwsh scripts/make-installer.ps1

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$dist = Join-Path $root 'target\dist'

# Inno Setup adds nothing to PATH, so its usual folders are looked in as well. An older
# Inno Setup on PATH is passed over: memor.iss needs version 7. ISCC.exe carries no version
# number, so the first line it prints, "Inno Setup 7 Command-Line Compiler", is read.
function Test-InnoSetup7([string]$path) {
    if (-not $path -or -not (Test-Path $path)) { return $false }
    # Only standard output: the usage text it writes to standard error can come first when
    # the two are merged. Not piped to Select-Object -First, which would stop the pipeline
    # this runs in as well.
    $banner = @(& $path 2>$null)[0]
    return "$banner" -match '^Inno Setup (\d+) ' -and [int]$Matches[1] -ge 7
}
$iscc = @(
    (Get-Command ISCC.exe -ErrorAction Ignore).Source
    (Join-Path $env:ProgramFiles 'Inno Setup 7\ISCC.exe')
    (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 7\ISCC.exe')
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 7\ISCC.exe')
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 7 (32-bit)\ISCC.exe')
) | Where-Object { Test-InnoSetup7 $_ } | Select-Object -First 1
if (-not $iscc) {
    throw 'Inno Setup 7 was not found. Install it with: winget install --id JRSoftware.InnoSetup.7 -e'
}

& (Join-Path $PSScriptRoot 'make-dist.ps1')

Push-Location $root
try {
    $metadata = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
}
finally {
    Pop-Location
}
$version = ($metadata.packages | Where-Object { $_.name -eq 'memor' }).version
# The folder make-dist.ps1 zipped.
$stage = Join-Path $dist "memoR-$version"

# The wizard's pictures: memoR's icon, from the 256 px image in memor.ico, at the sizes the
# picture areas have at 100% to 250% display scale (the Inno Setup help lists them). Drawing
# them here keeps the repository free of copies of the icon that could fall out of step.
$images = Join-Path $dist 'installer-images'
if (Test-Path $images) { Remove-Item -Recurse -Force $images }
New-Item -ItemType Directory -Path $images | Out-Null
$ico = [System.IO.File]::ReadAllBytes((Join-Path $root 'assets\app\memor.ico'))
$icon = $null
for ($i = 0; $i -lt [BitConverter]::ToUInt16($ico, 4); $i++) {
    $entry = 6 + 16 * $i
    # A width of 0 means 256 px; make-icon.ps1 stores every size as PNG.
    if ($ico[$entry] -eq 0) {
        $length = [BitConverter]::ToUInt32($ico, $entry + 8)
        $offset = [BitConverter]::ToUInt32($ico, $entry + 12)
        $icon = [byte[]]$ico[$offset..($offset + $length - 1)]
    }
}
if (-not $icon) { throw 'memor.ico has no 256 px image' }
Add-Type -AssemblyName System.Drawing
$source = [System.Drawing.Image]::FromStream([System.IO.MemoryStream]::new($icon))
function Save-Picture([int]$width, [int]$height, [int]$iconSize, [string]$path) {
    $bitmap = New-Object System.Drawing.Bitmap($width, $height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $x = [int](($width - $iconSize) / 2); $y = [int](($height - $iconSize) / 2)
        $graphics.DrawImage($source, $x, $y, $iconSize, $iconSize)
        $bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    }
    finally {
        $graphics.Dispose(); $bitmap.Dispose()
    }
}
# Transparent around the icon (memor.iss keeps the transparency).
foreach ($size in @(202, 386), @(269, 515), @(336, 643), @(403, 772), @(430, 824), @(498, 953), @(534, 1022)) {
    $width, $height = $size
    Save-Picture $width $height ([int]($width * 0.55)) (Join-Path $images ('wizard-{0:D4}.png' -f $width))
}
foreach ($size in 58, 77, 97, 116, 124, 143, 159) {
    Save-Picture $size $size $size (Join-Path $images ('small-{0:D3}.png' -f $size))
}
$source.Dispose()

& $iscc /Qp "/DAppVersion=$version" "/DStage=$stage" "/DImages=$images" "/DOutputDir=$dist" (Join-Path $PSScriptRoot 'memor.iss')
if ($LASTEXITCODE -ne 0) { throw 'ISCC failed' }
$setup = Join-Path $dist "memoR-$version-windows-x64-setup.exe"
"Wrote $setup ($([math]::Round((Get-Item $setup).Length / 1MB, 1)) MB)"
