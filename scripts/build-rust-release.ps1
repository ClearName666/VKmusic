$ErrorActionPreference = "Stop"

$projectRoot = Split-Path -Parent $PSScriptRoot
Set-Location $projectRoot

$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:USERPROFILE\.llvm-mingw\bin;$env:PATH"

Write-Host "=== [1/5] Сборка нативного плеера и лаунчера удаления (Rust Release, LTO + Strip) ==="
cargo build --release -p vkm-player -p vkm-uninstaller
if ($LASTEXITCODE -ne 0) { throw "cargo build player/uninstaller failed!" }

$relDir = Join-Path $projectRoot "target\release"
$playerExe = Join-Path $relDir "vk-music.exe"
$uninstExe = Join-Path $relDir "vkm-uninstall.exe"
$wvLoader = Join-Path $relDir "WebView2Loader.dll"

if (-not (Test-Path $wvLoader)) {
    $dllFound = Get-ChildItem "$env:USERPROFILE\.cargo\registry\src" -Recurse -Filter "WebView2Loader.dll" | Where-Object { $_.FullName -match "\\x64\\" } | Select-Object -First 1
    if ($dllFound) {
        Copy-Item $dllFound.FullName -Destination $wvLoader -Force
    }
}

Write-Host "=== [2/5] Формирование чистой сборки (строго без user-data и кук!) ==="
Get-Process -Name "VK Music","vk-music" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 250

$cacheDir = Join-Path $projectRoot ".cache"
$stageDir = Join-Path $cacheDir "clean-stage"
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $stageDir
New-Item -ItemType Directory -Force -Path (Join-Path $stageDir "assets") | Out-Null

Copy-Item $playerExe -Destination (Join-Path $stageDir "VK Music.exe") -Force
Copy-Item $uninstExe -Destination (Join-Path $stageDir "Uninstall VK Music.exe") -Force
if (Test-Path $wvLoader) {
    Copy-Item $wvLoader -Destination (Join-Path $stageDir "WebView2Loader.dll") -Force
}
Copy-Item (Join-Path $projectRoot "assets\icon.ico") -Destination (Join-Path $stageDir "assets\icon.ico") -Force
Copy-Item (Join-Path $projectRoot "assets\icon.png") -Destination (Join-Path $stageDir "assets\icon.png") -Force
Copy-Item (Join-Path $projectRoot "assets\tray.png") -Destination (Join-Path $stageDir "assets\tray.png") -Force

