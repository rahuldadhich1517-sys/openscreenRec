#if VER != EncodeVer(7, 1, 1, 0)
  #error OpenScreenRec packaging requires Inno Setup 7.1.1.0 exactly.
#endif

; OpenScreenRec Windows x64 Installer Script
; Target Compiler: Inno Setup 7.1.1 x64 (pinned)
; Initial Release Status: Unsigned (no SignTool / SignedUninstaller configured)

#ifndef MyAppVersion
  #define MyAppVersion "0.3.0"
#endif

#ifndef MySourceDir
  #define MySourceDir "..\dist\staging\OpenScreenRec"
#endif

#define MyAppName "OpenScreenRec"
#define MyAppPublisher "OpenScreenRec Project"
#define MyAppExeName "openscreenrec.exe"
#define MyAppRepoURL "https://github.com/rahuldadhich1517-sys/openscreenRec"
#define MyAppSupportURL "https://github.com/rahuldadhich1517-sys/openscreenRec/issues"
#define MyAppUpdatesURL "https://github.com/rahuldadhich1517-sys/openscreenRec/releases"
; Permanent AppId GUID â€” never regenerate across versions
#define MyAppId "{{9F2CA7D8-7A19-4964-9673-775455A9D847}"

[Setup]
AppId={#MyAppId}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppRepoURL}
AppSupportURL={#MyAppSupportURL}
AppUpdatesURL={#MyAppUpdatesURL}
VersionInfoVersion={#MyAppVersion}.0
VersionInfoCompany={#MyAppPublisher}
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion={#MyAppVersion}
VersionInfoDescription=OpenScreenRec Installer
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
UsePreviousAppDir=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19045
AppMutex=Local\OpenScreenRecSingleInstance
CloseApplications=yes
CloseApplicationsFilter=openscreenrec.exe
OutputBaseFilename=OpenScreenRec-{#MyAppVersion}-windows-x64-setup
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern dynamic
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
LicenseFile={#MySourceDir}\LICENSE
SetupIconFile=..\crates\app\assets\openscreenrec.ico

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#MySourceDir}\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#MySourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#MySourceDir}\README.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#MySourceDir}\ui\dist\*"; DestDir: "{app}\ui\dist"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ConfigDir: String;
  LocalAppDir: String;
  PromptMsg: String;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    if UninstallSilent then
      Exit;

    PromptMsg :=
      'Do you also want to remove OpenScreenRec settings (%APPDATA%\OpenScreenRec), ' +
      'diagnostic logs, and the dedicated Edge profile (%LOCALAPPDATA%\OpenScreenRec)?' + #13#10 + #13#10 +
      'Your recordings, screenshots, and custom output folders will NOT be deleted.';

    if MsgBox(PromptMsg, mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
    begin
      ConfigDir := ExpandConstant('{userappdata}\OpenScreenRec');
      if DirExists(ConfigDir) then
      begin
        DeleteFile(ConfigDir + '\config.json');
        RemoveDir(ConfigDir);
      end;

      LocalAppDir := ExpandConstant('{localappdata}\OpenScreenRec');
      if DirExists(LocalAppDir + '\logs') then
        DelTree(LocalAppDir + '\logs', True, True, True);
      if DirExists(LocalAppDir + '\edge-profile') then
        DelTree(LocalAppDir + '\edge-profile', True, True, True);
      RemoveDir(LocalAppDir);
    end;
  end;
end;
