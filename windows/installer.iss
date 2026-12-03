; The Windows installer of OSULZER Connect (Inno Setup 6).
;
;   ISCC.exe /DAppVersion=0.1.1 windows\installer.iss
;
; writes out\OSULZER-Connect-<version>-Setup.exe. It installs for the current user only, without
; administrator rights: the program's own update replaces the program file and must be allowed
; to write there.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6E1B6B0C-3A0B-4D6C-9B1E-5C1F0C7E2A41}
AppName=OSULZER Connect
AppVersion={#AppVersion}
AppVerName=OSULZER Connect {#AppVersion}
AppPublisher=OSULZER
AppPublisherURL=https://www.osulzer.at
AppSupportURL=https://github.com/OSULZER/osulzer_connect
AppUpdatesURL=https://github.com/OSULZER/osulzer_connect/releases
VersionInfoVersion={#AppVersion}
PrivilegesRequired=lowest
DefaultDirName={autopf}\OSULZER Connect
DefaultGroupName=OSULZER Connect
DisableProgramGroupPage=yes
DisableDirPage=auto
LicenseFile=..\LICENSE
SetupIconFile=icon.ico
UninstallDisplayIcon={app}\osulzer-connect.exe
UninstallDisplayName=OSULZER Connect
OutputDir=..\out
OutputBaseFilename=OSULZER-Connect-{#AppVersion}-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "german"; MessagesFile: "compiler:Languages\German.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\osulzer-connect.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\NOTICE"; DestDir: "{app}"; DestName: "NOTICE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\OSULZER Connect"; Filename: "{app}\osulzer-connect.exe"
Name: "{autodesktop}\OSULZER Connect"; Filename: "{app}\osulzer-connect.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\osulzer-connect.exe"; Description: "{cm:LaunchProgram,OSULZER Connect}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; what the program's own update leaves beside the program file
Type: files; Name: "{app}\osulzer-connect.exe.old"
