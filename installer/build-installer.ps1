# Builds capturo.exe (release) and the installer dist\Capturo-Setup-<version>.exe.
# Needs Rust and Inno Setup 6.7+ (ISCC.exe found from the registry, PATH or $env:ISCC).
$ErrorActionPreference = "Stop"
$app = Split-Path -Parent $PSScriptRoot
Push-Location $app
try {
    $version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    $iscc = $env:ISCC
    if (-not $iscc) {
        $keys = "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1",
                "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1",
                "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1"
        foreach ($k in $keys) { $loc = (Get-ItemProperty $k -ErrorAction SilentlyContinue).InstallLocation; if ($loc -and (Test-Path (Join-Path $loc "ISCC.exe"))) { $iscc = Join-Path $loc "ISCC.exe"; break } }
    }
    if (-not $iscc) { $iscc = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source }
    if (-not $iscc) { throw "Inno Setup (ISCC.exe) not found" }
    & $iscc "/DAppVersion=$version" "installer\capturo.iss"
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }
    Get-Item "dist\Capturo-Setup-$version.exe"
} finally { Pop-Location }
