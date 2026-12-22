$ErrorActionPreference = "Stop"

cargo build --locked --release
if ($LASTEXITCODE -ne 0) {
    throw "Cargo release build failed"
}

$releaseDir = Join-Path $PSScriptRoot "..\release\windows"
New-Item -ItemType Directory -Force $releaseDir | Out-Null
Copy-Item (Join-Path $PSScriptRoot "..\target\release\max.exe") (Join-Path $releaseDir "Max.exe") -Force
Copy-Item (Join-Path $PSScriptRoot "..\README.md") (Join-Path $releaseDir "README.txt") -Force
Copy-Item (Join-Path $PSScriptRoot "..\LICENSE") (Join-Path $releaseDir "LICENSE.txt") -Force

$archive = Join-Path $releaseDir "Max-Windows-x86_64.zip"
Compress-Archive -Path "$releaseDir\Max.exe", "$releaseDir\README.txt", "$releaseDir\LICENSE.txt" -DestinationPath $archive -Force
Write-Output "Windows package created: $archive"
