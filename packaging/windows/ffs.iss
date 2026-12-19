; iscc /DVersion=1.0.0 packaging\windows\ffs.iss
#define AppId "debarjunthakur.ffs"

[Setup]
AppId={{6B1B0E0B-7C53-4C0E-9C0E-2F6C5A0F1D7A}
AppName=ffs
AppVersion={#Version}
AppPublisher=debarjunthakur
AppPublisherURL=https://github.com/debarjunthakur/ffs
DefaultDirName={autopf}\ffs
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
DisableDirPage=auto
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ChangesEnvironment=yes
LicenseFile=LICENSE
SetupIconFile=public\ffs.ico
UninstallDisplayIcon={app}\ffs.exe
SolidCompression=yes
WizardStyle=modern
SourceDir=..\..
OutputDir=dist
OutputBaseFilename=ffs-{#Version}-windows-x64-setup

[Files]
Source: "target\release\ffs.exe"; DestDir: "{app}"; BeforeInstall: StopFfs
Source: "target\release\ffs-cli.exe"; DestDir: "{app}"; DestName: "ffs.com"
Source: "public\ffs-256.png"; DestDir: "{app}"; DestName: "ffs.png"

[Icons]
Name: "{autoprograms}\ffs"; Filename: "{app}\ffs.exe"; AppUserModelID: "{#AppId}"

[Registry]
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\{#AppId}"; ValueType: string; ValueName: "DisplayName"; ValueData: "ffs"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\{#AppId}"; ValueType: string; ValueName: "IconUri"; ValueData: "{app}\ffs.png"
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{code:PathWith|{app}}"
#define Menu(str Place) \
  'Root: HKCU; Subkey: "Software\Classes\' + Place + '\shell\ffs"; ValueType: string; ValueData: "Open in ffs"; Flags: uninsdeletekey' + NewLine + \
  'Root: HKCU; Subkey: "Software\Classes\' + Place + '\shell\ffs"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\ffs.exe"' + NewLine + \
  'Root: HKCU; Subkey: "Software\Classes\' + Place + '\shell\ffs\command"; ValueType: string; ValueData: """{app}\ffs.exe"" ""%V\."""'
#emit Menu("Directory")
#emit Menu("Directory\Background")
#emit Menu("Drive")

[Run]
Filename: "{app}\ffs.exe"; Description: "Open ffs"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\ffs.exe"; Parameters: "default-terminal off"; RunOnceId: "default"; Flags: runhidden
Filename: "{app}\ffs.exe"; Parameters: "quit"; RunOnceId: "quit"; Flags: runhidden

[Code]
procedure StopFfs;
var
  Code: Integer;
begin
  if FileExists(ExpandConstant('{app}\ffs.exe')) then
  begin
    Exec(ExpandConstant('{app}\ffs.exe'), 'quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
    Sleep(1000);
  end;
end;

function UserPath: String;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Result) then
    Result := '';
end;

function PathWith(Dir: String): String;
begin
  Result := UserPath;
  if Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Result) + ';') > 0 then
    exit;
  if (Result <> '') and (Result[Length(Result)] <> ';') then
    Result := Result + ';';
  Result := Result + Dir;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Path, Dir: String;
  At: Integer;
begin
  if Step <> usPostUninstall then
    exit;
  Path := ';' + UserPath + ';';
  Dir := ';' + ExpandConstant('{app}') + ';';
  At := Pos(Uppercase(Dir), Uppercase(Path));
  if At = 0 then
    exit;
  Delete(Path, At, Length(Dir) - 1);
  Path := Copy(Path, 2, Length(Path) - 2);
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path);
end;
