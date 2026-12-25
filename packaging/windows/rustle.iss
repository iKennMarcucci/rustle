#if Ver != EncodeVer(6, 7, 1)
  #error Rustle's installer is made with Inno Setup 6.7.1
#endif
#pragma message "Inno Setup " + DecodeVer(Ver)

#ifdef TestCopy
  #define Name "Rustle Test"
  #define Id "io.github.ikennmarcucci.Rustle.Test"
#else
  #define Name "Rustle"
  #define Id "io.github.ikennmarcucci.Rustle"
#endif
#define Site "https://github.com/iKennMarcucci/rustle"
#define Verbs "Software\Classes\Directory"

[Setup]
AppId={#Id}
AppName={#Name}
AppVersion={#Version}
AppVerName={#Name} {#Version}
AppPublisher=Kenn Marcucci
AppPublisherURL={#Site}
AppSupportURL={#Site}/issues
AppUpdatesURL={#Site}/releases
AppMutex=Local\{#Id}
VersionInfoVersion={#Numbers}
VersionInfoTextVersion={#Version}
VersionInfoProductTextVersion={#Version}
PrivilegesRequired=lowest
MinVersion=10.0.26100
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
DefaultDirName={localappdata}\Programs\{#Name}
DisableDirPage=yes
DisableProgramGroupPage=yes
CloseApplications=no
RestartApplications=no
#ifndef TestCopy
ChangesEnvironment=yes
#endif
ShowLanguageDialog=no
WizardStyle=modern
SetupIconFile=rustle.ico
UninstallDisplayIcon={app}\rustle.exe
UninstallDisplayName={#Name}
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir={#Output}
OutputBaseFilename={#FileName}
#ifdef Signed
SignTool=rustle
SignedUninstaller=yes
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[CustomMessages]
english.AddToPath=Add Rustle to the PATH, to start it from any terminal
spanish.AddToPath=Añadir Rustle al PATH, para abrirlo desde cualquier terminal
english.OfferOpenIn=Add "Open in Rustle" to the menu of folders, under "Show more options"
spanish.OfferOpenIn=Añadir "Abrir en Rustle" al menú de las carpetas, en "Mostrar más opciones"
english.OpenIn=Open in Rustle
spanish.OpenIn=Abrir en Rustle
english.Downgrade={#Name} %1 is installed and this is the older version %2. The older one may not read what the newer one saved.%n%nInstall version %2 anyway?
spanish.Downgrade={#Name} %1 está instalado y esta es la versión %2, más antigua. La antigua puede no leer lo que guardó la nueva.%n%n¿Instalar la versión %2 de todos modos?
english.DeleteData=Do you also want to delete your {#Name} data?%n%nThis removes your session history, jobs and their runs, SSH hosts, saved passwords and secrets, aliases, settings, themes and logs. It cannot be undone.
spanish.DeleteData=¿Quieres borrar también tus datos de {#Name}?%n%nSe borran tu historial de sesiones, tus tareas y sus ejecuciones, tus hosts SSH, las contraseñas y los secretos guardados, tus alias, tus ajustes, tus temas y los registros. No se puede deshacer.
english.DataLeft=Not everything could be deleted:%n%n%1
spanish.DataLeft=No se ha podido borrar todo:%n%n%1

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked
#ifndef TestCopy
Name: "path"; Description: "{cm:AddToPath}"; Flags: unchecked
Name: "openin"; Description: "{cm:OfferOpenIn}"; Flags: unchecked
#endif

[Files]
Source: "{#Folder}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\rustle.exe"
Name: "{autodesktop}\{#Name}"; Filename: "{app}\rustle.exe"; Tasks: desktopicon

#ifndef TestCopy
[Registry]
Root: HKCU; Subkey: "{#Verbs}"; Tasks: openin; Flags: uninsdeletekeyifempty
Root: HKCU; Subkey: "{#Verbs}\shell"; Tasks: openin; Flags: uninsdeletekeyifempty
Root: HKCU; Subkey: "{#Verbs}\Background"; Tasks: openin; Flags: uninsdeletekeyifempty
Root: HKCU; Subkey: "{#Verbs}\Background\shell"; Tasks: openin; Flags: uninsdeletekeyifempty
Root: HKCU; Subkey: "{#Verbs}\shell\Rustle"; ValueType: string; ValueData: "{cm:OpenIn}"; Tasks: openin; Flags: uninsdeletekey
Root: HKCU; Subkey: "{#Verbs}\shell\Rustle"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\rustle.exe"; Tasks: openin
Root: HKCU; Subkey: "{#Verbs}\shell\Rustle\command"; ValueType: string; ValueData: """{app}\rustle.exe"" ""%V\."""; Tasks: openin
Root: HKCU; Subkey: "{#Verbs}\Background\shell\Rustle"; ValueType: string; ValueData: "{cm:OpenIn}"; Tasks: openin; Flags: uninsdeletekey
Root: HKCU; Subkey: "{#Verbs}\Background\shell\Rustle"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\rustle.exe"; Tasks: openin
Root: HKCU; Subkey: "{#Verbs}\Background\shell\Rustle\command"; ValueType: string; ValueData: """{app}\rustle.exe"" ""%V\."""; Tasks: openin
#endif

[Run]
Filename: "{app}\rustle.exe"; Description: "{cm:LaunchProgram,{#Name}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}\conpty"
Type: filesandordirs; Name: "{app}\.update"
Type: files; Name: "{app}\*.old"
#ifdef TestCopy
Type: dirifempty; Name: "{localappdata}\{#Name}\.config"
Type: dirifempty; Name: "{localappdata}\{#Name}"
#endif

[Code]
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#Id}_is1';
  PathNote = 'Rustle: PATH entry';
  EnvironmentKey = 'Environment';
  PathValue = 'Path';
  CurrentUser = $80000001;
  AnyTypeUnexpanded = $1000FFFF;
  NotFound = 2;
  Missing = 0;
  PlainText = 1;
  ExpandedText = 2;

var
  PreviousTasks, AddedPath: String;

function RegGetValueType(Key: LongWord; SubKey, Value: String; Flags: LongWord; var Kind: LongWord; Data, Size: LongWord): LongWord;
  external 'RegGetValueW@advapi32.dll stdcall';

function NextPart(var Rest: String; Separator: String): String;
var
  At: Integer;
begin
  At := Pos(Separator, Rest);
  if At = 0 then
    At := Length(Rest) + 1;
  Result := Copy(Rest, 1, At - 1);
  Delete(Rest, 1, At);
end;

function CompareParts(One, Other: String): Integer;
var
  Number, OtherNumber: Int64;
begin
  Number := StrToInt64Def(One, -1);
  OtherNumber := StrToInt64Def(Other, -1);
  if (Number < 0) and (OtherNumber < 0) then
    Result := CompareStr(One, Other)
  else if Number = OtherNumber then
    Result := 0
  else if (OtherNumber < 0) or ((Number >= 0) and (Number < OtherNumber)) then
    Result := -1
  else
    Result := 1;
end;

function CompareLists(One, Other: String): Integer;
var
  Part, OtherPart: String;
begin
  Result := 0;
  while (Result = 0) and ((One <> '') or (Other <> '')) do
    if One = '' then
      Result := -1
    else if Other = '' then
      Result := 1
    else begin
      Part := NextPart(One, '.');
      OtherPart := NextPart(Other, '.');
      Result := CompareParts(Part, OtherPart);
    end;
end;

function CompareVersions(One, Other: String): Integer;
var
  Numbers, OtherNumbers: String;
begin
  Numbers := NextPart(One, '-');
  OtherNumbers := NextPart(Other, '-');
  Result := CompareLists(Numbers, OtherNumbers);
  if (Result = 0) and ((One = '') <> (Other = '')) then
    Result := CompareLists(Other, One)
  else if Result = 0 then
    Result := CompareLists(One, Other);
end;

function ReadUserPath(var Path: String; var Kind: LongWord): Boolean;
var
  Status: LongWord;
begin
  Path := '';
  Kind := Missing;
  Status := RegGetValueType(CurrentUser, EnvironmentKey, PathValue, AnyTypeUnexpanded, Kind, 0, 0);
  if Status = NotFound then
    Result := True
  else
    Result := (Status = 0) and ((Kind = PlainText) or (Kind = ExpandedText))
      and RegQueryStringValue(HKEY_CURRENT_USER, EnvironmentKey, PathValue, Path);
end;

function WriteUserPath(Path: String; Kind: LongWord): Boolean;
begin
  if Kind = PlainText then
    Result := RegWriteStringValue(HKEY_CURRENT_USER, EnvironmentKey, PathValue, Path)
  else
    Result := RegWriteExpandStringValue(HKEY_CURRENT_USER, EnvironmentKey, PathValue, Path);
end;

function FindInPath(Path, Entry: String; var Start, Size: Integer): Boolean;
var
  Rest, Found: String;
  At: Integer;
begin
  Result := False;
  Rest := Path;
  At := 1;
  while At <= Length(Path) do begin
    Found := NextPart(Rest, ';');
    if CompareText(RemoveBackslashUnlessRoot(Found), Entry) = 0 then begin
      Result := True;
      Start := At;
      Size := Length(Found);
    end;
    At := At + Length(Found) + 1;
  end;
end;

function AddToPath(Entry: String): Boolean;
var
  Path: String;
  Kind: LongWord;
  Start, Size: Integer;
begin
  Result := False;
  if not ReadUserPath(Path, Kind) or FindInPath(Path, Entry, Start, Size) then
    Exit;
  if Kind = Missing then
    Path := Entry
  else if (Path = '') or (Path[Length(Path)] = ';') then
    Path := Path + Entry + ';'
  else
    Path := Path + ';' + Entry;
  Result := WriteUserPath(Path, Kind);
end;

procedure RemoveFromPath(Entry: String);
var
  Path: String;
  Kind: LongWord;
  Start, Size: Integer;
begin
  if not ReadUserPath(Path, Kind) or not FindInPath(Path, Entry, Start, Size) then
    Exit;
  if (Start = 1) and (Size = Length(Path)) then
    RegDeleteValue(HKEY_CURRENT_USER, EnvironmentKey, PathValue)
  else begin
    if Start + Size > Length(Path) then
      Start := Start - 1;
    Delete(Path, Start, Size + 1);
    WriteUserPath(Path, Kind);
  end;
end;

function InitializeSetup: Boolean;
var
  Installed: String;
begin
  Result := True;
  if RegQueryStringValue(HKEY_CURRENT_USER, UninstallKey, 'DisplayVersion', Installed)
    and (CompareVersions(Installed, '{#Version}') > 0) then
    Result := SuppressibleMsgBox(FmtMessage(CustomMessage('Downgrade'), [Installed, '{#Version}']),
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES;
end;

function Dropped(Task: String): Boolean;
begin
  Result := (Pos(',' + Task + ',', ',' + PreviousTasks + ',') > 0) and not WizardIsTaskSelected(Task);
end;

procedure SettlePath;
var
  Folder: String;
  Wanted: Boolean;
begin
  Folder := ExpandConstant('{app}');
  Wanted := WizardIsTaskSelected('path');
  if (AddedPath <> '') and (not Wanted or (CompareText(AddedPath, Folder) <> 0)) then begin
    RemoveFromPath(AddedPath);
    AddedPath := '';
  end;
  if Wanted and (AddedPath = '') and AddToPath(Folder) then
    AddedPath := Folder;
  if AddedPath <> '' then
    RegWriteStringValue(HKEY_CURRENT_USER, UninstallKey, PathNote, AddedPath);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then begin
    RegQueryStringValue(HKEY_CURRENT_USER, UninstallKey, 'Inno Setup: Selected Tasks', PreviousTasks);
    RegQueryStringValue(HKEY_CURRENT_USER, UninstallKey, PathNote, AddedPath);
  end else if CurStep = ssPostInstall then begin
    if Dropped('desktopicon') then
      DeleteFile(ExpandConstant('{autodesktop}\{#Name}.lnk'));
#ifndef TestCopy
    if Dropped('openin') then begin
      RegDeleteKeyIncludingSubkeys(HKEY_CURRENT_USER, '{#Verbs}\shell\Rustle');
      RegDeleteKeyIncludingSubkeys(HKEY_CURRENT_USER, '{#Verbs}\Background\shell\Rustle');
      RegDeleteKeyIfEmpty(HKEY_CURRENT_USER, '{#Verbs}\shell');
      RegDeleteKeyIfEmpty(HKEY_CURRENT_USER, '{#Verbs}\Background\shell');
      RegDeleteKeyIfEmpty(HKEY_CURRENT_USER, '{#Verbs}\Background');
      RegDeleteKeyIfEmpty(HKEY_CURRENT_USER, '{#Verbs}');
    end;
    SettlePath;
#endif
  end;
end;

procedure DeleteData;
var
  Status: Integer;
  Said: TExecOutput;
begin
  if not ExecAndCaptureOutput(ExpandConstant('{app}\rustle-helper.exe'), '--purge-all-data', '',
    SW_HIDE, ewWaitUntilTerminated, Status, Said) then
    MsgBox(FmtMessage(CustomMessage('DataLeft'), [SysErrorMessage(Status)]), mbError, MB_OK)
  else if Status <> 0 then
    MsgBox(FmtMessage(CustomMessage('DataLeft'), [StringJoin(#13#10, Said.StdOut)]), mbError, MB_OK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep <> usUninstall then
    Exit;
  if RegQueryStringValue(HKEY_CURRENT_USER, UninstallKey, PathNote, AddedPath) then
    RemoveFromPath(AddedPath);
  if not UninstallSilent
    and (MsgBox(CustomMessage('DeleteData'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES) then
    DeleteData;
end;
