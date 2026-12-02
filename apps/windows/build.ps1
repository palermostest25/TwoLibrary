# Build TwoLibrary for Windows: Rust core + CLI, WinUI 3 app, MSI and a CLI zip.
#   pwsh apps/windows/build.ps1 [-Arch x64|arm64]
# Signing is optional: set WINDOWS_SIGN_CERT_PATH and WINDOWS_SIGN_CERT_PASSWORD
# (a code-signing .pfx) to sign the executables and the MSI with signtool.
param([ValidateSet("x64", "arm64")] [string]$Arch = "x64")
$ErrorActionPreference = "Stop"
$Root = Resolve-Path "$PSScriptRoot\..\.."
$RustTarget = if ($Arch -eq "x64") { "x86_64-pc-windows-msvc" } else { "aarch64-pc-windows-msvc" }
$Rid = "win-$Arch"
$Version = (Select-String -Path "$Root\Cargo.toml" -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$Dist = "$Root\dist"
$Publish = "$Root\target\windows-publish\$Arch"
New-Item -ItemType Directory -Force -Path $Dist, $Publish | Out-Null

rustup target add $RustTarget
cargo build --manifest-path "$Root\Cargo.toml" --release --locked --target $RustTarget -p twolibrary-bridge -p twolibrary-cli
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

dotnet publish "$PSScriptRoot\TwoLibrary\TwoLibrary.csproj" -c Release -r $Rid -p:Platform=$Arch -p:RustTarget=$RustTarget -p:Version=$Version -o $Publish
if ($LASTEXITCODE -ne 0) { throw "dotnet publish failed" }
Copy-Item "$Root\LICENSE", "$Root\THIRD_PARTY_NOTICES.md" $Publish -Force

if ($env:WINDOWS_SIGN_CERT_PATH) {
  $signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" | Sort-Object FullName | Select-Object -Last 1
  & $signtool.FullName sign /f $env:WINDOWS_SIGN_CERT_PATH /p $env:WINDOWS_SIGN_CERT_PASSWORD /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 "$Publish\TwoLibrary.exe" "$Publish\twolibrary.exe" "$Publish\twolibrary_bridge.dll"
}

dotnet tool install --global wix --version 5.0.2 2>$null
$Msi = "$Dist\TwoLibrary-$Version-windows-$Arch.msi"
wix build "$PSScriptRoot\installer\Product.wxs" -arch $Arch -d Version=$Version -d PublishDir=$Publish -o $Msi
if ($LASTEXITCODE -ne 0) { throw "wix build failed" }
if ($env:WINDOWS_SIGN_CERT_PATH) { & $signtool.FullName sign /f $env:WINDOWS_SIGN_CERT_PATH /p $env:WINDOWS_SIGN_CERT_PASSWORD /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 $Msi }

$Zip = "$Dist\twolibrary-cli-$Version-windows-$Arch.zip"
Compress-Archive -Force -Path "$Root\target\$RustTarget\release\twolibrary.exe", "$Root\LICENSE", "$Root\THIRD_PARTY_NOTICES.md" -DestinationPath $Zip
foreach ($f in @($Msi, $Zip)) { (Get-FileHash -Algorithm SHA256 $f).Hash.ToLower() + "  " + (Split-Path $f -Leaf) | Out-File -Encoding ascii "$f.sha256" }
Write-Host "Built $Msi and $Zip"
