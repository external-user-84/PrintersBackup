# Rysuje assets/icon.ico: drukarka ze strzałką kopii.
Add-Type -AssemblyName System.Drawing
$images = foreach ($s in 256, 64, 48, 32, 24, 16) {
    $b = New-Object Drawing.Bitmap $s, $s
    $g = [Drawing.Graphics]::FromImage($b); $g.SmoothingMode = 'AntiAlias'; $g.ScaleTransform($s / 64, $s / 64)
    $blue = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(255, 15, 98, 172))
    $dark = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(255, 10, 62, 112))
    $white = [Drawing.Brushes]::White
    $g.FillRectangle($dark, 16, 5, 32, 18); $g.FillRectangle($white, 19, 8, 26, 15)
    $g.FillRectangle($blue, 5, 20, 54, 26)
    $g.FillRectangle($dark, 14, 35, 36, 25); $g.FillRectangle($white, 17, 38, 30, 19)
    $g.FillRectangle($white, 48, 25, 6, 5)
    $arrow = [Drawing.PointF[]]@('29,40', '35,40', '35,47', '41,47', '32,56', '23,47', '29,47' | ForEach-Object { $x, $y = $_ -split ','; New-Object Drawing.PointF $x, $y })
    $g.FillPolygon($blue, $arrow); $g.Dispose()
    $m = New-Object IO.MemoryStream; $b.Save($m, [Drawing.Imaging.ImageFormat]::Png); $b.Dispose()
    [pscustomobject]@{ Size = $s; Data = $m.ToArray() }
}
$out = New-Object IO.MemoryStream; $w = New-Object IO.BinaryWriter $out
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$images.Count); $offset = 6 + 16 * $images.Count
foreach ($i in $images) {
    $w.Write([byte]($i.Size % 256)); $w.Write([byte]($i.Size % 256)); $w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$i.Data.Length); $w.Write([uint32]$offset); $offset += $i.Data.Length
}
foreach ($i in $images) { $w.Write([byte[]]$i.Data) }
[IO.File]::WriteAllBytes((Join-Path $PSScriptRoot '..\assets\icon.ico'), $out.ToArray())
