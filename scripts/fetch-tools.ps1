# Puts rclone and the WinFsp installer into src-tauri/vendor, from where the installer takes them.
#   ./scripts/fetch-tools.ps1 [-Arch x64|arm64]
# Both are fixed versions with fixed checksums. To update one, change the version and its checksum.
param([ValidateSet("x64", "arm64")][string]$Arch = "x64")
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$rclone = "1.76.1"
$rcloneArch = @{ x64 = "amd64"; arm64 = "arm64" }[$Arch]
$rcloneHash = @{
    x64   = "dd427474e0cdb8bf1461c742340c893f153ec7bede92e5c1c80659248ec1dfa8"
    arm64 = "66b5f01604aa913284689a6b0c1111523c4d8317d47650232cf995a9fe50f805"
}[$Arch]
$winfspTag = "v2.2"
$winfsp = "winfsp-2.2.26323.msi"
$winfspHash = "36ce01f9eedbbe6842b7fb4bedc79d7d4f71983e8aceb6877b46a07b331c7e19"

function Get-Checked($Url, $File, $Hash) {
    Invoke-WebRequest $Url -OutFile $File -UseBasicParsing
    $is = (Get-FileHash $File -Algorithm SHA256).Hash
    if ($is -ne $Hash) { Remove-Item $File; throw "$Url has the wrong checksum: $is" }
}

$out = Join-Path $PSScriptRoot "../src-tauri/vendor"
$tmp = Join-Path ([IO.Path]::GetTempPath()) "orbstow-tools-$PID"
New-Item -ItemType Directory -Force $out, $tmp | Out-Null
try {
    $name = "rclone-v$rclone-windows-$rcloneArch"
    Get-Checked "https://github.com/rclone/rclone/releases/download/v$rclone/$name.zip" "$tmp/rclone.zip" $rcloneHash
    Expand-Archive "$tmp/rclone.zip" $tmp -Force
    Copy-Item "$tmp/$name/rclone.exe" "$out/rclone.exe" -Force
    Get-Checked "https://github.com/winfsp/winfsp/releases/download/$winfspTag/$winfsp" "$out/winfsp.msi" $winfspHash
    Copy-Item (Join-Path $PSScriptRoot "../THIRD-PARTY.md") "$out/THIRD-PARTY.md" -Force
}
finally { Remove-Item $tmp -Recurse -Force }
Get-ChildItem $out | Select-Object Name, Length
