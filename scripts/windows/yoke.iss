[Setup]
AppId=dev.yoke.agent
AppName=Yoke
AppVersion={#YokeVersion}
AppPublisher=Liripo
DefaultDirName={localappdata}\Programs\Yoke Desktop
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayIcon={app}\yoke-desktop.exe
WizardStyle=modern
Compression=lzma2
SolidCompression=yes

[Files]
Source: "{#YokeBinary}"; DestDir: "{app}"; DestName: "yoke-desktop.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"
Source: "..\..\THIRD-PARTY-NOTICES"; DestDir: "{app}"
Source: "..\..\ui\desktop\shadcn\LICENSE"; DestDir: "{app}\licenses\shadcn-nsh"
Source: "..\..\ui\desktop\shadcn\LICENSE-APACHE"; DestDir: "{app}\licenses\shadcn-nsh"
Source: "..\..\ui\desktop\shadcn\NOTICE"; DestDir: "{app}\licenses\shadcn-nsh"

[Icons]
Name: "{autoprograms}\Yoke"; Filename: "{app}\yoke-desktop.exe"

[Run]
Filename: "{app}\yoke-desktop.exe"; Description: "Launch Yoke"; Flags: nowait postinstall skipifsilent
