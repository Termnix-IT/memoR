; The memoR installer, built with Inno Setup 7 by scripts/make-installer.ps1, which first
; builds the distribution folder with make-dist.ps1 and passes its path and the version.
; See DESIGN.md "インストーラー" for what it does and why.

#if !defined(AppVersion) || !defined(Stage) || !defined(Images) || !defined(OutputDir)
  #error Build the installer with scripts/make-installer.ps1, which passes AppVersion, Stage, Images and OutputDir.
#endif
; memoR holds this mutex while it has a window (RUNNING_MUTEX in src/instance.rs).
#define RunningMutex "memoR.Running"

[Setup]
; Never change AppId: Windows tells installs of memoR apart from other programs by it, and
; a new version installs over the old one only when it matches.
; memoR reads it as well, to tell whether Setup put it there (UNINSTALL_KEY in src/update.rs).
AppId={{02482EF8-EDF4-45E5-A151-600EF5FE015C}
AppName=memoR
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}
; Installs for the current user only, so no administrator rights are asked for: under
; "lowest", {autopf} is the user's own Programs folder and {autoprograms} their Start menu.
PrivilegesRequired=lowest
DefaultDirName={autopf}\memoR
DisableProgramGroupPage=yes
SetupArchitecture=x64
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; memoR is dark whatever the Windows setting, and so is its installer, title bar included.
WizardStyle=modern dark includetitlebar
; memoR's icon in place of Inno Setup's own pictures, drawn by make-installer.ps1 for each
; display scale; Setup picks the one that fits. Both keep their transparency, so the icon sits
; on the wizard's own background: memoR's icon is dark, and a darker panel would hide it.
WizardImageFile={#Images}\wizard-*.png
WizardImageBackColor=none
WizardSmallImageFile={#Images}\small-*.png
WizardSmallImageBackColor=none
; A little wider than Inno Setup's 120%, so that the Japanese sentences break at better
; places.
WizardSizePercent=130,120
SetupIconFile=..\assets\app\memor.ico
UninstallDisplayIcon={app}\memor.exe
; Setup and Uninstall ask for memoR to be closed first, and never close it themselves: memoR
; closed from outside could lose text typed since the last save of its session. Setup checks
; again right before it installs (CurStepChanged below), since memoR may have been started
; while the wizard stood open. memor.exe is also kept out of Restart Manager, which the
; /CLOSEAPPLICATIONS command line option would turn on despite CloseApplications=no.
AppMutex={#RunningMutex}
CloseApplications=no
CloseApplicationsFilterExcludes=memor.exe
; Two Setups at once, one opened by hand and one by memoR, would write over each other.
SetupMutex=memoR.Setup
; Tells Explorer about the "Open with" entries below as soon as they change.
ChangesAssociations=yes
OutputDir={#OutputDir}
; memoR looks for this name among the files of a release (src/update.rs).
OutputBaseFilename=memoR-{#AppVersion}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes

[Languages]
Name: "japanese"; MessagesFile: "compiler:Languages\Japanese.isl"

[Files]
Source: "{#Stage}\memor.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\memoR"; Filename: "{app}\memor.exe"

[Registry]
; memoR as a choice in "Open with" for these extensions. Windows 10 and later leave choosing
; the default app to the user, so memoR never makes itself the default. Each value is an
; empty string, as other apps write it: "ValueType: none" would make the key but no value.
Root: HKCU; Subkey: "Software\Classes\memoR.Document"; ValueType: string; ValueName: ""; ValueData: "テキスト ドキュメント"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\memoR.Document\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\memor.exe"",0"
Root: HKCU; Subkey: "Software\Classes\memoR.Document\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\memor.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\.txt\OpenWithProgids"; ValueType: string; ValueName: "memoR.Document"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: string; ValueName: "memoR.Document"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: string; ValueName: "memoR.Document"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\.log\OpenWithProgids"; ValueType: string; ValueName: "memoR.Document"; ValueData: ""; Flags: uninsdeletevalue
; The name and command Windows shows when memoR is picked from "Choose another app", for
; any file, and the extensions it lists memoR under.
Root: HKCU; Subkey: "Software\Classes\Applications\memor.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "memoR"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Applications\memor.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\memor.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\Applications\memor.exe\SupportedTypes"; ValueType: string; ValueName: ".txt"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\Applications\memor.exe\SupportedTypes"; ValueType: string; ValueName: ".md"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\Applications\memor.exe\SupportedTypes"; ValueType: string; ValueName: ".markdown"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\Applications\memor.exe\SupportedTypes"; ValueType: string; ValueName: ".log"; ValueData: ""
; "memor" in the Run dialog (Win+R) starts memoR.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\memor.exe"; ValueType: string; ValueName: ""; ValueData: "{app}\memor.exe"; Flags: uninsdeletekey

[Run]
Filename: "{app}\memor.exe"; Description: "{cm:LaunchProgram,memoR}"; Flags: nowait postinstall skipifsilent

; Uninstall leaves %APPDATA%\memoR (config.toml) and %LOCALAPPDATA%\memoR (the session,
; which may hold unsaved text) in place: they are the user's, and memoR may be installed
; again.

[Code]
procedure CurStepChanged(CurStep: TSetupStep);
begin
  // Asks as Setup does when it starts, with the same message: OK checks again, Cancel ends
  // Setup before anything is installed.
  if CurStep = ssInstall then
    while CheckForMutexes('{#RunningMutex}') do
      if MsgBox(FmtMessage(SetupMessage(msgSetupAppRunningError), ['memoR']), mbError, MB_OKCANCEL) = IDCANCEL then
        Abort;
end;

// memoR updates itself by closing and running this with /SILENT and /STARTMEMOR=1. Whether
// or not it went well, the user gets memoR back: the new one, or the one still there.
procedure DeinitializeSetup;
var
  ResultCode: Integer;
begin
  if ExpandConstant('{param:STARTMEMOR|0}') = '1' then
    try
      Exec(ExpandConstant('{app}\memor.exe'), '', '', SW_SHOWNORMAL, ewNoWait, ResultCode);
    except
      // Setup ended before it knew the folder, as when another memoR is running.
    end;
end;
