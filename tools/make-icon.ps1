# Renders the Ferrum Mod Manager logo (a dark tile with a steel hex nut and a molten core)
# at every Windows icon size and writes assets/ferrum.ico and assets/ferrum-256.png.
# Usage:  powershell -ExecutionPolicy Bypass -File tools\make-icon.ps1
param([string]$OutDir = (Join-Path $PSScriptRoot "..\crates\modman-gui\assets"))

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Drawing2D;

public static class FerrumIcon {
    static PointF[] Hex(float cx, float cy, float r) {
        var p = new PointF[6];
        for (int i = 0; i < 6; i++) {
            double a = Math.PI / 180.0 * (60 * i - 90); // pointy top
            p[i] = new PointF(cx + (float)(r * Math.Cos(a)), cy + (float)(r * Math.Sin(a)));
        }
        return p;
    }

    static GraphicsPath Rounded(float x, float y, float w, float h, float r) {
        var g = new GraphicsPath();
        float d = r * 2;
        g.AddArc(x, y, d, d, 180, 90);
        g.AddArc(x + w - d, y, d, d, 270, 90);
        g.AddArc(x + w - d, y + h - d, d, d, 0, 90);
        g.AddArc(x, y + h - d, d, d, 90, 90);
        g.CloseFigure();
        return g;
    }

    /// Icon image in the classic DIB format (32-bit BGRA + empty AND mask), which every Windows API can read.
    public static byte[] Dib(Bitmap b) {
        int s = b.Width;
        var ms = new System.IO.MemoryStream();
        var w = new System.IO.BinaryWriter(ms);
        w.Write(40); w.Write(s); w.Write(s * 2); w.Write((short)1); w.Write((short)32);
        w.Write(0); w.Write(0); w.Write(0); w.Write(0); w.Write(0); w.Write(0);
        for (int y = s - 1; y >= 0; y--)
            for (int x = 0; x < s; x++) {
                Color c = b.GetPixel(x, y);
                w.Write(c.B); w.Write(c.G); w.Write(c.R); w.Write(c.A);
            }
        int maskRow = ((s + 31) / 32) * 4;
        w.Write(new byte[maskRow * s]);
        w.Flush();
        return ms.ToArray();
    }

