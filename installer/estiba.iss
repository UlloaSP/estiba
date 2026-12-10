; The installer of Estiba, for Inno Setup 6. Build it with installer/build.ps1,
; which passes the four values below.
;
; It installs for the person who runs it, without administrator rights: Estiba
; replaces its own exe when it updates, and it could not do that in a folder
; that belongs to the whole computer.

#ifndef AppVersion
  #error AppVersion is not set. Run installer/build.ps1.
#endif
#ifndef Arch
  #error Arch is not set. Run installer/build.ps1.
#endif
#ifndef Exe
  #error Exe is not set. Run installer/build.ps1.
#endif
#ifndef OutDir
  #error OutDir is not set. Run installer/build.ps1.
#endif

[Setup]
; The same for every version and both architectures, so that a newer
; installer updates what an older one put there. Never change it.
AppId={{B1CDA531-1204-4002-A4AE-6201FC284174}
AppName=Estiba
AppVersion={#AppVersion}
AppVerName=Estiba {#AppVersion}
AppPublisher=Pablo Ulloa
AppPublisherURL=https://github.com/UlloaSP/estiba
AppSupportURL=https://github.com/UlloaSP/estiba/issues
AppUpdatesURL=https://github.com/UlloaSP/estiba/releases
PrivilegesRequired=lowest
DefaultDirName={autopf}\Estiba
DisableProgramGroupPage=yes
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
OutputDir={#OutDir}
OutputBaseFilename=estiba-{#AppVersion}-windows-{#Arch}-setup
SetupIconFile=..\assets\logo\estiba.ico
UninstallDisplayIcon={app}\estiba.exe
UninstallDisplayName=Estiba
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; A running Estiba holds its exe. Setup asks to close it, and does not start
; it again by itself: the last page offers that.
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Exe}"; DestDir: "{app}"; DestName: "estiba.exe"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Estiba"; Filename: "{app}\estiba.exe"
Name: "{autodesktop}\Estiba"; Filename: "{app}\estiba.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\estiba.exe"; Description: "{cm:LaunchProgram,Estiba}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; The exe an update of Estiba's own left behind.
Type: files; Name: "{app}\estiba.exe.old"
