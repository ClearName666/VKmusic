/**
 * Скрипт сборки портативного Windows .exe файла с фирменной иконкой VK Музыки.
 * Все временные файлы и кэши сохраняются строго внутри ./.cache проекта.
 */
const path = require('path');
const fs = require('fs');
const { generateAllIcons } = require('./generate-icon');

async function buildExe() {
  const projectRoot = path.resolve(__dirname, '..');
  const cacheRoot = path.join(projectRoot, '.cache');
  const stageDir = path.join(cacheRoot, 'app-stage');
  const electronCache = path.join(cacheRoot, 'electron');
  const tmpDir = path.join(cacheRoot, 'tmp');
  const outDir = path.join(projectRoot, 'dist');

  const preservedUserData = path.join(cacheRoot, 'preserved-user-data');
  const existingDistUserData = path.join(outDir, 'VK Music-win32-x64', 'user-data');

  // Сохраняем уже выполненный вход пользователя перед пересборкой .exe!
  fs.rmSync(preservedUserData, { recursive: true, force: true });
  if (fs.existsSync(existingDistUserData)) {
    fs.cpSync(existingDistUserData, preservedUserData, { recursive: true });
  }

  fs.rmSync(stageDir, { recursive: true, force: true });
  fs.rmSync(path.join(outDir, 'VKMusicStudio-win32-x64'), { recursive: true, force: true });
  fs.mkdirSync(stageDir, { recursive: true });
  fs.mkdirSync(electronCache, { recursive: true });
  fs.mkdirSync(tmpDir, { recursive: true });
  fs.mkdirSync(outDir, { recursive: true });

  process.env.ELECTRON_CACHE = electronCache;
  process.env.TMPDIR = tmpDir;
  process.env.TEMP = tmpDir;
  process.env.TMP = tmpDir;

  // Принудительно пересоздаем иконку VK Музыки (16..256 DIB+PNG)
  generateAllIcons(true);

  const rawPkg = JSON.parse(fs.readFileSync(path.join(projectRoot, 'package.json'), 'utf8'));
  const runtimePkg = {
    name: 'vk-music',
    productName: 'VK Музыка',
    version: rawPkg.version,
    description: rawPkg.description,
    main: rawPkg.main,
    author: 'VK Music Desktop',
    license: rawPkg.license
  };
  fs.writeFileSync(path.join(stageDir, 'package.json'), JSON.stringify(runtimePkg, null, 2), 'utf8');
  fs.cpSync(path.join(projectRoot, 'assets'), path.join(stageDir, 'assets'), { recursive: true });
  fs.cpSync(path.join(projectRoot, 'src'), path.join(stageDir, 'src'), { recursive: true });

  const { packager } = require('@electron/packager');
  const electronPkg = require('electron/package.json');

  console.log('[build] Упаковка приложения VK Музыка в .exe с фирменной иконкой...');

  const appPaths = await packager({
    dir: stageDir,
    name: 'VK Music',
    executableName: 'VK Music',
    platform: 'win32',
    arch: 'x64',
    electronVersion: electronPkg.version,
    out: outDir,
    overwrite: true,
    asar: false,
    icon: path.join(stageDir, 'assets', 'icon.ico'),
    tmpdir: tmpDir,
    download: {
      cacheRoot: electronCache
    },
    win32metadata: {
      CompanyName: 'VK Music Desktop',
      FileDescription: 'VK Музыка — Плеер музыки и подкастов',
      OriginalFilename: 'VK Music.exe',
      ProductName: 'VK Музыка'
    }
  });

  // Восстанавливаем сохраненную сессию авторизации обратно в сборку и очищаем старые кэши Chromium
  if (fs.existsSync(preservedUserData)) {
    const restoredPath = path.join(appPaths[0], 'user-data');
    fs.cpSync(preservedUserData, restoredPath, { recursive: true, force: true });
    fs.rmSync(preservedUserData, { recursive: true, force: true });
  }

  console.log('[build] Готово! Сборка расположена в:', appPaths[0]);
  console.log('[build] Исполняемый файл:', path.join(appPaths[0], 'VK Music.exe'));
}

buildExe().catch((err) => {
  console.error('[build] Ошибка сборки:', err);
  process.exit(1);
});
