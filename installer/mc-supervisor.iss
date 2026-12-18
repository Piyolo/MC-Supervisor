; MC-Supervisor - Windows installer (Inno Setup 7, https://jrsoftware.org/isinfo.php)
;
; Build the release binaries first, then compile this script:
;
;   cargo build --release
;   iscc installer\mc-supervisor.iss
;
; The free edition is fully local and offline. This installer:
;   * bundles mc-supervisor-gui.exe, mc-supervisor.exe and assets\logo.svg
;     plus the app icon into {autopf}\MC-Supervisor;
;   * adds a Workspace Root wizard page (default %USERPROFILE%\MC-Supervisor).
;     The workspace is self-contained: whatever location the user picks, the
;     wizard nests it under a 'MC-Supervisor' folder (a pick that already ends
;     in 'MC-Supervisor' is used as-is), so servers, runtimes, cache, tools,
;     backups and state all live in one deletable folder;
;   * seeds the per-user config in %APPDATA%\MC-Supervisor - workspaces.toml
;     (pinned to the chosen root) plus a starter supervisor.toml. No server
;     folder is pre-created: supervisor.toml starts with an empty server_dir
;     and the GUI's Projects Hub (Create Server / Import Existing Folder)
;     picks the real one.
;
; %APPDATA% is deliberate: the binaries live in Program Files, but the GUI
; rewrites workspaces.toml / app_settings.toml / workspace.json as you use
; the app (it never rewrites supervisor.toml), so the config home must stay
; writable. The runtime searches the current directory, the executable's
; directory and its parents first, and falls back to
; %APPDATA%\MC-Supervisor\supervisor.toml - which is what find_config_in in
; src/config.rs does.
;
; Uninstall leaves %APPDATA%\MC-Supervisor and the workspace root untouched:
; both are user data (server folders, worlds, backups).

#define AppName "MC-Supervisor"
#define AppVersion "1.1.0-beta"
#define ExeDir "..\target\release"
#define AppIco "..\assets\mc-supervisor.ico"

[Setup]
AppId={{7B2E5F41-9C4D-4E8A-B1A6-3D5C9E2F7A04}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppName}
VersionInfoVersion=1.1.0.0
VersionInfoCompany=MC - Supervisor
VersionInfoDescription=MC - Supervisor Setup
VersionInfoProductName=MC - Supervisor
VersionInfoProductVersion=1.1.0.0
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
OutputBaseFilename=MC-Supervisor-v{#AppVersion}-setup
OutputDir=Output
SetupIconFile={#AppIco}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; The compiled exe carries no embedded icon resource, so the Installed Apps
; entry points straight at the shipped .ico (file name stays mc-supervisor.ico).
UninstallDisplayIcon={app}\assets\mc-supervisor.ico

[Files]
Source: "{#ExeDir}\mc-supervisor-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#ExeDir}\mc-supervisor.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\logo.svg"; DestDir: "{app}\assets"; Flags: ignoreversion
Source: "{#AppIco}"; DestDir: "{app}\assets"; Flags: ignoreversion

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\mc-supervisor-gui.exe"; IconFilename: "{app}\assets\mc-supervisor.ico"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\mc-supervisor-gui.exe"; IconFilename: "{app}\assets\mc-supervisor.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\mc-supervisor-gui.exe"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[Code]
var
  WorkspacePage: TInputDirWizardPage;

{ TOML basic strings escape a backslash as two. }
function TomlEscape(const S: String): String;
begin
  Result := S;
  StringChangeEx(Result, '\', '\\', True);
end;

procedure InitializeWizard;
begin
  WorkspacePage := CreateInputDirPage(wpSelectDir,
    'Workspace Root',
    'Where should MC-Supervisor keep its servers and backups?',
    'All workspace folders (servers, runtimes, cache, tools, backups, ' +
    'state) will be kept inside a self-contained ''MC-Supervisor'' folder ' +
    'at this location. The free edition allows 1 active server with 1-4 ' +
    'GB of memory.',
    False, '');
  WorkspacePage.Add('Workspace root:');
  WorkspacePage.Values[0] := AddBackslash(GetEnv('USERPROFILE')) + '{#AppName}';
end;

function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo,
  MemoTypeInfo, MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
begin
  Result := MemoDirInfo + NewLine + NewLine +
    'Workspace root:' + Space + WorkspacePage.Values[0] + NewLine + NewLine +
    MemoTasksInfo;
end;

{ The workspace root owns workspace.json and every server folder, so it must
  be writable - refuse a root the GUI could not use (e.g. Program Files).
  The workspace is self-contained: a pick that does not already end in
  'MC-Supervisor' gets \MC-Supervisor appended, so the wizard never scatters
  workspace folders through an arbitrary parent. }
function NextButtonClick(CurPageID: Integer): Boolean;
var
  Root, Probe: String;
begin
  Result := True;
  if CurPageID = WorkspacePage.ID then begin
    Root := Trim(WorkspacePage.Values[0]);
    if Root = '' then begin
      MsgBox('Choose a folder for the workspace root.', mbError, MB_OK);
      Result := False;
      exit;
    end;
    { The workspace is self-contained: a pick that does not already end in
      'MC-Supervisor' gets \MC-Supervisor appended, so the wizard never
      scatters workspace folders through an arbitrary parent. }
    while (Length(Root) > 3) and (Root[Length(Root)] = '\') do
      Delete(Root, Length(Root), 1);
    if not SameText(ExtractFileName(Root), '{#AppName}') then
      Root := AddBackslash(Root) + '{#AppName}';
    ForceDirectories(Root);
    Probe := AddBackslash(Root) + 'mc-supervisor-write-test.tmp';
    if not SaveStringToFile(Probe, 'x', False) then begin
      MsgBox('The workspace root is not writable:' + #13#10 + Root + #13#10 +
        'Pick a folder in your user profile instead.', mbError, MB_OK);
      Result := False;
      exit;
    end;
    DeleteFile(Probe);
    WorkspacePage.Values[0] := Root;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ConfigDir: String;
  Workspaces, SupervisorToml: array of string;
begin
  if CurStep <> ssPostInstall then
    exit;

  ConfigDir := ExpandConstant('{userappdata}\{#AppName}');
  ForceDirectories(ConfigDir);

  { workspaces.toml - the GUI owns this file after install. }
  SetArrayLength(Workspaces, 6);
  Workspaces[0] := 'active = "Default"';
  Workspaces[1] := 'auto_link_done = false';
  Workspaces[2] := '';
  Workspaces[3] := '[[workspaces]]';
  Workspaces[4] := 'name = "Default"';
  Workspaces[5] := 'path = "' + TomlEscape(WorkspacePage.Values[0]) + '"';
  if not SaveStringsToUTF8File(ConfigDir + '\workspaces.toml', Workspaces, False) then
    MsgBox('Could not write ' + ConfigDir + '\workspaces.toml.', mbError, MB_OK);

  { supervisor.toml - the engine refuses to start without one, and the GUI
    never rewrites it, so the installer seeds it once. No starter server is
    created on disk: server_dir stays empty until the user picks a real one. }
  SetArrayLength(SupervisorToml, 10);
  SupervisorToml[0] := '# MC-Supervisor engine configuration (free edition, local only).';
  SupervisorToml[1] := '#';
  SupervisorToml[2] := '# The GUI never rewrites this file; it only seeds the engine';
  SupervisorToml[3] := '# defaults. Your server choice is remembered in app_settings.toml';
  SupervisorToml[4] := '# and the workspace (workspaces.toml + workspace.json).';
  SupervisorToml[5] := '';
  SupervisorToml[6] := '# No server selected yet: use Create Server / Import Existing';
  SupervisorToml[7] := '# Folder in the Projects Hub.';
  SupervisorToml[8] := 'server_dir = ""';
  SupervisorToml[9] := 'jar_name = "server.jar"';
  if not SaveStringsToUTF8File(ConfigDir + '\supervisor.toml', SupervisorToml, False) then
    MsgBox('Could not write ' + ConfigDir + '\supervisor.toml.', mbError, MB_OK);
end;
