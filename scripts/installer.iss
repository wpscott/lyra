; Lyra OBS Plugin installer (Inno Setup 7).
;
; Build through scripts\build-installer.ps1, which supplies Version and the
; staged payload in dist\. The same executable carries both plugin layouts:
;   OBS 33 and later   plugins\lyra_obs\ with data beside the module
;   OBS 30 to 32       obs-plugins\64bit\lyra_obs.dll and data\obs-plugins\lyra_obs
;
; An installed OBS 33 keeps third-party plugins in
; %ProgramData%\obs-studio\plugins; a portable OBS 33 keeps them in its own
; folder. Installed OBS 30 to 32 live under %ProgramFiles%\obs-studio and keep
; the DLL in obs-plugins\64bit and data in data\obs-plugins\lyra_obs there;
; a portable copy keeps both under its own folder. The wizard asks for the OBS
; folder, reads the version from bin\64bit\obs64.exe, and copies only the
; matching layout.
;
; {app} is the plugin's own data folder. Inno places its uninstaller there and
; removes the files it installed, while leaving files the user added in place.
;
; Test builds use ISCC defines: InstallerTests exposes /TESTMAJOR=,
; /TESTINSTALLED=1 and /TESTPLUGINDIR=; NoRegistry still creates the uninstaller
; without writing an uninstall registry key, and NoUninstaller omits it.
#ifndef Version
  #error Version must be supplied by build-installer.ps1
#endif
#ifndef Privileges
  #define Privileges "admin"
#endif

