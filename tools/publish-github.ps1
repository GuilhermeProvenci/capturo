# Publishes Capturo on GitHub: creates the public repository (first time), pushes the code and
# makes a release with the installer from dist\. Needs the GitHub CLI (gh) signed in.
# Usage: double-click tools\publicar-no-github.cmd, or from the app folder:
#   powershell -ExecutionPolicy Bypass -File .\tools\publish-github.ps1
param([string]$Repo = "capturo")
# "Continue": in Windows PowerShell 5.1, "Stop" turns any message a program prints on stderr
# (gh does that for "repository not found") into a fatal error.
$ErrorActionPreference = "Continue"
$app = Split-Path -Parent $PSScriptRoot
Set-Location $app

function Fail($msg) { Write-Host ""; Write-Host "ERRO: $msg" -ForegroundColor Red; exit 1 }

if (-not (Get-Command gh -ErrorAction SilentlyContinue)) { Fail "o GitHub CLI (gh) não está instalado: https://cli.github.com" }
cmd /c "gh auth status >nul 2>&1"
if ($LASTEXITCODE -ne 0) { Fail "entre na sua conta antes: gh auth login" }

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$setup = "dist\Capturo-Setup-$version.exe"
if (-not (Test-Path $setup)) { Fail "$setup não existe: rode installer\build-installer.ps1 antes" }

$owner = (cmd /c "gh api user --jq .login 2>nul").Trim()
if (-not $owner) { Fail "não consegui ler o nome da sua conta no GitHub" }
Write-Host "Conta: $owner   Repositório: $owner/$Repo   Versão: $version"

cmd /c "gh repo view $owner/$Repo >nul 2>&1"
if ($LASTEXITCODE -ne 0) {
    Write-Host "Criando o repositório público $owner/$Repo e enviando o código..."
    gh repo create $Repo --public --description "Capturas de tela, anotações e gravação de vídeo para Windows" --source . --remote origin --push
    if ($LASTEXITCODE -ne 0) { Fail "não foi possível criar o repositório" }
} else {
    Write-Host "O repositório já existe; enviando o código..."
    $remotes = @(git remote)
    if ($remotes -notcontains "origin") { git remote add origin "https://github.com/$owner/$Repo.git" }
    git push -u origin main
    if ($LASTEXITCODE -ne 0) { Fail "não foi possível enviar o código (git push)" }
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
$notesFile = Join-Path $env:TEMP "capturo-release-notes.md"
[IO.File]::WriteAllText($notesFile, $notes, (New-Object Text.UTF8Encoding($false)))

cmd /c "gh release view v$version -R $owner/$Repo >nul 2>&1"
if ($LASTEXITCODE -eq 0) {
    Write-Host "A release v$version já existe; atualizando o instalador..."
    gh release upload "v$version" $setup -R "$owner/$Repo" --clobber
} else {
    Write-Host "Criando a release v$version com o instalador..."
    gh release create "v$version" $setup -R "$owner/$Repo" --title "Capturo $version" --notes-file $notesFile
}
if ($LASTEXITCODE -ne 0) { Fail "não foi possível criar a release" }

Write-Host ""
Write-Host "Pronto: https://github.com/$owner/$Repo/releases/latest" -ForegroundColor Green
Start-Process "https://github.com/$owner/$Repo/releases/latest"
