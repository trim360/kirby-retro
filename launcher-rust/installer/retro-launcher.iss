; Installateur de Retro Launcher. Installation par utilisateur : aucun droit administrateur.
; Compilation : ISCC /DAppVersion=1.2.0 installer\retro-launcher.iss

#ifndef AppVersion
  #define AppVersion "1.2.0"
#endif

[Setup]
AppId={{6E3B8F52-9C54-4B8E-9B1F-5D1A2C7E4A10}
AppName=Retro Launcher
AppVersion={#AppVersion}
AppPublisher=Retro
DefaultDirName={autopf}\Retro Launcher
DefaultGroupName=Retro Launcher
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=RetroLauncher-Setup-{#AppVersion}
SetupIconFile=..\assets\icon.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\retro-launcher.exe
DisableProgramGroupPage=yes
CloseApplications=yes

[Languages]
Name: "french"; MessagesFile: "compiler:Languages\French.isl"

[Tasks]
Name: "desktopicon"; Description: "Créer un raccourci sur le Bureau"; Flags: unchecked
Name: "components"; Description: "Installer RetroArch et les cores nécessaires (téléchargement officiel vérifié, recommandé)"

[Files]
Source: "..\target\release\retro-launcher.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Retro Launcher"; Filename: "{app}\retro-launcher.exe"
Name: "{autodesktop}\Retro Launcher"; Filename: "{app}\retro-launcher.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\retro-launcher.exe"; Parameters: "--install-protocol"; Flags: runhidden; StatusMsg: "Association des liens kirbyretro://…"
Filename: "{app}\retro-launcher.exe"; Description: "Lancer Retro Launcher"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\retro-launcher.exe"; Parameters: "--uninstall-protocol"; Flags: runhidden; RunOnceId: "RemoveProtocol"

[Code]
var
  ComponentsFailed: Boolean;
  ComponentsError: String;

function JsonField(const Json, Name: String): String;
var
  P, Q: Integer;
begin
  Result := '';
  P := Pos('"' + Name + '":', Json);
  if P = 0 then Exit;
  P := P + Length(Name) + 3;
  if Copy(Json, P, 1) = '"' then
  begin
    Q := P + 1;
    while (Q <= Length(Json)) and (Copy(Json, Q, 1) <> '"') do Q := Q + 1;
    Result := Copy(Json, P + 1, Q - P - 1);
  end
  else
  begin
    Q := P;
    while (Q <= Length(Json)) and (Pos(Copy(Json, Q, 1), ',}') = 0) do Q := Q + 1;
    Result := Copy(Json, P, Q - P);
  end;
end;

procedure InstallComponents;
var
  ProgressFile, Json: AnsiString;
  ResultCode, Waited, Percent: Integer;
  Done: Boolean;
begin
  ProgressFile := ExpandConstant('{tmp}\components-progress.json');
  DeleteFile(ProgressFile);
  WizardForm.StatusLabel.Caption := 'Installation de RetroArch et des cores…';
  WizardForm.ProgressGauge.Style := npbstNormal;
  WizardForm.ProgressGauge.Min := 0;
  WizardForm.ProgressGauge.Max := 100;
  WizardForm.ProgressGauge.Position := 0;
  if not Exec(ExpandConstant('{app}\retro-launcher.exe'), '--setup --progress-file "' + ProgressFile + '"', '', SW_HIDE, ewNoWait, ResultCode) then
  begin
    ComponentsFailed := True;
    ComponentsError := 'Le programme d''installation des composants n''a pas pu démarrer.';
    Exit;
  end;
  Done := False;
  Waited := 0;
  while (not Done) and (Waited < 3600) do
  begin
    Sleep(500);
    Waited := Waited + 1;
    if LoadStringFromFile(ProgressFile, Json) then
    begin
      Percent := StrToIntDef(JsonField(Json, 'percent'), 0);
      WizardForm.ProgressGauge.Position := Percent;
      WizardForm.FilenameLabel.Caption := JsonField(Json, 'step');
      if JsonField(Json, 'done') = 'true' then
      begin
        Done := True;
        if JsonField(Json, 'error') <> 'null' then
        begin
          ComponentsFailed := True;
          ComponentsError := JsonField(Json, 'error');
        end;
      end;
    end;
  end;
  if not Done then
  begin
    ComponentsFailed := True;
    ComponentsError := 'Délai dépassé.';
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('components') then
    InstallComponents;
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID = wpFinished) and ComponentsFailed then
    WizardForm.FinishedLabel.Caption := WizardForm.FinishedLabel.Caption + #13#10#13#10 +
      'Les composants n''ont pas tous pu être installés (' + ComponentsError + '). ' +
      'Ouvre « Composants » dans le launcher pour réessayer ou réparer.';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    if DirExists(ExpandConstant('{app}\components')) then
      if MsgBox('Supprimer aussi RetroArch, les cores téléchargés et les sauvegardes locales qu''ils contiennent ?' + #13#10 +
                'Tes ROMs et ta configuration ne sont pas touchées.', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(ExpandConstant('{app}\components'), True, True, True);
end;