$distApp = Join-Path $projectRoot "dist\VK-Music-win32-x64"
New-Item -ItemType Directory -Force -Path (Join-Path $distApp "assets") | Out-Null
Copy-Item (Join-Path $stageDir "VK Music.exe") -Destination (Join-Path $distApp "VK Music.exe") -Force
Copy-Item (Join-Path $stageDir "Uninstall VK Music.exe") -Destination (Join-Path $distApp "Uninstall VK Music.exe") -Force
if (Test-Path (Join-Path $stageDir "WebView2Loader.dll")) {
    Copy-Item (Join-Path $stageDir "WebView2Loader.dll") -Destination (Join-Path $distApp "WebView2Loader.dll") -Force
}
Copy-Item (Join-Path $stageDir "assets\*") -Destination (Join-Path $distApp "assets\") -Force

$cargoToml = Get-Content (Join-Path $projectRoot "Cargo.toml") -Raw
$verMatch = [regex]::Match($cargoToml, 'version\s*=\s*"([^"]+)"')
$appVer = if ($verMatch.Success) { $verMatch.Groups[1].Value } else { "2.0.1" }

Write-Host "=== [3/5] Упаковка полезной нагрузки и сборка единого установщика VK-Music-Setup-$appVer.exe ==="
Get-ChildItem -Path $stageDir -Recurse | ForEach-Object {
    if ($_.LastWriteTime.Year -lt 1980 -or $_.LastWriteTime.Year -gt 2107) {
        $_.LastWriteTime = [datetime]::new(2025, 1, 1, 12, 0, 0)
    }
}
$payloadZip = Join-Path $cacheDir "rust-payload.zip"
Remove-Item -Force -ErrorAction SilentlyContinue $payloadZip
Add-Type -AssemblyName System.IO.Compression.FileSystem
for ($zipTry = 1; $zipTry -le 5; $zipTry++) {
    try {
        Remove-Item -Force -ErrorAction SilentlyContinue $payloadZip
        [System.IO.Compression.ZipFile]::CreateFromDirectory($stageDir, $payloadZip, [System.IO.Compression.CompressionLevel]::Optimal, $false)
        break
    } catch {
        if ($zipTry -eq 5) { throw $_ }
        Start-Sleep -Milliseconds 400
    }
}

$env:VKM_PAYLOAD_ZIP = $payloadZip
cargo build --release -p vkm-installer
if ($LASTEXITCODE -ne 0) { throw "cargo build installer failed!" }

$outReleaseDir = Join-Path $projectRoot "release"
New-Item -ItemType Directory -Force -Path $outReleaseDir | Out-Null
$setupOut = Join-Path $outReleaseDir "VK-Music-Setup-$appVer.exe"
Copy-Item (Join-Path $relDir "VK-Music-Setup.exe") -Destination $setupOut -Force

Write-Host "=== [4/5] Прогон модульных и интеграционных E2E-тестов ==="
cargo test --workspace

Write-Host " -> Проверка русской кодировки в ресурсах EXE для Диспетчера задач..."
$fviPlayer = [System.Diagnostics.FileVersionInfo]::GetVersionInfo((Join-Path $distApp "VK Music.exe"))
$fviSetup  = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($setupOut)
$fviUninst = [System.Diagnostics.FileVersionInfo]::GetVersionInfo((Join-Path $distApp "Uninstall VK Music.exe"))
Write-Host "    Player Description : $($fviPlayer.FileDescription)"
Write-Host "    Setup Description  : $($fviSetup.FileDescription)"
Write-Host "    Uninst Description : $($fviUninst.FileDescription)"
if ($fviPlayer.FileDescription -ne "VK Музыка") { throw "Task Manager Mojibake detected: '$($fviPlayer.FileDescription)'!" }
if ($fviSetup.FileDescription -ne "Установщик VK Музыки") { throw "Setup Mojibake detected: '$($fviSetup.FileDescription)'!" }
if ($fviUninst.FileDescription -ne "Удаление VK Музыки") { throw "Uninstaller Mojibake detected: '$($fviUninst.FileDescription)'!" }

Write-Host " -> Запуск E2E самотестирования нативного плеера (VK Music.exe --self-test)..."
$repFile = Join-Path $env:TEMP "vkm-selftest-report.txt"
Remove-Item -Force -ErrorAction SilentlyContinue $repFile
$pPlayer = Start-Process -FilePath (Join-Path $distApp "VK Music.exe") -ArgumentList "--self-test" -Wait -PassThru
if (Test-Path $repFile) {
    Write-Host "    $(Get-Content $repFile -Raw)"
    Remove-Item -Force -ErrorAction SilentlyContinue $repFile
}
if ($pPlayer.ExitCode -ne 0) { throw "VK Music.exe --self-test failed with code $($pPlayer.ExitCode)" }

$tmpInstallTest = Join-Path $env:TEMP ("vkm-rust-e2e-inst-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
Write-Host " -> Проверка нативного установщика ($setupOut --self-test-install)..."
$pSetup = Start-Process -FilePath $setupOut -ArgumentList @("--self-test-install", $tmpInstallTest) -Wait -PassThru
if ($pSetup.ExitCode -ne 0) { throw "Installer E2E test failed with code $($pSetup.ExitCode)!" }
if (-not (Test-Path (Join-Path $tmpInstallTest "VK Music.exe"))) { throw "VK Music.exe not unpacked by Setup!" }
if (-not (Test-Path (Join-Path $tmpInstallTest "installed.json"))) { throw "installed.json missing!" }

Write-Host " -> Проверка нативного деинсталлятора (Uninstall VK Music.exe --self-test-uninstall)..."
$pUninst = Start-Process -FilePath (Join-Path $distApp "Uninstall VK Music.exe") -ArgumentList @("--self-test-uninstall", $tmpInstallTest) -Wait -PassThru
if ($pUninst.ExitCode -ne 0 -or (Test-Path $tmpInstallTest)) { throw "Uninstaller E2E test failed!" }

Write-Host "=== [5/5] ГОТОВО! Размеры нативных Rust-файлов ==="
Get-Item (Join-Path $distApp "VK Music.exe"), (Join-Path $distApp "Uninstall VK Music.exe"), $setupOut |
    Select-Object Name, @{Name="SizeMB";Expression={[math]::Round($_.Length / 1MB, 2)}}, FullName |
    Format-Table -AutoSize
