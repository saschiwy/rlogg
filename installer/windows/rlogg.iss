; Inno Setup script for rlogg (per-user install, no admin rights needed).
; Build: iscc /DAppVersion=0.1.0 /DSourceExe=..\..\target\release\rlogg.exe installer\windows\rlogg.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\target\release\rlogg.exe"
#endif

[Setup]
AppId={{6E1B7C52-3F0A-4C1E-9B5D-7A2F4D8C9E10}
AppName=rlogg
AppVersion={#AppVersion}
AppVerName=rlogg {#AppVersion}
AppPublisher=rlogg
AppPublisherURL=https://github.com/saschiwy/rlogg
AppSupportURL=https://github.com/saschiwy/rlogg/issues
DefaultDirName={autopf}\rlogg
DefaultGroupName=rlogg
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist
OutputBaseFilename=rlogg-setup-{#AppVersion}-x86_64
SetupIconFile=..\..\assets\icons\rlogg.ico
UninstallDisplayIcon={app}\rlogg.exe
UninstallDisplayName=rlogg
LicenseFile=..\..\LICENSE
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ChangesAssociations=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"

[CustomMessages]
en.AssocLog=Open .log files with rlogg
de.AssocLog=.log-Dateien mit rlogg öffnen
en.OpenWith=Add rlogg to "Open with" for text and log files
de.OpenWith=rlogg zu „Öffnen mit“ für Text- und Logdateien hinzufügen
en.Integration=Windows integration:
de.Integration=Windows-Integration:

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "openwith"; Description: "{cm:OpenWith}"; GroupDescription: "{cm:Integration}"
Name: "assoclog"; Description: "{cm:AssocLog}"; GroupDescription: "{cm:Integration}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\rlogg"; Filename: "{app}\rlogg.exe"
Name: "{autodesktop}\rlogg"; Filename: "{app}\rlogg.exe"; Tasks: desktopicon

[Registry]
; ProgID used by "Open with" and the optional .log association
Root: HKA; Subkey: "Software\Classes\rlogg.log"; ValueType: string; ValueName: ""; ValueData: "Log file"; Flags: uninsdeletekey; Tasks: openwith assoclog
Root: HKA; Subkey: "Software\Classes\rlogg.log\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\rlogg.exe,0"; Tasks: openwith assoclog
Root: HKA; Subkey: "Software\Classes\rlogg.log\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\rlogg.exe"" ""%1"""; Tasks: openwith assoclog
Root: HKA; Subkey: "Software\Classes\Applications\rlogg.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\rlogg.exe"" ""%1"""; Flags: uninsdeletekey; Tasks: openwith assoclog
; "Open with" entries (do not change the default program)
Root: HKA; Subkey: "Software\Classes\.log\OpenWithProgids"; ValueType: string; ValueName: "rlogg.log"; ValueData: ""; Flags: uninsdeletevalue; Tasks: openwith
Root: HKA; Subkey: "Software\Classes\.txt\OpenWithProgids"; ValueType: string; ValueName: "rlogg.log"; ValueData: ""; Flags: uninsdeletevalue; Tasks: openwith
; make rlogg the default program for .log (only when chosen)
Root: HKA; Subkey: "Software\Classes\.log"; ValueType: string; ValueName: ""; ValueData: "rlogg.log"; Flags: uninsdeletevalue; Tasks: assoclog

[Run]
Filename: "{app}\rlogg.exe"; Description: "{cm:LaunchProgram,rlogg}"; Flags: nowait postinstall skipifsilent
