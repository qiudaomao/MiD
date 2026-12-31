#ifndef MyAppVersion
  #define MyAppVersion "0.4.1"
#endif

[Setup]
AppId={{B4D18E9A-7C3F-4E21-9A6B-5D0F3A2E9C41}
AppName=MiD
AppVersion={#MyAppVersion}
AppVerName=MiD {#MyAppVersion}
AppPublisher=MiD
AppPublisherURL=https://github.com/qiudaomao/MiD
AppSupportURL=https://github.com/qiudaomao/MiD/issues
DefaultDirName={autopf}\MiD
DefaultGroupName=MiD
AllowNoIcons=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\..
OutputBaseFilename=MiD-windows-x86_64-setup
SetupIconFile=..\..\assets\icon.ico
UninstallDisplayIcon={app}\mid.exe
UninstallDisplayName=MiD
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ChangesEnvironment=yes
CloseApplications=force
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "addtopath"; Description: "Add MiD (mid-cli) to user PATH"; GroupDescription: "Additional tasks:"

[Files]
Source: "..\..\target\release\mid.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\mid-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\icon.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\MiD"; Filename: "{app}\mid.exe"; IconFilename: "{app}\icon.ico"
Name: "{group}\Uninstall MiD"; Filename: "{uninstallexe}"; IconFilename: "{app}\icon.ico"
Name: "{autodesktop}\MiD"; Filename: "{app}\mid.exe"; IconFilename: "{app}\icon.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\mid.exe"; Description: "{cm:LaunchProgram,MiD}"; Flags: nowait postinstall skipifsilent

[Code]
const
  EnvKey = 'Environment';

procedure AddToUserPath(Dir: string);
var
  Paths: string;
  UpperPaths, UpperDir: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', Paths) then
    Paths := '';
  UpperPaths := ';' + Uppercase(Paths) + ';';
  UpperDir := ';' + Uppercase(Dir) + ';';
  if Pos(UpperDir, UpperPaths) = 0 then
  begin
    if (Length(Paths) > 0) and (Paths[Length(Paths)] <> ';') then
      Paths := Paths + ';';
    Paths := Paths + Dir;
    RegWriteExpandStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', Paths);
  end;
end;

procedure RemoveFromUserPath(Dir: string);
var
  Paths, ResultPaths, Entry: string;
  P: Integer;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', Paths) then
    Exit;
  ResultPaths := '';
  while Length(Paths) > 0 do
  begin
    P := Pos(';', Paths);
    if P = 0 then
    begin
      Entry := Paths;
      Paths := '';
    end
    else
    begin
      Entry := Copy(Paths, 1, P - 1);
      Delete(Paths, 1, P);
    end;
    if (Length(Entry) > 0) and (CompareText(Entry, Dir) <> 0) then
    begin
      if Length(ResultPaths) > 0 then
        ResultPaths := ResultPaths + ';';
      ResultPaths := ResultPaths + Entry;
    end;
  end;
  RegWriteExpandStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', ResultPaths);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    AddToUserPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveFromUserPath(ExpandConstant('{app}'));
end;