    public static Bitmap Render(int s) {
        var bmp = new Bitmap(s, s, System.Drawing.Imaging.PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(bmp)) {
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
            g.Clear(Color.Transparent);
            float f = s;
            bool tiny = s <= 24;

            // Dark tile.
            float m = tiny ? 0 : f * 0.03f;
            using (var tile = Rounded(m, m, f - 2 * m, f - 2 * m, f * 0.22f))
            using (var bg = new LinearGradientBrush(new PointF(0, 0), new PointF(f, f), Color.FromArgb(255, 38, 42, 50), Color.FromArgb(255, 10, 11, 14))) {
                g.FillPath(bg, tile);
                using (var edge = new Pen(Color.FromArgb(tiny ? 0 : 140, 70, 76, 88), Math.Max(1f, f / 128f))) g.DrawPath(edge, tile);
            }

            float cx = f / 2, cy = f / 2 + f * 0.01f;
            float R = f * (tiny ? 0.43f : 0.355f);

            // Soft orange glow behind the nut.
            if (!tiny) {
                using (var glowPath = new GraphicsPath()) {
                    glowPath.AddEllipse(cx - R * 1.25f, cy - R * 1.25f, R * 2.5f, R * 2.5f);
                    using (var glow = new PathGradientBrush(glowPath)) {
                        glow.CenterColor = Color.FromArgb(70, 255, 110, 30);
                        glow.SurroundColors = new[] { Color.FromArgb(0, 255, 110, 30) };
                        g.FillPath(glow, glowPath);
                    }
                }
            }

            // Steel hex nut: outer rim.
            var outer = Hex(cx, cy, R);
            using (var steel = new LinearGradientBrush(new PointF(cx, cy - R), new PointF(cx, cy + R), Color.White, Color.Black)) {
                var blend = new ColorBlend(4);
                blend.Colors = new[] { Color.FromArgb(255, 232, 236, 241), Color.FromArgb(255, 170, 178, 188), Color.FromArgb(255, 104, 112, 122), Color.FromArgb(255, 58, 63, 71) };
                blend.Positions = new[] { 0f, 0.35f, 0.7f, 1f };
                steel.InterpolationColors = blend;
                g.FillPolygon(steel, outer);
            }
            using (var rim = new Pen(Color.FromArgb(255, 24, 26, 31), Math.Max(1f, f / 64f))) {
                rim.LineJoin = LineJoin.Round;
                g.DrawPolygon(rim, outer);
            }

            // Nut face (bevel).
            if (!tiny) {
                var face = Hex(cx, cy, R * 0.80f);
                using (var faceBrush = new LinearGradientBrush(new PointF(cx, cy - R), new PointF(cx, cy + R), Color.FromArgb(255, 120, 128, 138), Color.FromArgb(255, 196, 203, 212)))
                    g.FillPolygon(faceBrush, face);
                using (var hl = new Pen(Color.FromArgb(90, 255, 255, 255), Math.Max(1f, f / 160f))) g.DrawPolygon(hl, face);
            }

            // Molten core.
            float hr = R * (tiny ? 0.50f : 0.46f);
            using (var core = new GraphicsPath()) {
                core.AddEllipse(cx - hr, cy - hr, hr * 2, hr * 2);
                using (var molten = new PathGradientBrush(core)) {
                    molten.CenterPoint = new PointF(cx - hr * 0.15f, cy - hr * 0.2f);
                    var cb = new ColorBlend(4);
                    cb.Colors = new[] { Color.FromArgb(255, 110, 24, 6), Color.FromArgb(255, 214, 72, 18), Color.FromArgb(255, 255, 140, 40), Color.FromArgb(255, 255, 226, 150) };
                    cb.Positions = new[] { 0f, 0.45f, 0.8f, 1f };
                    molten.InterpolationColors = cb;
                    g.FillPath(molten, core);
                }
                using (var ring = new Pen(Color.FromArgb(255, 30, 12, 6), Math.Max(1f, f / 80f))) g.DrawPath(ring, core);
            }

        }
        return bmp;
    }
}
'@

New-Item -ItemType Directory -Force $OutDir | Out-Null
$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256
$pngs = @()
foreach ($s in $sizes) {
    $bmp = [FerrumIcon]::Render($s)
    if ($s -eq 256) {
        # 256 px is stored as PNG (standard for that size) and also saved for the window icon.
        $ms = New-Object IO.MemoryStream
        $bmp.Save($ms, [Drawing.Imaging.ImageFormat]::Png)
        $bmp.Save((Join-Path $OutDir "ferrum-256.png"), [Drawing.Imaging.ImageFormat]::Png)
        $pngs += , $ms.ToArray()
    } else {
        $pngs += , [FerrumIcon]::Dib($bmp)
    }
    $bmp.Dispose()
}

# ICO file: header, one directory entry per size, then the PNG images.
$ico = New-Object IO.MemoryStream
$w = New-Object IO.BinaryWriter($ico)
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]; $d = if ($s -ge 256) { 0 } else { $s }
    $w.Write([byte]$d); $w.Write([byte]$d); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$pngs[$i].Length); $w.Write([uint32]$offset)
    $offset += $pngs[$i].Length
}
foreach ($p in $pngs) { $w.Write($p) }
$w.Flush()
[IO.File]::WriteAllBytes((Join-Path $OutDir "ferrum.ico"), $ico.ToArray())
"Wrote $(Join-Path $OutDir 'ferrum.ico') ($($sizes -join ', ') px) and ferrum-256.png"
