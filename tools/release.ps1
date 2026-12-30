# Builds the signed installer and latest.json, the file installed copies read to find
# updates. It publishes nothing: at the end it prints the command that does.
#
#   pwsh tools/release.ps1
#
# The signing key is created once and never goes in the repository:
#   cargo tauri signer generate -w $HOME\.tauri\tv-tray.key
param([string]$KeyPath = (Join-Path $HOME '.tauri\tv-tray.key'))
$ErrorActionPreference = 'Stop'

$root = Split-Path $PSScriptRoot
$tauri = Join-Path $root 'src-tauri'
$conf = Get-Content (Join-Path $tauri 'tauri.conf.json') -Raw | ConvertFrom-Json
$version = $conf.version
$repo = 'DaniChimi/lg-webos-tray-remote'

if (-not (Test-Path $KeyPath)) { throw "Signing key not found: $KeyPath" }
# An app released with another public key could never be updated.
$pub = (Get-Content "$KeyPath.pub" -Raw).Trim()
if ($conf.plugins.updater.pubkey -ne $pub) { throw 'The pubkey in tauri.conf.json is not the one of this signing key' }

$hadPassword = Test-Path Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD
if (-not $hadPassword) {
    $secure = Read-Host 'Signing key password' -AsSecureString
    $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = [Net.NetworkCredential]::new('', $secure).Password
}
$env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content $KeyPath -Raw).Trim()
Push-Location $tauri
try {
    cargo tauri build --config tauri.release.conf.json -- --locked
    if ($LASTEXITCODE -ne 0) { throw 'Build failed' }
} finally {
    Pop-Location
    Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY
    if (-not $hadPassword) { Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD }
}

$built = Join-Path $tauri "target\release\bundle\nsis\TV Tray_${version}_x64-setup.exe"
$out = Join-Path $tauri "target\release\publish\$version"
New-Item -ItemType Directory -Force $out | Out-Null
$name = "TV-Tray_${version}_x64-setup.exe"   # GitHub replaces spaces in file names
Copy-Item $built (Join-Path $out $name) -Force
$latest = [ordered]@{
    version   = $version
    pub_date  = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    platforms = @{ 'windows-x86_64' = [ordered]@{
        signature = (Get-Content "$built.sig" -Raw).Trim()
        url       = "https://github.com/$repo/releases/download/v$version/$name"
    } }
}
[IO.File]::WriteAllText((Join-Path $out 'latest.json'), ($latest | ConvertTo-Json -Depth 5))

"SHA-256: $((Get-FileHash (Join-Path $out $name) -Algorithm SHA256).Hash)"
"Files in $out. After trying the installer, publish both files together:"
"gh release create v$version `"$out\$name`" `"$out\latest.json`" --target main --title `"TV Tray $version for Windows`" --notes-file <notes.md> --latest"
