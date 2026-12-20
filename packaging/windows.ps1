# Build dist\mindset-<version>-windows-x86_64.zip.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value
# With the C runtime built in, no Visual C++ package is needed to run it.
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo build --release -p mindset-emu
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$name = "mindset-$version-windows-x86_64"
$dir = "dist\$name"
Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item target\release\mindset.exe, packaging\README.txt, LICENSE $dir
Compress-Archive -Force $dir "dist\$name.zip"
Write-Output "dist\$name.zip"
