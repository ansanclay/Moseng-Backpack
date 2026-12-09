; Moseng's Backpack setup (Inno Setup 6). Built by tools/release.py:
;
;   ISCC /DAppVersion=<version> /DAppExe=<built exe> /O<dist folder> installer/MosengBackpack.iss
;
; → MosengBackpack-<version>-setup.exe: installs MosengBackpack.exe into
; Program Files (the user may pick another folder), with Start menu and
; desktop shortcuts and an uninstaller. Settings, the layout, sidecars and
; previews live elsewhere, so installing, updating and uninstalling never
; touch them.
;
; An installed Backpack updates itself by running a newer setup with
; /SILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /RELAUNCH=1
; (backpack-app's update.rs): Windows asks for permission, the setup closes
; Backpack, installs and starts it again (--after-update 0).

#define AppName "Moseng's Backpack"
#define AppExeName "MosengBackpack.exe"
#ifndef AppVersion
  #error Pass /DAppVersion=<version> (tools/release.py does)
#endif
#ifndef AppExe
  #error Pass /DAppExe=<path of backpack-app.exe> (tools/release.py does)
#endif

[Setup]
AppId={{F7D613BA-EFD3-46D7-B664-114D924326BC}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Moseng
AppPublisherURL=https://github.com/ansanclay/Moseng-Backpack
AppUpdatesURL=https://github.com/ansanclay/Moseng-Backpack/releases
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\Moseng Backpack
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=MosengBackpack-{#AppVersion}-setup
SetupIconFile=..\crates\backpack-app\assets\icon.ico
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppName}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#AppExe}"; DestDir: "{app}"; DestName: "{#AppExeName}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Run]
; Installing: the last page offers to start it. Updating (/RELAUNCH=1): it
; starts again by itself. Either way as the user who ran the setup.
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent runasoriginaluser
Filename: "{app}\{#AppExeName}"; Parameters: "--after-update 0"; Flags: nowait runasoriginaluser; Check: Relaunch

[Code]
function Relaunch: Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCH|0}') = '1';
end;
