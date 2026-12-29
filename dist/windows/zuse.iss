; Per-user installation; removing the app never removes user profiles.
[Setup]
AppId={{9F205C0E-713D-4D26-8F91-835151E78F9A}
AppName=Zuse
AppVersion={#ReleaseVersion}
VersionInfoVersion={#NumericVersion}
AppPublisher=OpcodeHQ
AppPublisherURL=https://github.com/opcodehq/zuse
DefaultDirName={localappdata}\Programs\Zuse
DefaultGroupName=Zuse
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=zuse-{#ReleaseVersion}-windows-x86_64-setup
SetupIconFile={#IconFile}
UninstallDisplayIcon={app}\zuse.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Zuse"; Filename: "{app}\zuse.exe"; Parameters: "app"
Name: "{autodesktop}\Zuse"; Filename: "{app}\zuse.exe"; Parameters: "app"; Tasks: desktopicon

[Tasks]
Name: desktopicon; Description: "Create a desktop shortcut"; Flags: unchecked

[Registry]
Root: HKCU; Subkey: "Software\Classes\zuse"; ValueType: string; ValueData: "URL:Zuse Protocol"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\zuse"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\zuse\shell\open\command"; ValueType: string; ValueData: """{app}\zuse.exe"" app ""%1"""

[UninstallRun]
Filename: "{app}\zuse.exe"; Parameters: "daemon uninstall-own"; RunOnceId: "BackgroundService"; Flags: runhidden

[Code]
var
  ServiceWasRunning: Boolean;
  Reopen: String;

function OpenProcess(Access: DWORD; Inherit: BOOL; Id: DWORD): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Milliseconds: DWORD): DWORD;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

// Zuse updates itself with /WaitFor=PID, its own process, and /Relaunch=PATH
// to open it again (crates/update/src/windows.rs).
function UpdatingApp: Integer;
begin
  Result := StrToIntDef(ExpandConstant('{param:WaitFor|0}'), 0);
end;

function InitializeSetup: Boolean;
var
  App: THandle;
begin
  Result := True;
  if UpdatingApp <> 0 then begin
    App := OpenProcess($00100000 { SYNCHRONIZE }, False, UpdatingApp);
    if App <> 0 then begin
      Result := WaitForSingleObject(App, 60000) = 0;
      CloseHandle(App);
    end;
  end;
  if Result then
    Reopen := ExpandConstant('{param:Relaunch}');
end;

// Windows doesn't let anyone write to a program that runs.
function StaysInUse(const Path: String): Boolean;
var
  Attempt: Integer;
begin
  Result := FileExists(Path);
  for Attempt := 1 to 20 do
    if Result then
      try
        TFileStream.Create(Path, fmOpenReadWrite or fmShareDenyNone).Free;
        Result := False;
      except
        Sleep(500);
      end;
end;

function RunZuse(const Parameters: String): Boolean;
var
  ExitCode: Integer;
begin
  Result := Exec(ExpandConstant('{app}\zuse.exe'), Parameters, '', SW_HIDE, ewWaitUntilTerminated, ExitCode)
    and (ExitCode = 0);
end;

// `zuse daemon` keeps zuse.exe in use, so stop it for the update.
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  if FileExists(ExpandConstant('{localappdata}\Zuse\service\service.json')) then
    ServiceWasRunning := RunZuse('daemon stop');
  // Nobody sees an update of this kind, so it must not close other programs.
  if (UpdatingApp <> 0) and StaysInUse(ExpandConstant('{app}\zuse.exe')) then
    Result := 'Zuse is still running.'
  else
    Result := '';
end;

// Also after a cancelled or failed update.
procedure DeinitializeSetup;
var
  ExitCode: Integer;
begin
  if ServiceWasRunning then
    RunZuse('daemon start');
  if Reopen <> '' then
    Exec(Reopen, 'app', ExtractFileDir(Reopen), SW_SHOWNORMAL, ewNoWait, ExitCode);
end;
