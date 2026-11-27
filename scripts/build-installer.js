/**
 * Скрипт сборки современного единого Windows-инсталлятора (VK-Music-Setup-<version>.exe):
 *  1) Собирает свежее приложение VK Music (через build-exe.js)
 *  2) Гарантированно исключает любые папки user-data / куки / личные сессии из дистрибутива!
 *  3) Компилирует штатный деинсталлятор Windows (Uninstall VK Music.exe)
 *  4) Упаковывает дистрибутив в единый сжатый архив и компилирует нативный Windows 10/11 Setup EXE
 *     с фирменной иконкой, регистрацией в «Установленных приложениях» и поддержкой тихого автообновления (/S).
 */
const path = require('path');
const fs = require('fs');
const { execFileSync } = require('child_process');

const projectRoot = path.resolve(__dirname, '..');
const cacheRoot = path.join(projectRoot, '.cache');
const installerStage = path.join(cacheRoot, 'installer-stage');
const appPayloadCopy = path.join(installerStage, 'app-files');
const releaseDir = path.join(projectRoot, 'release');
const distAppDir = path.join(projectRoot, 'dist', 'VK Music-win32-x64');
const iconPath = path.join(projectRoot, 'assets', 'icon.ico');
const cscPath = 'C:\\Windows\\Microsoft.NET\\Framework64\\v4.0.30319\\csc.exe';

function findCscCompiler() {
  if (fs.existsSync(cscPath)) return cscPath;
  const alt = 'C:\\Windows\\Microsoft.NET\\Framework\\v4.0.30319\\csc.exe';
  if (fs.existsSync(alt)) return alt;
  throw new Error('Системный компилятор .NET Framework (csc.exe) не найден.');
}

