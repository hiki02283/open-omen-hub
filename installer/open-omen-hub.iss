; Open Omen Hub installer. Built by scripts/package.ps1, which passes /DVersion and /DBin.

#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Bin
  #define Bin "..\target\release"
#endif

[Setup]
AppId={{5B7E2C41-8F3A-4D6B-9C1E-7A2F4E6B3D90}
AppName=Open Omen Hub
AppVersion={#Version}
AppVerName=Open Omen Hub {#Version}
AppPublisher=Open Omen Hub contributors
DefaultDirName={autopf}\OpenOmenHub
DefaultGroupName=Open Omen Hub
DisableProgramGroupPage=yes
DisableWelcomePage=no
OutputDir=..\dist
OutputBaseFilename=OpenOmenHub-{#Version}-setup
SetupIconFile=..\assets\open-omen-hub.ico
UninstallDisplayIcon={app}\OpenOmenHub.exe
UninstallDisplayName=Open Omen Hub
WizardImageFile=..\assets\brand\wizard-1.bmp,..\assets\brand\wizard-2.bmp
WizardSmallImageFile=..\assets\brand\wizard-small-1.bmp,..\assets\brand\wizard-small-2.bmp
WizardImageFileDynamicDark=..\assets\brand\wizard-1.bmp,..\assets\brand\wizard-2.bmp
WizardSmallImageFileDynamicDark=..\assets\brand\wizard-small-1.bmp,..\assets\brand\wizard-small-2.bmp
WizardImageStretch=yes
WizardStyle=modern dynamic
Compression=lzma2/ultra64
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#ifdef Preview
PrivilegesRequired=lowest
#else
PrivilegesRequired=admin
#endif
MinVersion=10.0.19041
CloseApplications=no
VersionInfoVersion={#Version}
VersionInfoProductName=Open Omen Hub

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "tr"; MessagesFile: "compiler:Languages\Turkish.isl"

[CustomMessages]
en.Autostart=Start Open Omen Hub with Windows
tr.Autostart=Open Omen Hub'u Windows ile başlat
en.Driver=Install the PawnIO sensor driver (recommended: all sensors, real fan speeds, fan stop)
tr.Driver=PawnIO sensör sürücüsünü kur (önerilir: tüm sensörler, gerçek fan hızı, fan durdurma)
en.Shortcuts=Shortcuts:
tr.Shortcuts=Kısayollar:
en.Extras=Extras:
tr.Extras=Ek bileşenler:
en.DriverRun=Installing the PawnIO sensor driver...
tr.DriverRun=PawnIO sensör sürücüsü kuruluyor...
en.Launch=Start Open Omen Hub
tr.Launch=Open Omen Hub'u başlat
en.NotHp=Open Omen Hub is made for HP OMEN and Victus laptops. This computer does not look like one, so most features will not work. Continue anyway?
tr.NotHp=Open Omen Hub, HP OMEN ve Victus dizüstüler için yapıldı. Bu bilgisayar onlardan biri gibi görünmüyor, çoğu özellik çalışmayacak. Yine de devam edilsin mi?

[Tasks]
Name: "autostart"; Description: "{cm:Autostart}"; GroupDescription: "{cm:Extras}"
Name: "pawnio"; Description: "{cm:Driver}"; GroupDescription: "{cm:Extras}"; Check: not PawnIOInstalled
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:Shortcuts}"; Flags: unchecked

[Files]
Source: "{#Bin}\OpenOmenHub.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\openomenhubctl.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\presentmon\PresentMon.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\PawnIO_setup.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall; Tasks: pawnio

[Icons]
Name: "{autoprograms}\Open Omen Hub"; Filename: "{app}\OpenOmenHub.exe"
Name: "{autodesktop}\Open Omen Hub"; Filename: "{app}\OpenOmenHub.exe"; Tasks: desktopicon

[Run]
Filename: "{tmp}\PawnIO_setup.exe"; Parameters: "-install -silent"; StatusMsg: "{cm:DriverRun}"; Flags: waituntilterminated; Tasks: pawnio
Filename: "{app}\openomenhubctl.exe"; Parameters: "autostart on"; Flags: runhidden waituntilterminated; Tasks: autostart
Filename: "{app}\OpenOmenHub.exe"; Description: "{cm:Launch}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; A stopped Open Omen Hub cannot hand the fans back by itself.
Filename: "{sys}\taskkill.exe"; Parameters: "/f /im OpenOmenHub.exe"; Flags: runhidden waituntilterminated; RunOnceId: "Stop"
Filename: "{app}\openomenhubctl.exe"; Parameters: "fan auto"; Flags: runhidden waituntilterminated; RunOnceId: "Fans"
Filename: "{app}\openomenhubctl.exe"; Parameters: "autostart off"; Flags: runhidden waituntilterminated; RunOnceId: "Autostart"

[Code]
function PawnIOInstalled: Boolean;
begin
  Result := DirExists(ExpandConstant('{commonpf64}\PawnIO'));
end;

function InitializeSetup: Boolean;
var
  Maker: String;
begin
  Result := True;
  if RegQueryStringValue(HKLM, 'HARDWARE\DESCRIPTION\System\BIOS', 'SystemManufacturer', Maker) then
    if (Pos('HP', Uppercase(Maker)) = 0) and (Pos('HEWLETT', Uppercase(Maker)) = 0) then
      Result := SuppressibleMsgBox(CustomMessage('NotHp'), mbConfirmation, MB_YESNO, IDYES) = IDYES;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  // Replace a running copy, and give the fans back to the firmware meanwhile.
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im OpenOmenHub.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  if FileExists(ExpandConstant('{app}\openomenhubctl.exe')) then
    Exec(ExpandConstant('{app}\openomenhubctl.exe'), 'fan auto', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := '';
end;
