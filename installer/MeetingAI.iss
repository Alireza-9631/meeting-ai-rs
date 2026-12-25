; Meeting AI (Rust): installation par utilisateur, sans droits administrateur.
; Compilé par scripts\build-release.ps1, qui fournit les définitions.
; Même organisation que l'appli Python (installer\MeetingAI.iss du dépôt
; Meeting-AI), installée à part jusqu'à ce que celle-ci la remplace (M7).
#ifndef AppVersion
  #error Utilisez scripts\build-release.ps1
#endif

#define AppName "Meeting AI (Rust)"

[Setup]
AppId={{73CD7C56-F4F7-44A3-9AD7-C5FF464DFED4}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Meeting AI
DefaultDirName={localappdata}\Programs\MeetingAI-rs
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir={#OutDir}
OutputBaseFilename=MeetingAI-rs-Setup-{#AppVersion}
SetupIconFile={#Icon}
Compression=lzma2/fast
LZMANumBlockThreads=4
SolidCompression=no
WizardStyle=modern
UninstallDisplayIcon={app}\MeetingAI.ico
UninstallDisplayName={#AppName}
AppMutex=Local\MeetingAI-rs.App
CloseApplications=no
SetupLogging=yes
#ifdef SignTool
SignTool={#SignTool}
SignedUninstaller=yes
#endif

[Languages]
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktop"; Description: "{cm:CreateDesktopIcon}"

[Files]
; le lanceur : jamais remplacé par une mise à jour
Source: "{#Launcher}"; DestDir: "{app}"; DestName: "MeetingAI.exe"; Flags: ignoreversion
Source: "{#Icon}"; DestDir: "{app}"; DestName: "MeetingAI.ico"; Flags: ignoreversion
Source: "{#Stage}\*"; DestDir: "{app}\versions\{#AppVersion}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Stage}\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
; bibliothèques NVIDIA : dans l'installateur seulement, hors des mises à jour
Source: "{#Cuda}\cudart64_13.dll"; DestDir: "{app}\components\cuda"; Flags: ignoreversion
Source: "{#Cuda}\cublas64_13.dll"; DestDir: "{app}\components\cuda"; Flags: ignoreversion
Source: "{#Cuda}\cublasLt64_13.dll"; DestDir: "{app}\components\cuda"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\MeetingAI.exe"; IconFilename: "{app}\MeetingAI.ico"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\MeetingAI.exe"; IconFilename: "{app}\MeetingAI.ico"; Tasks: desktop

[Registry]
; le nom des notifications, écrit par l'appli à son démarrage
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\app.meetingai.desktop"; Flags: dontcreatekey uninsdeletekey
; « Ouvrir au démarrage de Windows », écrit par l'appli si on le demande
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "MeetingAI-rs"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\MeetingAI.exe"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[InstallDelete]
; une version préparée par l'ancienne installation ne doit pas l'emporter
Type: files; Name: "{app}\pending.txt"
Type: files; Name: "{app}\trying.txt"
Type: files; Name: "{app}\started.txt"
Type: files; Name: "{app}\bad.txt"

[UninstallDelete]
; le programme seulement : réunions, réglages et modèles sont ailleurs
Type: filesandordirs; Name: "{app}\versions"
Type: filesandordirs; Name: "{app}\components"
Type: files; Name: "{app}\*.txt"
Type: files; Name: "{app}\*.tmp"
Type: dirifempty; Name: "{app}"

[Code]
const
  NeedDriver = 580;

{ Version du pilote NVIDIA lue sur nvcuda.dll : 32.0.15.9157 = 591.57. }
function NvidiaDriver: Integer;
var
  MS, LS: Cardinal;
begin
  Result := 0;
  if GetVersionNumbers(ExpandConstant('{sys}\nvcuda.dll'), MS, LS) then
    Result := (((LS shr 16) mod 10) * 10000 + (LS and $FFFF)) div 100;
end;

function HasWebView2: Boolean;
var
  V: String;
  K: String;
begin
  K := 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  Result := (RegQueryStringValue(HKLM32, 'SOFTWARE\' + K, 'pv', V) and (V <> '') and (V <> '0.0.0.0'))
    or (RegQueryStringValue(HKCU, 'Software\' + K, 'pv', V) and (V <> '') and (V <> '0.0.0.0'));
end;

function InitializeSetup: Boolean;
var
  D: Integer;
begin
  Result := True;
  D := NvidiaDriver;
  if D = 0 then
  begin
    SuppressibleMsgBox('Meeting AI a besoin d''une carte graphique NVIDIA (RTX 20, GTX 16 ou plus récente) et de son pilote.'
      + #13#10 + 'Aucun pilote NVIDIA n''a été trouvé sur ce PC.', mbError, MB_OK, IDOK);
    Result := False;
  end
  else if D < NeedDriver then
  begin
    SuppressibleMsgBox('Le pilote NVIDIA de ce PC est trop ancien (version ' + IntToStr(D) + ').'
      + #13#10 + 'Installez la version ' + IntToStr(NeedDriver) + ' ou plus récente depuis le site de NVIDIA, puis relancez.',
      mbError, MB_OK, IDOK);
    Result := False;
  end
  else if not HasWebView2 then
  begin
    SuppressibleMsgBox('Meeting AI a besoin de Microsoft Edge WebView2, absent de ce PC.'
      + #13#10 + 'Installez-le depuis le site de Microsoft, puis relancez.', mbError, MB_OK, IDOK);
    Result := False;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    SaveStringToFile(ExpandConstant('{app}\current.txt'), '{#AppVersion}', False);
    SaveStringToFile(ExpandConstant('{app}\source.txt'), '{#Source}', False);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usPostUninstall) and not UninstallSilent then
    MsgBox('Vos réunions sont conservées dans :' + #13#10
      + GetEnv('USERPROFILE') + '\MeetingAI', mbInformation, MB_OK);
end;
