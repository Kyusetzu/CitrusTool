; Windows installer for CitrusTool, built with Inno Setup by the release workflow.
; Defines passed by the workflow: AppVersion, SourceDir (the packaged folder), OutputDir, IconFile.

#define AppName "CitrusTool"

[Setup]
AppId={{6E0C3B8E-6A54-4F6B-9C1D-3C7F2D9A4B10}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Kyusetzu
AppPublisherURL=https://github.com/Kyusetzu/CitrusTool
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile={#SourceDir}\LICENSE-MIT
OutputDir={#OutputDir}
OutputBaseFilename=CitrusTool-{#AppVersion}-setup-x64
SetupIconFile={#IconFile}
UninstallDisplayIcon={app}\citrustool.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ChangesEnvironment=yes

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked
Name: "addtopath"; Description: "Add the command line tool (citrustool) to PATH"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: recursesubdirs ignoreversion
Source: "{#IconFile}"; DestDir: "{app}"; DestName: "citrustool.ico"; Flags: ignoreversion

[InstallDelete]
; where 0.0.1 had its guides
Type: files; Name: "{app}\install.md"
Type: files; Name: "{app}\keys.md"
Type: files; Name: "{app}\formats.md"
Type: files; Name: "{app}\gm9\CitrusToolDump.lua"
Type: dirifempty; Name: "{app}\gm9"

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\citrustool-gui.exe"; IconFilename: "{app}\citrustool.ico"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\citrustool-gui.exe"; IconFilename: "{app}\citrustool.ico"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "{code:EnvKey}"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: addtopath; Check: NeedsAddPath(ExpandConstant('{app}'))

[Run]
Filename: "{app}\citrustool-gui.exe"; Description: "Start CitrusTool"; Flags: nowait postinstall skipifsilent

[Code]
function EnvKey(Param: String): String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

function NeedsAddPath(Dir: String): Boolean;
var
  Paths: String;
  Root: Integer;
begin
  if IsAdminInstallMode then Root := HKEY_LOCAL_MACHINE else Root := HKEY_CURRENT_USER;
  if not RegQueryStringValue(Root, EnvKey(''), 'Path', Paths) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Paths) + ';') = 0;
end;

procedure RemoveFromPath(Dir: String);
var
  Paths: String;
  Root, P: Integer;
begin
  if IsAdminInstallMode then Root := HKEY_LOCAL_MACHINE else Root := HKEY_CURRENT_USER;
  if not RegQueryStringValue(Root, EnvKey(''), 'Path', Paths) then exit;
  { the whole entry only: another folder may begin with the same name }
  Paths := ';' + Paths + ';';
  P := Pos(';' + Uppercase(Dir) + ';', Uppercase(Paths));
  if P = 0 then exit;
  Delete(Paths, P, Length(Dir) + 1);
  if Length(Paths) > 2 then
    Paths := Copy(Paths, 2, Length(Paths) - 2)
  else
    Paths := '';
  RegWriteExpandStringValue(Root, EnvKey(''), 'Path', Paths);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveFromPath(ExpandConstant('{app}'));
end;
