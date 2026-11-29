; SPDX-License-Identifier: MIT
; Windows installer, built by build_windows.ps1, which passes Version, Stage, the output folder and the file name.
[Setup]
AppId={{7B0C6E4A-3F1D-4D7B-9C55-1A9E2F6B8D41}
AppName=ArcVu
AppVersion={#Version}
AppPublisher=OpenGrid
AppPublisherURL=https://opengrid.studio
DefaultDirName={commonpf64}\OpenGrid\ArcVu
DisableDirPage=yes
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
MinVersion=10.0
LicenseFile={#Stage}\docs\BINARY_LICENSE.txt
Compression=lzma2
SolidCompression=yes

[Files]
Source: "{#Stage}\plugins\ArcVu.vst3\*"; DestDir: "{commoncf64}\VST3\ArcVu.vst3"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Stage}\plugins\ArcVu.clap"; DestDir: "{commoncf64}\CLAP"; Flags: ignoreversion
Source: "{#Stage}\plugins\ArcVu.lv2\*"; DestDir: "{commoncf64}\LV2\ArcVu.lv2"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Stage}\docs\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
