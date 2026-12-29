; The installer for Windows. It is built by the Release workflow with Inno Setup 6:
; the environment variable PACKAGE has the folder with the files to install.

#define Package GetEnv("PACKAGE")
#if Package == ""
  #error Set PACKAGE to the folder that has rsim.exe, relative to the root of the repository
#endif
#define Version GetStringFileInfo(SourcePath + "..\" + Package + "\rsim.exe", "ProductVersion")
#if Version == ""
  #error rsim.exe is missing or has no version
#endif

[Setup]
; Never change it: it is how an update finds the version that is already installed.
AppId={{BE5EA274-FCC9-4641-9BAD-5C98E3DCDE6B}
AppName=RemoteSimulator
AppVersion={#Version}
AppVerName=RemoteSimulator {#Version}
AppPublisher=Wilson Vargas
AppPublisherURL=https://github.com/wilsonvargas/remote-ios-simulator
VersionInfoVersion={#Version}
SourceDir=..
OutputDir=.
OutputBaseFilename={#Package}-setup
; Only for the current user, so it does not ask for an administrator.
PrivilegesRequired=lowest
DefaultDirName={autopf}\RemoteSimulator
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=crates\client\assets\icon.ico
UninstallDisplayIcon={app}\rsim.exe
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
; Tells the programs that are open that the PATH changed.
ChangesEnvironment=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[CustomMessages]
en.AddToPath=Add rsim to the PATH, to use "rsim run" in terminals and other editors
es.AddToPath=Agregar rsim al PATH, para usar "rsim run" en terminales y otros editores

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked
Name: "addtopath"; Description: "{cm:AddToPath}"; Flags: unchecked

[Files]
Source: "{#Package}\*"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\RemoteSimulator"; Filename: "{app}\rsim.exe"
Name: "{autodesktop}\RemoteSimulator"; Filename: "{app}\rsim.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\rsim.exe"; Description: "{cm:LaunchProgram,RemoteSimulator}"; Flags: nowait postinstall skipifsilent

[Code]
const
  Environment = 'Environment';

{ The folders in the PATH of the user, without the one of the app. }
function PathWithoutApp(Path: String): String;
var
  Folder: String;
  Position: Integer;
begin
  Result := '';
  while Path <> '' do
  begin
    Position := Pos(';', Path);
    if Position = 0 then
      Position := Length(Path) + 1;
    Folder := Copy(Path, 1, Position - 1);
    Delete(Path, 1, Position);
    if (Folder <> '') and (CompareText(RemoveBackslash(Folder), ExpandConstant('{app}')) <> 0) then
    begin
      if Result <> '' then
        Result := Result + ';';
      Result := Result + Folder;
    end;
  end;
end;

procedure ChangePath(Add: Boolean);
var
  Path: String;
  IsThere: Boolean;
begin
  { A PATH that could not be read has to be left as it is. }
  if not RegQueryStringValue(HKCU, Environment, 'Path', Path) then
  begin
    if RegValueExists(HKCU, Environment, 'Path') then
      Exit;
    Path := '';
  end;
  IsThere := Pos(';' + Lowercase(ExpandConstant('{app}')) + ';', ';' + Lowercase(Path) + ';') > 0;
  if IsThere = Add then
    Exit;
  Path := PathWithoutApp(Path);
  if Add then
  begin
    if Path <> '' then
      Path := Path + ';';
    Path := Path + ExpandConstant('{app}');
  end;
  if not RegWriteExpandStringValue(HKCU, Environment, 'Path', Path) then
    Log('Could not change the PATH');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    ChangePath(WizardIsTaskSelected('addtopath'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    ChangePath(False);
end;
