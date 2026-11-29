# SPDX-License-Identifier: MIT
# Builds, tests and packages ArcVu for Windows x64: VST3, CLAP and LV2 in an Inno Setup installer.
#   powershell -ExecutionPolicy Bypass -File installer\build_windows.ps1
# Requires Visual Studio 2022 (C++), CMake 3.22+, Rust (MSVC toolchain), Python 3 and Inno Setup 6. AAX is never built here.
# JUCE is expected at ..\audiogridder\JUCE.
# Optional: SIGN_CERT_THUMBPRINT signs the binaries with Authenticode.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$Version = [regex]::Match((Get-Content CMakeLists.txt -Raw), 'project\(ArcVu VERSION ([0-9.]+)\)').Groups[1].Value
$Build = if ($env:BUILD) { $env:BUILD } else { "build\release-windows" }
$Out = "dist\windows"
$Art = "$Build\ArcVu_artefacts\Release"

$env:CARGO_TARGET_DIR = "$Build-test"
cargo test --locked --release --manifest-path dsp\Cargo.toml --lib
if ($LASTEXITCODE -ne 0) { throw "Rust tests failed" }
cmake -S . -B $Build -G "Visual Studio 17 2022" -A x64 -DARCVU_BUILD_AAX=OFF -DARCVU_BUILD_QA=ON
cmake --build $Build --config Release --parallel
if ($LASTEXITCODE -ne 0) { throw "build failed" }
foreach ($mode in '--state-test', '--realtime-test', '--keys-test') {
    $log = & "$Build\ArcVu_QA_artefacts\Release\ArcVu_QA.exe" $mode 2>&1 | Out-String
    Write-Host $log
    if ($log -notmatch '(?m)^FAILURES 0') { throw "$mode failed" }
}
python -m pip install --quiet reportlab pillow
if ($LASTEXITCODE -ne 0) { throw "pip install failed" }
python tools\build_user_manual.py
if ($LASTEXITCODE -ne 0) { throw "manual build failed" }

foreach ($required in @("$Art\VST3\ArcVu.vst3", "$Art\CLAP\ArcVu.clap", "$Art\LV2\ArcVu.lv2")) {
    if (-not (Test-Path $required)) { throw "Missing build artifact: $required" }
}
if (Test-Path "$Art\AAX") { throw "AAX found in the Windows package" }

if ($env:SIGN_CERT_THUMBPRINT) {
    Get-ChildItem -Recurse "$Art\VST3\ArcVu.vst3", "$Art\CLAP\ArcVu.clap", "$Art\LV2\ArcVu.lv2" -Include *.vst3, *.clap, *.dll |
        Where-Object { -not $_.PSIsContainer } | ForEach-Object {
        signtool sign /sha1 $env:SIGN_CERT_THUMBPRINT /fd sha256 /tr http://timestamp.digicert.com /td sha256 $_.FullName
    }
}

$Name = "ArcVu-$Version-windows-x64-setup"
if (Test-Path $Out) { Remove-Item -Recurse -Force $Out }
$Stage = "$Out\stage"
New-Item -ItemType Directory -Force -Path "$Stage\plugins", "$Stage\docs" | Out-Null
Copy-Item -Recurse "$Art\VST3\ArcVu.vst3", "$Art\CLAP\ArcVu.clap", "$Art\LV2\ArcVu.lv2" "$Stage\plugins\"
python tools\collect_licenses.py $Build "$Stage\docs\Licenses\third-party" win
if ($LASTEXITCODE -ne 0) { throw "licence collection failed" }
Copy-Item LICENSE, BINARY_LICENSE.txt, THIRD_PARTY_LICENSES.md, CHANGELOG.md, output\pdf\ArcVu-User-Manual.pdf "$Stage\docs\"
$Iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
if (-not (Test-Path $Iscc)) { throw "Inno Setup 6 not found: $Iscc" }
& $Iscc "/DVersion=$Version" "/DStage=$((Resolve-Path $Stage).Path)" "/O$((Resolve-Path $Out).Path)" "/F$Name" installer\windows.iss
if ($LASTEXITCODE -ne 0) { throw "installer build failed" }
"{0}  {1}" -f (Get-FileHash "$Out\$Name.exe" -Algorithm SHA256).Hash.ToLower(), "$Name.exe" | Set-Content "$Out\$Name.exe.sha256"
Get-Content "$Out\$Name.exe.sha256"