function buildInstaller() {
  const pkg = JSON.parse(fs.readFileSync(path.join(projectRoot, 'package.json'), 'utf8'));
  const version = pkg.version || '1.0.0';
  const reuseDist = process.argv.includes('--reuse-dist') && fs.existsSync(path.join(distAppDir, 'VK Music.exe'));

  if (!reuseDist) {
    console.log(`[installer] 1/4 Сборка свежего приложения VK Музыка v${version}...`);
    execFileSync(process.execPath, [path.join(__dirname, 'build-exe.js')], {
      cwd: projectRoot,
      stdio: 'inherit'
    });
  } else {
    console.log(`[installer] 1/4 Используется свежая сборка VK Музыка v${version} из dist/...`);
  }

  if (!fs.existsSync(distAppDir)) {
    throw new Error(`Папка собранного приложения не найдена: ${distAppDir}`);
  }

  fs.rmSync(installerStage, { recursive: true, force: true });
  fs.mkdirSync(appPayloadCopy, { recursive: true });
  fs.mkdirSync(releaseDir, { recursive: true });

  console.log('[installer] 2/4 Копирование чистых файлов приложения (строго БЕЗ user-data и кук!)...');
  const entries = fs.readdirSync(distAppDir, { withFileTypes: true });
  for (const entry of entries) {
    // СТРОЖАЙШАЯ ЗАЩИТА ПРИВАТНОСТИ: никогда не включаем user-data, сессии, куки или логи в установщик!
    const lower = entry.name.toLowerCase();
    if (
      lower === 'user-data' ||
      lower.includes('cookie') ||
      lower.includes('session') ||
      lower.endsWith('.log')
    ) {
      continue;
    }
    const src = path.join(distAppDir, entry.name);
    const dst = path.join(appPayloadCopy, entry.name);
    fs.cpSync(src, dst, { recursive: true });
  }

  // Дополнительная проверка: убеждаемся, что папки user-data точно нет внутри staging
  if (fs.existsSync(path.join(appPayloadCopy, 'user-data'))) {
    throw new Error('КРИТИЧЕСКАЯ ОШИБКА БЕЗОПАСНОСТИ: папка user-data попала в staging!');
  }

  const compiler = findCscCompiler();

  console.log('[installer] 3/4 Компиляция системного деинсталлятора (Uninstall VK Music.exe)...');
  const rawUninstallerCs = fs.readFileSync(path.join(projectRoot, 'installer', 'UninstallerProgram.cs'), 'utf8');
  const bomUninstallerPath = path.join(installerStage, 'UninstallerProgram.g.cs');
  fs.writeFileSync(bomUninstallerPath, '\uFEFF' + rawUninstallerCs.replace(/^\uFEFF/, ''), 'utf8');
  const uninstallerOut = path.join(appPayloadCopy, 'Uninstall VK Music.exe');
  execFileSync(
    compiler,
    [
      '/nologo',
      '/utf8output',
      '/target:winexe',
      '/platform:x64',
      '/optimize+',
      `/win32icon:${iconPath}`,
      `/out:${uninstallerOut}`,
      '/r:System.dll',
      '/r:System.Drawing.dll',
      '/r:System.Windows.Forms.dll',
      bomUninstallerPath
    ],
    { cwd: projectRoot, stdio: 'inherit' }
  );

  console.log('[installer] Упаковка дистрибутива в сжатый контейнер payload.zip...');
  const payloadZip = path.join(installerStage, 'payload.zip');
  const psCompress = `
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    if (Test-Path -LiteralPath '${payloadZip.replace(/'/g, "''")}') { Remove-Item -LiteralPath '${payloadZip.replace(/'/g, "''")}' -Force }
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
      '${appPayloadCopy.replace(/'/g, "''")}',
      '${payloadZip.replace(/'/g, "''")}',
      [System.IO.Compression.CompressionLevel]::Optimal,
      $false
    )
  `;
  execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', psCompress], {
    cwd: projectRoot,
    stdio: 'inherit'
  });

  console.log('[installer] 4/4 Компиляция единого современного установщика Windows...');
  const rawSetupCs = fs.readFileSync(path.join(projectRoot, 'installer', 'SetupProgram.cs'), 'utf8');
  const versionedSetupCs = '\uFEFF' + rawSetupCs.replace(/^\uFEFF/, '').replace(/__APP_VERSION__/g, version);
  const generatedSetupCsPath = path.join(installerStage, 'SetupProgram.g.cs');
  fs.writeFileSync(generatedSetupCsPath, versionedSetupCs, 'utf8');

  const setupOutName = `VK-Music-Setup-${version}.exe`;
  const setupOutPath = path.join(releaseDir, setupOutName);
  try { fs.rmSync(setupOutPath, { force: true }); } catch (_) {}

  execFileSync(
    compiler,
    [
      '/nologo',
      '/utf8output',
      '/target:winexe',
      '/platform:x64',
      '/optimize+',
      `/win32icon:${iconPath}`,
      `/resource:${payloadZip},VKMusicPayload.zip`,
      `/out:${setupOutPath}`,
      '/r:System.dll',
      '/r:System.Core.dll',
      '/r:System.Drawing.dll',
      '/r:System.Windows.Forms.dll',
      '/r:System.IO.Compression.dll',
      '/r:System.IO.Compression.FileSystem.dll',
      '/r:Microsoft.CSharp.dll',
      generatedSetupCsPath
    ],
    { cwd: projectRoot, stdio: 'inherit' }
  );

  // Очищаем промежуточный staging, чтобы не занимать лишнее место на диске
  fs.rmSync(installerStage, { recursive: true, force: true });

  const sizeMb = (fs.statSync(setupOutPath).size / (1024 * 1024)).toFixed(1);
  console.log(`[installer] ГОТОВО! Единый установщик создан: ${setupOutPath} (${sizeMb} МБ)`);
}

if (require.main === module) {
  try {
    buildInstaller();
  } catch (err) {
    console.error('[installer] Ошибка сборки установщика:', err);
    process.exit(1);
  }
}

module.exports = { buildInstaller };
