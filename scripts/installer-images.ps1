# Draws the pictures of the installer from the SVG files in src-tauri/installer. Needs Microsoft Edge.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$folder = Join-Path $PSScriptRoot '..\src-tauri\installer' | Resolve-Path
$edge = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
foreach ($image in @{ Name = 'header'; W = 150; H = 57 }, @{ Name = 'sidebar'; W = 164; H = 314 }) {
    $png = Join-Path ([IO.Path]::GetTempPath()) "orbstow-$($image.Name).png"
    $user = Join-Path ([IO.Path]::GetTempPath()) 'orbstow-edge'
    $source = ([Uri](Join-Path $folder "$($image.Name).svg")).AbsoluteUri
    # A window smaller than about 500 pixels is not possible, so the picture is cut out afterwards.
    Start-Process $edge -Wait -WindowStyle Hidden -ArgumentList '--headless', '--disable-gpu', "--user-data-dir=`"$user`"",
        "--screenshot=`"$png`"", '--window-size=800,600', '--force-device-scale-factor=1', $source
    $full = [Drawing.Image]::FromFile($png)
    # The installer only reads 24 bit bitmaps.
    $bmp = New-Object Drawing.Bitmap $image.W, $image.H, ([Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g = [Drawing.Graphics]::FromImage($bmp)
    $g.DrawImage($full, 0, 0, (New-Object Drawing.Rectangle 0, 0, $image.W, $image.H), [Drawing.GraphicsUnit]::Pixel)
    $bmp.Save((Join-Path $folder "$($image.Name).bmp"), [Drawing.Imaging.ImageFormat]::Bmp)
    $g.Dispose(); $bmp.Dispose(); $full.Dispose()
    Remove-Item $png
}
