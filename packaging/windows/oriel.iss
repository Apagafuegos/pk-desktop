; The installer for Windows, for one user and without administrator rights.
;   iscc /DVersion=0.1.0 packaging\windows\oriel.iss
#define Root SourcePath + "..\.."

[Setup]
AppId=com.oriel.desktop
AppName=Oriel
AppVersion={#Version}
AppPublisher=Apagafuegos
AppPublisherURL=https://github.com/Apagafuegos/oriel-desktop
DefaultDirName={localappdata}\Programs\Oriel
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
WizardStyle=modern
SetupIconFile=oriel.ico
UninstallDisplayIcon={app}\oriel-desktop.exe
OutputDir={#Root}\dist
OutputBaseFilename=oriel-desktop-{#Version}-windows-x86_64

[Files]
Source: "{#Root}\target\release\oriel-desktop.exe"; DestDir: "{app}"
Source: "{#Root}\target\release\oriel-nm-host.exe"; DestDir: "{app}"
Source: "{#Root}\LICENSE"; DestDir: "{app}"

[Icons]
Name: "{autoprograms}\Oriel"; Filename: "{app}\oriel-desktop.exe"; AppUserModelID: "com.oriel.desktop"

[Run]
Filename: "{app}\oriel-desktop.exe"; Description: "{cm:LaunchProgram,Oriel}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\oriel-desktop.exe"; Parameters: "--unregister-browsers"; RunOnceId: "browsers"
