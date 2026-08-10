# Draws Capture's tray icons and writes them as multi-size .ico files.
#
# The icons are committed, so a normal build never runs this. It exists because a binary
# .ico is opaque: "make the microphone rounder" is a one-line edit here and a re-run, rather
# than an image editor and a diff nobody can read. The same reason DECISIONS.md exists.
#
#   powershell -ExecutionPolicy Bypass -File crates\capture-app\assets\make-icons.ps1
#
# Writes capture.ico (running), capture-paused.ico (paused), and preview.png - the last is
# not shipped, it is there to look at the shapes at real size against both taskbar colours.

param(
    [string] $OutDir = $PSScriptRoot
)

Add-Type -AssemblyName System.Drawing

# Every size Windows asks for: the notification area takes 16 at 100% DPI and 20/24 at the
# common scalings, Explorer takes 32/48, and the 256 is what the file-properties preview and
# any future installer use.
$Sizes = @(16, 20, 24, 32, 48, 64, 128, 256)

# A saturated azure rather than white or near-black: the Windows 11 taskbar can be either
# light or dark, and a monochrome icon disappears into one of them. This reads on both.
$Running = [System.Drawing.Color]::FromArgb(255, 42, 167, 232)
$Paused  = [System.Drawing.Color]::FromArgb(255, 144, 148, 152)

# The microphone, in a 0..1 square. All geometry lives here so that adjusting the shape is
# editing numbers, not editing drawing code.
$Geometry = @{
    CapsuleLeft   = 0.355   # the head: a capsule, corner radius = half its width
    CapsuleWidth  = 0.290
    CapsuleTop    = 0.090
    CapsuleHeight = 0.455
    CradleLeft    = 0.200   # the U-shaped cradle the head sits in
    CradleRight   = 0.800
    CradleTop     = 0.270
    CradleBottom  = 0.660
    StemBottom    = 0.790   # the short post down to the desk stand
    BaseY         = 0.885
    BaseHalfWidth = 0.185
    Stroke        = 0.085   # cradle, stem and base line weight
}

