# Publishes Capturo on GitHub: creates the public repository (first time), pushes the code and
# makes a release with the installer from dist\. Needs the GitHub CLI (gh) signed in.
# Usage (from the app folder):  .\tools\publish-github.ps1
param([string]$Repo = "capturo")
$ErrorActionPreference = "Stop"
$app = Split-Path -Parent $PSScriptRoot
Push-Location $app
try {
    $version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    $setup = "dist\Capturo-Setup-$version.exe"
    if (-not (Test-Path $setup)) { throw "$setup not found: run installer\build-installer.ps1 first" }
    $owner = (gh api user --jq .login)
    gh repo view "$owner/$Repo" *> $null
    if ($LASTEXITCODE -ne 0) {
        gh repo create $Repo --public --description "Capturas de tela, anotações e gravação de vídeo para Windows" --source . --remote origin --push
    } else {
        if (-not (git remote) -contains "origin") { git remote add origin "https://github.com/$owner/$Repo.git" }
        git push -u origin main
    }
    $notes = @"
Primeira versão do Capturo.

- Capturas de área, tela inteira, janela, última área, com atraso e conta-gotas (Print Screen e atalhos)
- Editor com seta, texto, numeração, marca-texto, desfoque, lupa, recorte e moldura
- Gravação de vídeo da tela (FFmpeg; o instalador pode baixar)
- Fica na bandeja do Windows; pode iniciar com o Windows
- Tema claro, escuro ou seguindo o Windows (escolhido na instalação)
- Importar capturas do Screenpresso

**Instalar:** baixe ``Capturo-Setup-$version.exe`` abaixo e execute. O Windows pode avisar porque o instalador não é assinado: *Mais informações → Executar assim mesmo*.
"@
    gh release create "v$version" $setup --title "Capturo $version" --notes $notes
    gh repo view "$owner/$Repo" --web
} finally { Pop-Location }
