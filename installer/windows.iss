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

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Package}\*"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\RemoteSimulator"; Filename: "{app}\rsim.exe"
Name: "{autodesktop}\RemoteSimulator"; Filename: "{app}\rsim.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\rsim.exe"; Description: "{cm:LaunchProgram,RemoteSimulator}"; Flags: nowait postinstall skipifsilent
