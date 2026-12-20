# Makes SimF's app icons from the user's Icons/SimF_Icon_NoBG.png (read only):
# cleans the red fringe left by the background removal, crops the empty margin, and
# writes icon.png (256 px, the window icon) and simf.ico (16 to 256 px, the .exe icon).
param(
    [Parameter(Mandatory)] [string] $Source,
    [Parameter(Mandatory)] [string] $OutDir
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$src = [System.Drawing.Bitmap]::FromFile($Source)
$w = $src.Width; $h = $src.Height
$rect = New-Object System.Drawing.Rectangle 0, 0, $w, $h
$data = $src.LockBits($rect, 'ReadOnly', [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$bytes = New-Object byte[] ($data.Stride * $h)
[System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $bytes, 0, $bytes.Length)
$stride = $data.Stride
$src.UnlockBits($data)
$src.Dispose()

# Pixels under half opacity outside the chip are the fringe: they take the outline's
# near-black (#0A0D0F), so they shade the outline's edge instead of tinting it red;
# the nearly invisible ones become fully transparent.
$minX = $w; $minY = $h; $maxX = -1; $maxY = -1
$fringe = 0
for ($y = 0; $y -lt $h; $y++) {
    $row = $y * $stride
    for ($x = 0; $x -lt $w; $x++) {
        $i = $row + 4 * $x
        $a = $bytes[$i + 3]
        if ($a -lt 8) {
            $bytes[$i] = 0; $bytes[$i + 1] = 0; $bytes[$i + 2] = 0; $bytes[$i + 3] = 0
            continue
        }
        if ($a -lt 128) {
            $bytes[$i] = 0x0F; $bytes[$i + 1] = 0x0D; $bytes[$i + 2] = 0x0A
            $fringe++
        }
        if ($x -lt $minX) { $minX = $x }; if ($x -gt $maxX) { $maxX = $x }
        if ($y -lt $minY) { $minY = $y }; if ($y -gt $maxY) { $maxY = $y }
    }
}
"cleaned $fringe fringe pixels; content {0},{1} to {2},{3}" -f $minX, $minY, $maxX, $maxY

$clean = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$data = $clean.LockBits($rect, 'WriteOnly', [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
[System.Runtime.InteropServices.Marshal]::Copy($bytes, 0, $data.Scan0, $bytes.Length)
$clean.UnlockBits($data)

# A square around the content, with a margin of 3 % of its side.
$side = [Math]::Max($maxX - $minX + 1, $maxY - $minY + 1)
$side = [int][Math]::Ceiling($side * 1.06)
$cx = ($minX + $maxX + 1) / 2.0; $cy = ($minY + $maxY + 1) / 2.0
$crop = New-Object System.Drawing.RectangleF ([float]($cx - $side / 2.0)), ([float]($cy - $side / 2.0)), ([float]$side), ([float]$side)

function Scale-Icon([int] $size) {
    $out = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($out)
    $g.Clear([System.Drawing.Color]::Transparent)
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.PixelOffsetMode = 'HighQuality'
    $g.CompositingQuality = 'HighQuality'
    $g.SmoothingMode = 'HighQuality'
    $attrs = New-Object System.Drawing.Imaging.ImageAttributes
    $attrs.SetWrapMode('TileFlipXY')
    $dest = New-Object System.Drawing.Rectangle 0, 0, $size, $size
    $g.DrawImage($clean, $dest, $crop.X, $crop.Y, $crop.Width, $crop.Height, 'Pixel', $attrs)
    $g.Dispose()
    $ms = New-Object System.IO.MemoryStream
    $out.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $out.Dispose()
    return , $ms.ToArray()
}

New-Item -ItemType Directory -Force $OutDir | Out-Null
$png256 = Scale-Icon 256
[System.IO.File]::WriteAllBytes((Join-Path $OutDir 'icon.png'), $png256)

# simf.ico: PNG-compressed entries (Windows Vista and later read them).
$sizes = 16, 24, 32, 48, 64, 128, 256
$images = @()
foreach ($s in $sizes) { $images += , (Scale-Icon $s) }
$ico = New-Object System.IO.MemoryStream
$bw = New-Object System.IO.BinaryWriter $ico
$bw.Write([uint16]0); $bw.Write([uint16]1); $bw.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($k = 0; $k -lt $sizes.Count; $k++) {
    $s = $sizes[$k]; $len = $images[$k].Length
    $dim = if ($s -ge 256) { 0 } else { $s }
    $bw.Write([byte]$dim); $bw.Write([byte]$dim); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([uint16]1); $bw.Write([uint16]32)
    $bw.Write([uint32]$len); $bw.Write([uint32]$offset)
    $offset += $len
}
foreach ($img in $images) { $bw.Write($img) }
$bw.Flush()
[System.IO.File]::WriteAllBytes((Join-Path $OutDir 'simf.ico'), $ico.ToArray())
$clean.Dispose()
Get-ChildItem $OutDir | Select-Object Name, Length
