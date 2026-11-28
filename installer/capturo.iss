; Capturo installer (Inno Setup 6.7+). Build: build-installer.ps1 in this folder.
; Per-user install (no administrator rights), Portuguese and English, light/dark wizard that
; follows Windows, a page to choose Capturo's theme, optional desktop shortcut, start with
; Windows and FFmpeg (for video) through winget.

#define AppName "Capturo"
#ifndef AppVersion
  #define AppVersion "1.0.0"
#endif
#define AppExe "capturo.exe"
#define Assets "..\assets"

[Setup]
AppId={{B7F3C2A1-5D4E-4F8B-9C6A-2E1D0F3A7B95}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppName}
AppComments=Capturas de tela, anotações e gravação de vídeo
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableWelcomePage=no
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\dist
OutputBaseFilename=Capturo-Setup-{#AppVersion}
SetupIconFile={#Assets}\icon.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
Compression=lzma2/ultra64
SolidCompression=yes
; looks: modern wizard that follows Windows' light/dark mode, with Capturo's pictures
WizardStyle=modern dynamic
WizardSizePercent=110
WizardImageFile={#Assets}\wizard-side-100.png,{#Assets}\wizard-side-125.png,{#Assets}\wizard-side-150.png,{#Assets}\wizard-side-200.png
WizardSmallImageFile={#Assets}\wizard-small-100.png,{#Assets}\wizard-small-125.png,{#Assets}\wizard-small-150.png,{#Assets}\wizard-small-200.png
; the same pictures in dark mode (otherwise Inno swaps in its own dark images)
WizardImageFileDynamicDark={#Assets}\wizard-side-100.png,{#Assets}\wizard-side-125.png,{#Assets}\wizard-side-150.png,{#Assets}\wizard-side-200.png
WizardSmallImageFileDynamicDark={#Assets}\wizard-small-100.png,{#Assets}\wizard-small-125.png,{#Assets}\wizard-small-150.png,{#Assets}\wizard-small-200.png
WizardBackImageFile={#Assets}\wizard-back-light-100.png,{#Assets}\wizard-back-light-125.png,{#Assets}\wizard-back-light-150.png,{#Assets}\wizard-back-light-200.png
WizardBackImageFileDynamicDark={#Assets}\wizard-back-dark-100.png,{#Assets}\wizard-back-dark-125.png,{#Assets}\wizard-back-dark-150.png,{#Assets}\wizard-back-dark-200.png
; Capturo holds this mutex while running: Setup asks to close it first
AppMutex=CapturoAppMutex
CloseApplications=yes
RestartApplications=no
VersionInfoVersion={#AppVersion}
VersionInfoProductName={#AppName}
VersionInfoDescription=Instalador do {#AppName}
ShowLanguageDialog=auto

[Languages]
Name: "pt"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
pt.WelcomeExtra=O Capturo tira capturas de tela, permite anotar com setas, textos e desfoque, e grava vídeos da tela.%n%nO Print Screen passa a abrir o Capturo. Ele fica perto do relógio enquanto você trabalha.
en.WelcomeExtra=Capturo takes screenshots, lets you annotate them with arrows, text and blur, and records screen videos.%n%nPrint Screen opens Capturo. It stays next to the clock while you work.
pt.WelcomeNext=Clique em Avançar para continuar.
en.WelcomeNext=Click Next to continue.
pt.ThemeTitle=Aparência
en.ThemeTitle=Appearance
pt.ThemeSubtitle=Escolha o tema do Capturo.
en.ThemeSubtitle=Choose Capturo's theme.
pt.ThemeText=Dá para trocar depois em Configurações > Geral.
en.ThemeText=You can change it later in Settings > General.
pt.ThemeSystem=Seguir o Windows (claro de dia, escuro se o Windows estiver escuro)
en.ThemeSystem=Follow Windows
pt.ThemeLight=Claro
en.ThemeLight=Light
pt.ThemeDark=Escuro
en.ThemeDark=Dark
pt.Options=Opções:
en.Options=Options:
pt.AutoStart=Iniciar o Capturo junto com o Windows (o Print Screen funciona desde o início)
en.AutoStart=Start Capturo with Windows (Print Screen works right away)
pt.GetFFmpeg=Baixar o FFmpeg pelo winget (necessário para gravar vídeo)
en.GetFFmpeg=Download FFmpeg with winget (needed to record video)
pt.InstallingFFmpeg=Baixando o FFmpeg (pode levar alguns minutos)...
en.InstallingFFmpeg=Downloading FFmpeg (this can take a few minutes)...
pt.ApplyingTheme=Aplicando o tema...
en.ApplyingTheme=Applying the theme...

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "autostart"; Description: "{cm:AutoStart}"; GroupDescription: "{cm:Options}"
Name: "ffmpeg"; Description: "{cm:GetFFmpeg}"; GroupDescription: "{cm:Options}"; Check: NeedsFFmpeg

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
; an automatic update (Capturo runs this Setup with /UPDATE, silent) keeps the theme, the
; "start with Windows" choice and FFmpeg as the person left them in Capturo itself
Filename: "{app}\{#AppExe}"; Parameters: "--set-theme {code:ThemeArg}"; Flags: runhidden waituntilterminated; StatusMsg: "{cm:ApplyingTheme}"; Check: not IsUpdate
Filename: "{app}\{#AppExe}"; Parameters: "--set-autostart on"; Flags: runhidden waituntilterminated; Tasks: autostart; Check: not IsUpdate
Filename: "{app}\{#AppExe}"; Parameters: "--set-autostart off"; Flags: runhidden waituntilterminated; Tasks: not autostart; Check: not IsUpdate
Filename: "winget.exe"; Parameters: "install --id Gyan.FFmpeg -e --silent --accept-package-agreements --accept-source-agreements"; Flags: runhidden waituntilterminated skipifdoesntexist; Tasks: ffmpeg; StatusMsg: "{cm:InstallingFFmpeg}"; Check: not IsUpdate
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
; /RELAUNCH (with /TRAY: in the notification area): Capturo again after the update
Filename: "{app}\{#AppExe}"; Parameters: "{code:RelaunchArgs}"; Flags: nowait; Check: HasParam('/RELAUNCH')

[UninstallRun]
Filename: "{app}\{#AppExe}"; Parameters: "--set-autostart off"; Flags: runhidden waituntilterminated; RunOnceId: "CapturoAutostartOff"

[UninstallDelete]
; settings only; captures in the person's folders are never touched
Type: filesandordirs; Name: "{userappdata}\Capturo"
; the FFmpeg downloaded inside Capturo (when it was not on the computer)
Type: filesandordirs; Name: "{localappdata}\Capturo\ffmpeg"
Type: dirifempty; Name: "{localappdata}\Capturo"

[Code]
var
  ThemePage: TInputOptionWizardPage;

{ True when Setup was started with this switch (any case), e.g. /UPDATE. }
function HasParam(Name: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), Name) = 0 then
      Result := True;
end;

{ Started by Capturo's automatic update. }
function IsUpdate: Boolean;
begin
  Result := HasParam('/UPDATE');
end;

function RelaunchArgs(Param: String): String;
begin
  Result := '--updated';
  if HasParam('/TRAY') then
    Result := Result + ' --tray';
end;

{ Preselects the theme already saved by an earlier Capturo, if any. }
function SavedThemeIndex: Integer;
var
  Text: AnsiString;
begin
  Result := 0;
  if LoadStringFromFile(ExpandConstant('{userappdata}\Capturo\settings.json'), Text) then
  begin
    if Pos('"theme": "light"', Text) > 0 then Result := 1
    else if Pos('"theme": "dark"', Text) > 0 then Result := 2;
  end;
end;

procedure InitializeWizard;
begin
  WizardForm.WelcomeLabel2.Caption := CustomMessage('WelcomeExtra') + #13#10#13#10 + CustomMessage('WelcomeNext');
  ThemePage := CreateInputOptionPage(wpSelectDir, CustomMessage('ThemeTitle'), CustomMessage('ThemeSubtitle'),
    CustomMessage('ThemeText'), True, False);
  ThemePage.Add(CustomMessage('ThemeSystem'));
  ThemePage.Add(CustomMessage('ThemeLight'));
  ThemePage.Add(CustomMessage('ThemeDark'));
  ThemePage.SelectedValueIndex := SavedThemeIndex;
end;

function ThemeArg(Param: String): String;
begin
  case ThemePage.SelectedValueIndex of
    1: Result := 'light';
    2: Result := 'dark';
  else
    Result := 'system';
  end;
end;

{ FFmpeg is offered only when Capturo would not find it already. }
function NeedsFFmpeg: Boolean;
begin
  Result := (FileSearch('ffmpeg.exe', GetEnv('PATH')) = '')
    and not FileExists(ExpandConstant('{localappdata}\Microsoft\WinGet\Links\ffmpeg.exe'))
    and not FileExists(ExpandConstant('{localappdata}\Learnpulse\Screenpresso\FFmpeg\ffmpeg.exe'));
end;