function New-MicrophoneBitmap {
    param(
        [int] $Size,
        [System.Drawing.Color] $Colour
    )

    $bmp = New-Object System.Drawing.Bitmap($Size, $Size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.Clear([System.Drawing.Color]::Transparent)

    $s = [float] $Size
    $gm = $Geometry

    # Below about 20 pixels the proportional stroke falls under one pixel and antialiasing
    # turns it into a grey smear. Hold a floor so the small sizes stay legible.
    $stroke = [Math]::Max($s * $gm.Stroke, 1.6)

    $brush = New-Object System.Drawing.SolidBrush($Colour)
    $pen = New-Object System.Drawing.Pen($Colour, $stroke)
    $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round

    # The head, as a closed path: top semicircle, two sides, bottom semicircle.
    $cx = $gm.CapsuleLeft * $s
    $cy = $gm.CapsuleTop * $s
    $cw = $gm.CapsuleWidth * $s
    $ch = $gm.CapsuleHeight * $s
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $path.AddArc($cx, $cy, $cw, $cw, 180, 180)
    $path.AddArc($cx, $cy + $ch - $cw, $cw, $cw, 0, 180)
    $path.CloseFigure()
    $g.FillPath($brush, $path)
    $path.Dispose()

    # The cradle: the lower half of an ellipse drawn around the head. Angles are GDI+'s -
    # zero at three o'clock, sweeping clockwise - so 20 through 160 is the bottom arc.
    $ax = $gm.CradleLeft * $s
    $ay = $gm.CradleTop * $s
    $aw = ($gm.CradleRight - $gm.CradleLeft) * $s
    $ah = ($gm.CradleBottom - $gm.CradleTop) * $s
    $g.DrawArc($pen, $ax, $ay, $aw, $ah, 20, 140)

    # Stem and base.
    $mid = 0.5 * $s
    $g.DrawLine($pen, $mid, $gm.CradleBottom * $s, $mid, $gm.StemBottom * $s)
    $g.DrawLine($pen, (0.5 - $gm.BaseHalfWidth) * $s, $gm.BaseY * $s,
                      (0.5 + $gm.BaseHalfWidth) * $s, $gm.BaseY * $s)

    $pen.Dispose()
    $brush.Dispose()
    $g.Dispose()
    return $bmp
}

function Save-Ico {
    param(
        [string] $Path,
        [System.Drawing.Color] $Colour
    )

    # Each entry holds a PNG rather than a raw DIB. Windows has read PNG-compressed icon
    # entries since Vista, and it avoids the AND-mask that the old BMP format requires and
    # that is the usual source of a black box behind a transparent icon.
    $images = foreach ($size in $Sizes) {
        $bmp = New-MicrophoneBitmap -Size $size -Colour $Colour
        $ms = New-Object System.IO.MemoryStream
        $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
        $bmp.Dispose()
        [pscustomobject]@{ Size = $size; Bytes = $ms.ToArray() }
        $ms.Dispose()
    }

    $stream = [System.IO.File]::Create($Path)
    $w = New-Object System.IO.BinaryWriter($stream)

    $w.Write([uint16] 0)                  # reserved
    $w.Write([uint16] 1)                  # type 1 = icon
    $w.Write([uint16] $images.Count)

    # Image data begins after the 6-byte header and one 16-byte directory entry per image.
    $offset = 6 + (16 * $images.Count)
    foreach ($img in $images) {
        # 256 is stored as 0: the field is one byte and 256 does not fit.
        $dim = if ($img.Size -ge 256) { 0 } else { $img.Size }
        $w.Write([byte] $dim)             # width
        $w.Write([byte] $dim)             # height
        $w.Write([byte] 0)                # palette size, 0 for true colour
        $w.Write([byte] 0)                # reserved
        $w.Write([uint16] 1)              # colour planes
        $w.Write([uint16] 32)             # bits per pixel
        $w.Write([uint32] $img.Bytes.Length)
        $w.Write([uint32] $offset)
        $offset += $img.Bytes.Length
    }
    foreach ($img in $images) { $w.Write($img.Bytes) }

    $w.Flush()
    $w.Dispose()
    $stream.Dispose()
    Write-Host ("  {0}  ({1} sizes, {2:N0} bytes)" -f (Split-Path $Path -Leaf), $images.Count, (Get-Item $Path).Length)
}

function Save-Preview {
    param([string] $Path)

    # Both icons, on both taskbar colours, at the size the notification area actually draws
    # them and again large enough to see the shape. The point is to judge the 16-pixel
    # version, which is the only one most people will ever look at.
    $width = 560
    $height = 260
    $bmp = New-Object System.Drawing.Bitmap($width, $height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    # Nearest-neighbour so the magnified 16-pixel version shows its real pixels rather than
    # a flattering blur.
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half

    $light = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 243, 243, 243))
    $dark = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 32, 32, 32))
    $g.FillRectangle($light, 0, 0, $width / 2, $height)
    $g.FillRectangle($dark, $width / 2, 0, $width / 2, $height)

    $font = New-Object System.Drawing.Font("Segoe UI", 9)
    $onLight = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 90, 90, 90))
    $onDark = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 170, 170, 170))

    foreach ($half in 0, 1) {
        $x0 = $half * ($width / 2)
        $text = if ($half -eq 0) { $onLight } else { $onDark }
        $caption = if ($half -eq 0) { "light taskbar" } else { "dark taskbar" }
        $g.DrawString($caption, $font, $text, ($x0 + 16), 12)

        $row = 0
        foreach ($colour in @($Running, $Paused)) {
            $y = 46 + ($row * 100)
            $label = if ($row -eq 0) { "running" } else { "paused" }
            $g.DrawString($label, $font, $text, ($x0 + 16), ($y + 30))

            $big = New-MicrophoneBitmap -Size 256 -Colour $colour
            $g.DrawImage($big, ($x0 + 80), $y, 72, 72)
            $big.Dispose()

            $small = New-MicrophoneBitmap -Size 16 -Colour $colour
            $g.DrawImage($small, ($x0 + 172), ($y + 28), 16, 16)   # true tray size
            $g.DrawImage($small, ($x0 + 200), $y, 72, 72)          # the same pixels, magnified
            $small.Dispose()

            $row++
        }
    }

    $g.Dispose()
    $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    Write-Host ("  {0}  (not shipped - for looking at)" -f (Split-Path $Path -Leaf))
}

Write-Host "Drawing Capture's icons:"
Save-Ico -Path (Join-Path $OutDir "capture.ico") -Colour $Running
Save-Ico -Path (Join-Path $OutDir "capture-paused.ico") -Colour $Paused
Save-Preview -Path (Join-Path $OutDir "preview.png")
