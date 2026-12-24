; Built by tools/package.py. Installs for the current user only, so no administrator rights are needed.
[Setup]
AppId={{6A0E4C0B-5D0B-4A53-9C57-7C1B7F5A2D11}
AppName=Viewper Duper
AppVersion={#Version}
AppVerName=Viewper Duper {#Version}
AppPublisher=Infinidim Enterprises LLC
AppCopyright=Copyright 2026 Infinidim Enterprises LLC
DefaultDirName={localappdata}\Programs\Viewper Duper
DisableProgramGroupPage=yes
DisableDirPage=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
LicenseFile={#Source}\licences\LICENSE.txt
SetupIconFile=..\crates\app\assets\icon.ico
WizardSmallImageFile=..\crates\app\assets\icon.png
#ifdef Signed
SignTool=sign
SignedUninstaller=yes
#endif
UninstallDisplayIcon={app}\ViewperDuper.exe
OutputDir=..\dist
OutputBaseFilename=ViewperDuper-{#Version}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Tasks]
Name: desktop; Description: "Add an icon to the desktop"; Flags: unchecked
Name: types; Description: "Add Viewper Duper to the ""Open with"" list of pictures and videos"

[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Flags: recursesubdirs ignoreversion

[Icons]
Name: "{autoprograms}\Viewper Duper"; Filename: "{app}\ViewperDuper.exe"
Name: "{autodesktop}\Viewper Duper"; Filename: "{app}\ViewperDuper.exe"; Tasks: desktop

[Run]
Filename: "{app}\ViewperDuper.exe"; Parameters: "--register"; Tasks: types; Flags: runhidden
Filename: "{app}\ViewperDuper.exe"; Description: "Start Viewper Duper"; Flags: postinstall nowait skipifsilent

[UninstallRun]
Filename: "{app}\ViewperDuper.exe"; Parameters: "--unregister"; RunOnceId: "types"; Flags: runhidden

; Only the files the app itself makes. Folders go only when they are empty.
[UninstallDelete]
Type: files; Name: "{%TEMP}\ViewperDuper\thumbs.db*"
Type: files; Name: "{%TEMP}\ViewperDuper\in-use.lock"
Type: dirifempty; Name: "{%TEMP}\ViewperDuper"
Type: files; Name: "{userappdata}\ViewperDuper\settings.json"
Type: files; Name: "{userappdata}\ViewperDuper\place.json"
Type: dirifempty; Name: "{userappdata}\ViewperDuper"

; Microsoft's runtime is not in the package, because the GPL does not allow it. Nothing is downloaded: this only says what is missing.
[Code]
function RuntimeFound: Boolean;
var
  Names: TArrayOfString;
  Version: Int64;
  I: Integer;
begin
  Names := ['vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll'];
  Result := True;
  for I := 0 to GetArrayLength(Names) - 1 do
    if not GetPackedVersion(ExpandConstant('{sys}\') + Names[I], Version) or (ComparePackedVersion(Version, PackVersionComponents({#RuntimeMajor}, {#RuntimeMinor}, 0, 0)) < 0) then
      Result := False;
end;

function InitializeSetup: Boolean;
begin
  Result := RuntimeFound;
  if not Result then
    Result := SuppressibleTaskDialogMsgBox('Microsoft''s Visual C++ runtime is missing or too old',
      'Viewper Duper needs the Visual C++ runtime (x64), version {#RuntimeMajor}.{#RuntimeMinor} or newer. You can get it from Microsoft:' + #13#10#13#10 + '{#RuntimeLink}' + #13#10#13#10 + 'Install it first, then start this setup again.',
      mbError, MB_YESNO, ['Install Viewper Duper anyway', 'Close setup'], 0, IDNO) = IDYES;
end;
