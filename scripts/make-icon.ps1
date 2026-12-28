# Rebuilds assets/app/memor.ico from the app icon SVGs.
# 16, 24 and 32 px have an SVG drawn for their own pixels, as a shrunk one would blur in the
# taskbar; 20 px takes the 24 px one, and 48 px and up the large one. Each size is stored as PNG inside the .ico (supported since Windows Vista), which keeps the file
# small; ImageMagick would store the 256 px image uncompressed.
# Requires resvg on PATH. Run from anywhere: pwsh scripts/make-icon.ps1

$ErrorActionPreference = 'Stop'
$app = Join-Path $PSScriptRoot '..\assets\app'
$work = Join-Path ([System.IO.Path]::GetTempPath()) ("memor-icon-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $work | Out-Null
try {
    $sizes = 16, 20, 24, 32, 48, 64, 256
    $images = foreach ($size in $sizes) {
        $svg = switch ($size) {
            16 { 'memor-icon-16.svg' }
            { $_ -in 20, 24 } { 'memor-icon-24.svg' }
            32 { 'memor-icon-32.svg' }
            default { 'memor-icon.svg' }
        }
        $png = Join-Path $work "$size.png"
        & resvg -w $size -h $size (Join-Path $app $svg) $png
        if ($LASTEXITCODE -ne 0) { throw "resvg failed for $size px" }
        [pscustomobject]@{ Size = $size; Bytes = [System.IO.File]::ReadAllBytes($png) }
    }

    $stream = New-Object System.IO.MemoryStream
    $writer = New-Object System.IO.BinaryWriter($stream)
    # ICONDIR: reserved, type 1 (icon), image count.
    $writer.Write([uint16]0); $writer.Write([uint16]1); $writer.Write([uint16]$images.Count)
    $offset = 6 + 16 * $images.Count
    foreach ($image in $images) {
        # ICONDIRENTRY. A width or height of 0 means 256.
        $dim = if ($image.Size -ge 256) { 0 } else { $image.Size }
        $writer.Write([byte]$dim); $writer.Write([byte]$dim)
        $writer.Write([byte]0); $writer.Write([byte]0)
        $writer.Write([uint16]1); $writer.Write([uint16]32)
        $writer.Write([uint32]$image.Bytes.Length); $writer.Write([uint32]$offset)
        $offset += $image.Bytes.Length
    }
    foreach ($image in $images) { $writer.Write($image.Bytes) }
    $writer.Flush()
    [System.IO.File]::WriteAllBytes((Join-Path $app 'memor.ico'), $stream.ToArray())
    "Wrote $(Join-Path $app 'memor.ico') ($($stream.Length) bytes)"
}
finally {
    Remove-Item -Recurse -Force $work
}
