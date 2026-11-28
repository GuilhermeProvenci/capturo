<p align="center">
  <img src="assets/logo.png" width="112" alt="Capturo">
</p>

<h1 align="center">Capturo</h1>

<p align="center">Capturas de tela, anotações e gravação de vídeo para Windows — leve, rápido e em português.</p>

<p align="center">
  <a href="../../releases/latest"><b>⬇ Baixar o instalador</b></a>
</p>

## O que ele faz

- **Print Screen** abre a seleção de área em qualquer lugar, com lupa de pixels, encaixe em janelas e o tamanho da seleção.
- **Modos de captura:** área, tela inteira, todas as telas, janela, última área, com atraso e conta-gotas de cor.
- **Editor:** seta, linha, retângulo, elipse, texto, numeração (1 2 3, A B C, I II III), marca-texto, desfoque/pixelização, caneta, lupa, recorte, redimensionar e moldura com sombra. Desfazer/refazer, copiar e salvar (PNG, JPEG, BMP).
- **Vídeo:** grava a tela inteira ou uma área em MP4 (usa o FFmpeg; o instalador pode baixá-lo para você).
- **Galeria** das capturas recentes, com miniaturas, copiar, mostrar na pasta e excluir (para a Lixeira).
- **Fica na bandeja** perto do relógio: fechar a janela não encerra o programa e os atalhos continuam valendo. Pode iniciar com o Windows.
- **Tema claro, escuro ou seguindo o Windows**, escolhido já na instalação e alterável nas Configurações.
- **Importar do Screenpresso:** traz as capturas e vídeos (ou passa a usar a mesma pasta) para você poder desinstalá-lo.

## Atalhos

Todos os atalhos podem ser trocados em **Configurações → Atalhos de teclado**: os globais (que funcionam em qualquer programa), os da seleção de área e os do editor. Dá pra combinar Ctrl, Shift, Alt e Win com qualquer letra, número, F1–F24, Print Screen, Pause e outras teclas, ou deixar uma ação sem atalho. O botão **Voltar aos atalhos padrão** desfaz tudo.

Os padrões:

| Tecla | Ação |
|---|---|
| Print Screen | Capturar uma área |
| Alt + Print Screen | Capturar a janela ativa |
| Shift + Print Screen | Capturar a última área |
| Ctrl + Shift + Alt + Print Screen | Capturar a tela inteira |
| Ctrl + Print Screen | Gravar / parar vídeo da tela |
| Ctrl + Shift + Print Screen | Gravar vídeo de uma área |
| Win + Print Screen | Abrir a galeria |

Na seleção de área: `Enter` captura a tela inteira, `Esc` cancela.

No editor: `V` selecionar, `A` seta, `L` linha, `R` retângulo, `E` elipse, `T` texto, `N` numeração, `H` marca-texto, `B` desfocar, `P` caneta, `M` lupa, `C` recortar; `Ctrl+Z`/`Ctrl+Y`, `Ctrl+C`, `Ctrl+S`, `Ctrl+0`, `Delete`, `Enter` (aplicar o recorte), `Esc`.

## Instalação

Baixe `Capturo-Setup-<versão>.exe` em [Releases](../../releases/latest) e execute. Não precisa de administrador (instala só para o seu usuário).

> O instalador não é assinado digitalmente, então o Windows SmartScreen pode avisar na primeira vez: clique em **Mais informações → Executar assim mesmo**.

## Compilar

Precisa do [Rust](https://rustup.rs) (Windows, MSVC) e, para o instalador, do [Inno Setup 6.7+](https://jrsoftware.org/isdl.php).

```powershell
cargo build --release                      # target\release\capturo.exe
.\installer\build-installer.ps1            # dist\Capturo-Setup-<versão>.exe
```

### Testes

```powershell
cargo test --release                                                  # testes rápidos
cargo test --release --test desktop -- --ignored --test-threads=1     # testes de desktop
```

Os testes de desktop (`tests/desktop.rs`) abrem o `capturo.exe` de verdade, num perfil separado (variável `CAPTURO_PROFILE`), então rodam mesmo com o Capturo aberto. Eles apertam o atalho de captura com o programa na bandeja e com a janela aberta, conferem que a seleção abre na frente e recebe o teclado, que o `Esc` fecha sem deixar tela preta, que arrastar e `Enter` salvam a área certa, que a galeria aparece depois de capturar e que abrir o Capturo de novo mostra a janela já aberta. Usam o teclado e o mouse por uns 15 s: não mexa neles enquanto rodam. Quando um falha, o teste mostra o log do que o programa fez (`capturo.log` do perfil). Não rodam no GitHub Actions (o runner não tem área de trabalho pra janela): rode antes de abrir uma PR.

### Release pelo GitHub Actions

O workflow `.github/workflows/instalador.yml` compila, roda os testes e gera o instalador a cada push e pull request (o `.exe` fica nos artefatos da execução). Para publicar uma versão, suba o `version` do `Cargo.toml` e envie a tag correspondente:

```powershell
git tag v1.1.0
git push origin v1.1.0
```

A release é criada com o `Capturo-Setup-<versão>.exe` anexado.

O ícone é embutido no `.exe` pelo `rc.exe` do Windows SDK quando ele está instalado. As imagens de `assets/` são geradas pelo próprio programa: `capturo --write-assets assets`.

Feito com [egui](https://github.com/emilk/egui), [xcap](https://github.com/nashaofu/xcap), [tiny-skia](https://github.com/RazrFalcon/tiny-skia) e [global-hotkey](https://github.com/tauri-apps/global-hotkey).
