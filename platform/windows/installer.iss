; Windows installer for grit (Inno Setup 6). `cargo xtask dist` compiles it
; from the staged package folder, after signing the exe:
;
;   ISCC /DVersion=0.1.0 /DFileVersion=0.1.0 /DSource=<stage folder>
;        /DOutputDir=<folder> /DOutputName=<file name without .exe>
;        platform\windows\installer.iss
;
; It asks whether to install for the current user (the default, no
; administrator rights, into %LOCALAPPDATA%\Programs\grit) or for all users
; (Program Files); /CURRENTUSER and /ALLUSERS choose on the command line.
; Keep AppId: a new setup finds and replaces the install by it.
;
; grit updates itself by running a newer setup silently with /RELAUNCH=yes
; (crates/grit-core/src/update/install.rs), which starts it again
; afterwards.

#ifndef Version
  #error Pass /DVersion=<version>
#endif
#ifndef FileVersion
  #define FileVersion Version
#endif
#ifndef Source
  #error Pass /DSource=<staged package folder>
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#ifndef OutputName
  #define OutputName "grit-" + Version + "-windows-x64-setup"
#endif

#define Exe "grit.exe"

[Setup]
AppId={{351F3F1B-F46E-4422-96C7-53A0D42D3C03}
AppName=grit
AppVersion={#Version}
AppVerName=grit {#Version}
AppPublisher=grit
AppPublisherURL=https://github.com/directivegames/grit
AppSupportURL=https://github.com/directivegames/grit/issues
AppUpdatesURL=https://github.com/directivegames/grit/releases
VersionInfoVersion={#FileVersion}
VersionInfoProductName=grit
VersionInfoDescription=grit Setup
DefaultDirName={autopf}\grit
DefaultGroupName=grit
DisableProgramGroupPage=yes
DisableDirPage=auto
; Just me by default; the first page offers all users.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}
SetupIconFile=..\..\crates\grit\resources\grit.ico
UninstallDisplayIcon={app}\{#Exe}
UninstallDisplayName=grit
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; Close a running grit before replacing it.
CloseApplications=yes
CloseApplicationsFilter={#Exe}
RestartApplications=no

[Tasks]
Name: desktopicon; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#Source}\{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\README.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\grit"; Filename: "{app}\{#Exe}"
Name: "{autodesktop}\grit"; Filename: "{app}\{#Exe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#Exe}"; Description: "Start grit"; Flags: postinstall nowait skipifsilent
; After an update from the app (silent, /RELAUNCH=yes).
Filename: "{app}\{#Exe}"; Flags: nowait runasoriginaluser; Check: Relaunch

[UninstallDelete]
Type: dirifempty; Name: "{app}"

[Code]
function Relaunch: Boolean;
begin
  Result := WizardSilent and (CompareText(ExpandConstant('{param:relaunch|no}'), 'yes') = 0);
end;
