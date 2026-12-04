; Charlotte, per-user installed build (Inno Setup 6.3+).
;
; Compile with an existing binary (no build step):
;   iscc /DMyAppVersion=0.1.0 ^
;        /DBinPath=target\release\charlotte.exe ^
;        /DModulesPath=modules ^
;        packaging\windows\charlotte.iss
;
; Relative /D values and the defaults below are resolved relative to this
; script's directory (packaging\windows), matching Inno Setup's rules for
; relative Source paths. Pass absolute paths when compiling from elsewhere.
; The default OutputDir is <repo>\dist\.
;
; Design:
;   * PrivilegesRequired=lowest: no elevation. Everything lands in the user's
;     own %LOCALAPPDATA%\Programs\Charlotte; the Start Menu entry, the autostart
;     value and the uninstall entry are all HKCU.
;   * PrivilegesRequiredOverridesAllowed=dialog offers an all-users install to
;     callers that explicitly ask for it. The default path stays per-user.
;   * Uninstall keeps %APPDATA%\charlotte and %LOCALAPPDATA%\charlotte unless
;     the user runs the uninstaller with /PURGE.

#define MyAppName "Charlotte"
#define MyAppExeName "charlotte.exe"

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif
#ifndef BinPath
  #define BinPath "..\..\target\release\charlotte.exe"
#endif
#ifndef ModulesPath
  #define ModulesPath "..\..\modules"
#endif
#ifndef OutDir
  #define OutDir "..\..\dist"
#endif

[Setup]
AppId={{7F3C1B2A-6C1E-4B7E-9A2D-5E0C4D8F1A23}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher=Charlotte
DefaultDirName={localappdata}\Programs\Charlotte
DefaultGroupName=Charlotte
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir={#OutDir}
OutputBaseFilename=Charlotte-{#MyAppVersion}-windows-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Uninstallable=yes
UninstallDisplayName={#MyAppName}
UninstallDisplayIcon={app}\{#MyAppExeName}
CloseApplications=yes
SetupLogging=yes

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked

[Files]
Source: "{#BinPath}"; DestDir: "{app}"; DestName: "{#MyAppExeName}"; Flags: ignoreversion
Source: "{#ModulesPath}\*"; DestDir: "{app}\modules"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\Uninstall {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Same value Charlotte itself writes through charlotte-platform's autostart
; support. The app's autostart toggle owns it after install; the uninstaller
; removes it again.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Charlotte"; ValueData: """{app}\{#MyAppExeName}"""; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "Launch {#MyAppName}"; Flags: nowait postinstall skipifsilent

[Code]
function PurgeRequested: Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), '/PURGE') = 0 then
      Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  { Config and data live outside {app} by design. Keep them by default. }
  if (CurUninstallStep = usPostUninstall) and PurgeRequested then
  begin
    DelTree(ExpandConstant('{userappdata}\charlotte'), True, True, True);
    DelTree(ExpandConstant('{localappdata}\charlotte'), True, True, True);
  end;
end;
