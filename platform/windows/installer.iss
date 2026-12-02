; Windows installer for twig (Inno Setup 6). `cargo xtask dist` compiles it
; from the staged package folder, after signing the exe:
;
;   ISCC /DVersion=0.1.0 /DFileVersion=0.1.0 /DSource=<stage folder>
;        /DOutputDir=<folder> /DOutputName=<file name without .exe>
;        platform\windows\installer.iss
;
; It asks whether to install for the current user (the default, no
; administrator rights, into %LOCALAPPDATA%\Programs\twig) or for all users
; (Program Files); /CURRENTUSER and /ALLUSERS choose on the command line.
; Keep AppId: a new setup finds and replaces the install by it.
;
; twig updates itself by running a newer setup silently with /RELAUNCH=yes
; (crates/twig-core/src/update/install.rs), which starts it again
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
  #define OutputName "twig-" + Version + "-windows-x64-setup"
#endif

#define Exe "twig.exe"

[Setup]
AppId={{351F3F1B-F46E-4422-96C7-53A0D42D3C03}
AppName=twig
AppVersion={#Version}
AppVerName=twig {#Version}
AppPublisher=twig
AppPublisherURL=https://github.com/haowang1013/twig
AppSupportURL=https://github.com/haowang1013/twig/issues
AppUpdatesURL=https://github.com/haowang1013/twig/releases
VersionInfoVersion={#FileVersion}
VersionInfoProductName=twig
VersionInfoDescription=twig Setup
DefaultDirName={autopf}\twig
DefaultGroupName=twig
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
SetupIconFile=..\..\crates\twig\resources\twig.ico
UninstallDisplayIcon={app}\{#Exe}
UninstallDisplayName=twig
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; Close a running twig before replacing it.
CloseApplications=yes
CloseApplicationsFilter={#Exe}
RestartApplications=no

[Tasks]
Name: desktopicon; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#Source}\{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\README.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\twig"; Filename: "{app}\{#Exe}"
Name: "{autodesktop}\twig"; Filename: "{app}\{#Exe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#Exe}"; Description: "Start twig"; Flags: postinstall nowait skipifsilent
; After an update from the app (silent, /RELAUNCH=yes).
Filename: "{app}\{#Exe}"; Flags: nowait runasoriginaluser; Check: Relaunch

[UninstallDelete]
Type: dirifempty; Name: "{app}"

[Code]
function Relaunch: Boolean;
begin
  Result := WizardSilent and (CompareText(ExpandConstant('{param:relaunch|no}'), 'yes') = 0);
end;