[Setup]
AppId={{DFCCF3C2-B257-451D-8832-8EF76135B821}
AppName=Lyra OBS Plugin
AppVersion={#Version}
AppVerName=Lyra OBS Plugin {#Version}
AppPublisher=Lyra
VersionInfoDescription=Lyra OBS Plugin installer
VersionInfoVersion={#Version}.0
VersionInfoProductVersion={#Version}.0
VersionInfoCompany=Lyra
VersionInfoProductName=Lyra OBS Plugin
DefaultDirName={code:GetInstallDir}
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
AllowNoIcons=yes
UninstallDisplayName=Lyra OBS Plugin
PrivilegesRequired={#Privileges}
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\dist
OutputBaseFilename=Lyra-OBS-Setup-{#Version}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern dynamic
CloseApplications=no
SetupLogging=yes
#ifdef NoUninstaller
Uninstallable=no
#endif
#ifdef NoRegistry
CreateUninstallRegKey=no
UpdateUninstallLogAppName=no
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[CustomMessages]
english.SelectCaption=Select OBS Studio
english.SelectDescription=Which OBS Studio folder should the plugin be installed for?
english.SelectSubCaption=Select the OBS Studio folder that contains bin\64bit\obs64.exe. An installed copy is found automatically; browse to choose a portable copy or another installation. The installer reads the OBS version and uses the layout that version loads.
english.FolderLabel=OBS Studio folder:
english.ErrorSelectFolder=Select the OBS Studio folder.
english.ErrorFolderMissing=The OBS Studio folder does not exist: %1
english.ErrorNotObs=This is not a 64-bit OBS Studio folder. Select the folder that contains bin\64bit\obs64.exe: %1
english.ErrorNoVersion=Cannot read the OBS Studio version from: %1
english.ErrorTooOld=Lyra needs OBS Studio 30 or later. This OBS is version %1.
english.ErrorObsRunning=OBS Studio is running. Close OBS Studio, then click Retry to install the plugin.
english.ErrorObsRunningUninstall=OBS Studio is running. Close it before uninstalling the Lyra OBS Plugin.

chinesesimplified.SelectCaption=选择 OBS Studio
chinesesimplified.SelectDescription=要将插件安装到哪个 OBS Studio 文件夹？
chinesesimplified.SelectSubCaption=请选择包含 bin\64bit\obs64.exe 的 OBS Studio 文件夹。安装版会自动检测；便携版或其他安装位置请浏览选择。安装程序会读取 OBS 版本，并采用该版本加载的目录布局。
chinesesimplified.FolderLabel=OBS Studio 文件夹：
chinesesimplified.ErrorSelectFolder=请选择 OBS Studio 文件夹。
chinesesimplified.ErrorFolderMissing=OBS Studio 文件夹不存在：%1
chinesesimplified.ErrorNotObs=这不是 64 位 OBS Studio 文件夹。请选择包含 bin\64bit\obs64.exe 的文件夹：%1
chinesesimplified.ErrorNoVersion=无法从以下文件读取 OBS Studio 版本：%1
chinesesimplified.ErrorTooOld=Lyra 需要 OBS Studio 30 或更高版本。此 OBS 的版本为 %1。
chinesesimplified.ErrorObsRunning=OBS Studio 正在运行。请关闭 OBS Studio，然后单击“重试”安装插件。
chinesesimplified.ErrorObsRunningUninstall=OBS Studio 正在运行。请关闭后再卸载 Lyra OBS Plugin。

[Files]
; OBS 33 and later: everything lives beside lyra_obs.dll.
Source: "..\dist\lyra-obs-{#Version}-obs33\plugins\lyra_obs\lyra_obs.dll"; DestDir: "{app}"; Check: IsModernLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs33\plugins\lyra_obs\data\locale\*.ini"; DestDir: "{app}\data\locale"; Check: IsModernLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs33\plugins\lyra_obs\data\styles\*"; DestDir: "{app}\data\styles"; Check: IsModernLayout; Flags: ignoreversion recursesubdirs createallsubdirs

; OBS 30 through 32: the module sits in obs-plugins\64bit and reads its data
; from data\obs-plugins\lyra_obs. {app} is that data folder.
Source: "..\dist\lyra-obs-{#Version}-obs32\obs-plugins\64bit\lyra_obs.dll"; DestDir: "{code:GetLegacyDllDir}"; Check: IsLegacyLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs32\data\obs-plugins\lyra_obs\locale\*.ini"; DestDir: "{app}\locale"; Check: IsLegacyLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs32\data\obs-plugins\lyra_obs\styles\*"; DestDir: "{app}\styles"; Check: IsLegacyLayout; Flags: ignoreversion recursesubdirs createallsubdirs

; Documents and licences belong to the plugin's folder, not to the OBS root.
Source: "..\dist\lyra-obs-{#Version}-obs33\README.md"; DestDir: "{app}\docs"; Check: IsModernLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs33\README.zh-CN.md"; DestDir: "{app}\docs"; Check: IsModernLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs33\CHANGELOG.md"; DestDir: "{app}\docs"; Check: IsModernLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs33\LICENSE-MIT"; DestDir: "{app}\docs"; Check: IsModernLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs33\LICENSE-APACHE"; DestDir: "{app}\docs"; Check: IsModernLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs33\THIRD-PARTY-NOTICES.md"; DestDir: "{app}\docs"; Check: IsModernLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs33\licenses\*"; DestDir: "{app}\docs\licenses"; Check: IsModernLayout; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\dist\lyra-obs-{#Version}-obs32\README.md"; DestDir: "{app}\docs"; Check: IsLegacyLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs32\README.zh-CN.md"; DestDir: "{app}\docs"; Check: IsLegacyLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs32\CHANGELOG.md"; DestDir: "{app}\docs"; Check: IsLegacyLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs32\LICENSE-MIT"; DestDir: "{app}\docs"; Check: IsLegacyLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs32\LICENSE-APACHE"; DestDir: "{app}\docs"; Check: IsLegacyLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs32\THIRD-PARTY-NOTICES.md"; DestDir: "{app}\docs"; Check: IsLegacyLayout; Flags: ignoreversion
Source: "..\dist\lyra-obs-{#Version}-obs32\licenses\*"; DestDir: "{app}\docs\licenses"; Check: IsLegacyLayout; Flags: ignoreversion recursesubdirs createallsubdirs

[Code]
var
  ObsPage: TInputDirWizardPage;
  DetectedRoot, Selection, InitialSelection: String;
  ObsRoot, ObsVersion, PluginDir, LegacyDllDir, TargetError: String;
  ObsMajor: Integer;
  ModernLayout, LegacyLayout, InstalledObs, Configured: Boolean;

// A /Name=Value argument. Used for /OBSROOT= (portable or unattended use) and
// by the compile-time InstallerTests build to simulate OBS versions.
function GetParamValue(const Name: String): String;
var
  I: Integer;
  S, Prefix: String;
begin
  Result := '';
  Prefix := '/' + Name + '=';
  for I := 1 to ParamCount do
  begin
    S := ParamStr(I);
    if CompareText(Copy(S, 1, Length(Prefix)), Prefix) = 0 then
    begin
      Result := Copy(S, Length(Prefix) + 1, Length(S) - Length(Prefix));
      Exit;
    end;
  end;
end;

function Unquote(const S: String): String;
begin
  Result := Trim(S);
  if (Length(Result) >= 2) and (Result[1] = '"') and (Result[Length(Result)] = '"') then
    Result := Copy(Result, 2, Length(Result) - 2);
end;

function NormalizeDir(const S: String): String;
var
  R: String;
begin
  R := Unquote(S);
  while (Length(R) > 3) and ((R[Length(R)] = '\') or (R[Length(R)] = '/')) do
    Delete(R, Length(R), 1);
  Result := R;
end;

function UsableObsRoot(const P: String): Boolean;
begin
  Result := (P <> '') and FileExists(NormalizeDir(P) + '\bin\64bit\obs64.exe');
end;

// Where an installed OBS keeps its own root. OBS writes this key and its
// uninstaller writes the usual Windows uninstall entry.
function DetectInstalledObs: String;
var
  V, Exe: String;
begin
  Result := '';
  if RegQueryStringValue(HKEY_LOCAL_MACHINE, 'SOFTWARE\OBS Studio', '', V) and UsableObsRoot(V) then
    Result := NormalizeDir(V)
  else if RegQueryStringValue(HKEY_CURRENT_USER, 'SOFTWARE\OBS Studio', '', V) and UsableObsRoot(V) then
    Result := NormalizeDir(V)
  else if RegQueryStringValue(HKEY_LOCAL_MACHINE, 'SOFTWARE\WOW6432Node\OBS Studio', '', V) and UsableObsRoot(V) then
    Result := NormalizeDir(V)
  else if RegQueryStringValue(HKEY_LOCAL_MACHINE, 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\OBS Studio', 'DisplayIcon', V) then
  begin
    Exe := Unquote(Copy(V, 1, Pos(',', V + ',') - 1));
    if FileExists(Exe) and (CompareText(ExtractFileName(Exe), 'obs64.exe') = 0) then
      Result := NormalizeDir(ExtractFileDir(ExtractFileDir(ExtractFileDir(Exe))));
  end;
  if Result = '' then
  begin
    V := ExpandConstant('{pf}\obs-studio');
    if UsableObsRoot(V) then Result := NormalizeDir(V);
  end;
end;

// Read the folder the user chose, choose the layout its OBS version reads,
// and work out the plugin's own folder.
function ConfigureObs(const Folder: String): Boolean;
var
  CleanRoot, Exe: String;
  P, Minor, Revision, Build: Word;
#ifdef InstallerTests
  TestValue: String;
#endif
begin
  Result := False;
  TargetError := '';
  Configured := False;
  ModernLayout := False;
  LegacyLayout := False;
  CleanRoot := NormalizeDir(Folder);
  if CleanRoot = '' then
  begin
    TargetError := CustomMessage('ErrorSelectFolder');
    Exit;
  end;
  if not DirExists(CleanRoot) then
  begin
    TargetError := FmtMessage(CustomMessage('ErrorFolderMissing'), [CleanRoot]);
    Exit;
  end;
  Exe := CleanRoot + '\bin\64bit\obs64.exe';
  if not FileExists(Exe) then
  begin
    TargetError := FmtMessage(CustomMessage('ErrorNotObs'), [CleanRoot]);
    Exit;
  end;
  if not GetVersionComponents(Exe, P, Minor, Revision, Build) then
  begin
    TargetError := FmtMessage(CustomMessage('ErrorNoVersion'), [Exe]);
    Exit;
  end;
  ObsVersion := IntToStr(P) + '.' + IntToStr(Minor) + '.' + IntToStr(Revision);
  ObsMajor := P;
#ifdef InstallerTests
  TestValue := GetParamValue('TESTMAJOR');
  if TestValue <> '' then
  begin
    ObsMajor := StrToIntDef(TestValue, 0);
    ObsVersion := TestValue + '.0.0 (test)';
  end;
#endif
  if ObsMajor < 30 then
  begin
    TargetError := FmtMessage(CustomMessage('ErrorTooOld'), [ObsVersion]);
    Exit;
  end;

  ObsRoot := CleanRoot;
  InstalledObs := ((DetectedRoot <> '') and (CompareText(ObsRoot, DetectedRoot) = 0)) or FileExists(ObsRoot + '\uninstall.exe');
#ifdef InstallerTests
  if GetParamValue('TESTINSTALLED') = '1' then InstalledObs := True;
#endif

  if ObsMajor >= 33 then
  begin
    ModernLayout := True;
    LegacyDllDir := '';
    if InstalledObs then
      PluginDir := ExpandConstant('{commonappdata}\obs-studio\plugins\lyra_obs')
    else
      PluginDir := ObsRoot + '\plugins\lyra_obs';
  end
  else
  begin
    LegacyLayout := True;
    PluginDir := ObsRoot + '\data\obs-plugins\lyra_obs';
    LegacyDllDir := ObsRoot + '\obs-plugins\64bit';
  end;
#ifdef InstallerTests
  if InstalledObs and (GetParamValue('TESTPLUGINDIR') <> '') then
    PluginDir := NormalizeDir(GetParamValue('TESTPLUGINDIR'));
#endif

  Configured := True;
  Result := True;
  Log('OBS folder: ' + ObsRoot);
  Log('OBS version: ' + ObsVersion + ' (major ' + IntToStr(ObsMajor) + ')');
  if InstalledObs then
    Log('OBS installation: installed')
  else
    Log('OBS installation: portable');
  if ModernLayout then
    Log('Plugin layout: OBS 33 and later, under ' + PluginDir)
  else
    Log('Plugin layout: OBS 32 and earlier, module ' + LegacyDllDir + ', data ' + PluginDir);
end;

function GetInstallDir(Param: String): String;
begin
  if PluginDir <> '' then
    Result := PluginDir
  else
    Result := ExpandConstant('{commonappdata}\obs-studio\plugins\lyra_obs');
end;

function GetLegacyDllDir(Param: String): String;
begin
  Result := LegacyDllDir;
end;

function IsModernLayout: Boolean;
begin
  Result := Configured and ModernLayout;
end;

function IsLegacyLayout: Boolean;
begin
  Result := Configured and LegacyLayout;
end;

function InitializeSetup: Boolean;
var
  OverrideRoot: String;
begin
  Result := True;
  DetectedRoot := DetectInstalledObs;
  if DetectedRoot <> '' then
    Log('Detected installed OBS: ' + DetectedRoot)
  else
    Log('No installed OBS detected; choose the portable OBS folder on the next page.');

  OverrideRoot := Unquote(GetParamValue('OBSROOT'));
  if OverrideRoot <> '' then
    InitialSelection := ExpandFileName(OverrideRoot)
  else
    InitialSelection := DetectedRoot;

  if InitialSelection <> '' then
  begin
    if not ConfigureObs(InitialSelection) then
    begin
      Log('OBS folder rejected: ' + TargetError);
      if OverrideRoot <> '' then
      begin
        SuppressibleMsgBox(TargetError, mbError, MB_OK, IDOK);
        Result := False;
      end
      else
        Log('The detected OBS could not be used: ' + TargetError);
    end;
  end;
  if PluginDir = '' then
    PluginDir := ExpandConstant('{commonappdata}\obs-studio\plugins\lyra_obs');
end;

procedure InitializeWizard;
begin
  ObsPage := CreateInputDirPage(wpWelcome,
    CustomMessage('SelectCaption'),
    CustomMessage('SelectDescription'),
    CustomMessage('SelectSubCaption'),
    False, '');
  ObsPage.Add(CustomMessage('FolderLabel'));
  ObsPage.Values[0] := InitialSelection;
  WizardForm.DirEdit.Text := PluginDir;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if CurPageID = ObsPage.ID then
  begin
    Selection := ExpandFileName(ObsPage.Values[0]);
    if not ConfigureObs(Selection) then
    begin
      SuppressibleMsgBox(TargetError, mbError, MB_OK, IDOK);
      Result := False;
      Exit;
    end;
    ObsPage.Values[0] := ObsRoot;
    // {app} is where Inno keeps its uninstaller and where data and newer
    // plugins live. Keep it in step with the selected OBS copy.
    WizardForm.DirEdit.Text := PluginDir;
  end;
end;

function IsImageRunning(const ImageName: String): Boolean;
var
  TempFile, Params: String;
  Lines: TArrayOfString;
  I, ResultCode: Integer;
begin
  Result := False;
  TempFile := ExpandConstant('{tmp}\lyra-obs-process-check.txt');
  if FileExists(TempFile) then DeleteFile(TempFile);
  Params := '/C tasklist /FI "IMAGENAME eq ' + ImageName + '" /NH > "' + TempFile + '" 2>NUL';
  if not Exec(ExpandConstant('{win}\System32\cmd.exe'), Params, '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
    Exit;
  if LoadStringsFromFile(TempFile, Lines) then
  begin
    for I := 0 to GetArrayLength(Lines) - 1 do
    begin
      if Pos(Lowercase(ImageName), Lowercase(Lines[I])) > 0 then
      begin
        Result := True;
        Break;
      end;
    end;
  end;
  DeleteFile(TempFile);
end;

function IsObsRunning: Boolean;
begin
  Result := IsImageRunning('obs64.exe') or IsImageRunning('obs32.exe');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  NeedsRestart := False;
  if (ObsPage <> nil) and (Trim(ObsPage.Values[0]) <> '') then
    Selection := ExpandFileName(ObsPage.Values[0]);
  if not ConfigureObs(Selection) then
  begin
    Result := TargetError;
    Exit;
  end;
  WizardForm.DirEdit.Text := PluginDir;
  if IsObsRunning then
  begin
    Result := CustomMessage('ErrorObsRunning');
    Exit;
  end;
  Result := '';
end;

// OBS 33 reads plugins\lyra_obs before the legacy location. An older manual
// copy in the legacy location must not be left behind to reappear when this
// install is later removed.
procedure RemoveLegacyDll(const BaseRoot: String);
var
  DllPath: String;
begin
  if BaseRoot = '' then Exit;
  DllPath := NormalizeDir(BaseRoot) + '\obs-plugins\64bit\lyra_obs.dll';
  if not FileExists(DllPath) then Exit;
  if DeleteFile(DllPath) then
    Log('Removed older legacy Lyra DLL: ' + DllPath)
  else
    Log('Warning: could not remove older legacy Lyra DLL: ' + DllPath);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and ModernLayout then
  begin
    RemoveLegacyDll(ObsRoot);
    if InstalledObs then
      RemoveLegacyDll(ExpandConstant('{commonappdata}\obs-studio'));
  end;
end;

function InitializeUninstall: Boolean;
begin
  Result := True;
  if IsObsRunning then
  begin
    SuppressibleMsgBox(CustomMessage('ErrorObsRunningUninstall'), mbError, MB_OK, IDOK);
    Result := False;
  end;
end;
