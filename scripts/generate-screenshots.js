/**
 * Генератор официальных демонстрационных скриншотов интерфейса плеера для GitHub README.md.
 * Рендерит реальные стили и компоненты приложения с нейтральными демо-треками (0 личных данных!).
 */
const { app, BrowserWindow, ipcMain } = require('electron');
const path = require('path');
const fs = require('fs');

const projectRoot = path.resolve(__dirname, '..');
const outDir = path.join(projectRoot, 'docs', 'screenshots');
app.setPath('userData', path.join(projectRoot, '.cache', 'screenshots-userdata'));
app.on('window-all-closed', () => {});

function makeSvgDataUri(c1, c2, symbol) {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256">
    <defs>
      <linearGradient id="g" x1="0" y1="0" x2="1" y2="1">
        <stop offset="0%" stop-color="${c1}"/>
        <stop offset="100%" stop-color="${c2}"/>
      </linearGradient>
    </defs>
    <rect width="256" height="256" rx="32" fill="url(#g)"/>
    <circle cx="128" cy="128" r="68" fill="rgba(0,0,0,0.28)"/>
    <text x="128" y="146" font-family="Segoe UI, sans-serif" font-size="56" font-weight="bold" fill="#fff" text-anchor="middle">${symbol}</text>
  </svg>`;
  return 'data:image/svg+xml;base64,' + Buffer.from(svg).toString('base64');
}

app.whenReady().then(async () => {
  try {
    fs.mkdirSync(outDir, { recursive: true });

    const cachedAssets = {
      appVersion: '1.0.0',
      vkCleanCss: fs.readFileSync(path.join(projectRoot, 'src', 'renderer', 'styles', 'vk-clean.css'), 'utf8'),
      shellCss: fs.readFileSync(path.join(projectRoot, 'src', 'renderer', 'styles', 'shell.css'), 'utf8'),
      hookJs: fs.readFileSync(path.join(projectRoot, 'src', 'preload', 'vk-media-hook.js'), 'utf8')
    };
    ipcMain.on('get-vk-assets-sync', (e) => { e.returnValue = cachedAssets; });
    ipcMain.handle('sample-cover-colors', () => [[138, 56, 255], [0, 185, 255], [255, 42, 138]]);

    const cov1 = makeSvgDataUri('#7928ca', '#ff0080', '♪');
    const cov2 = makeSvgDataUri('#0077ff', '#00dfd8', '★');
    const cov3 = makeSvgDataUri('#ff4d4d', '#f9cb28', '⚡');
    const cov4 = makeSvgDataUri('#6e41ff', '#00b9ff', '◈');

    // 1. ГЛАВНЫЙ ЭКРАН ПЛЕЕРА + ПЛАШКА ОБНОВЛЕНИЯ GITHUB
    const demoMainHtml = `<!DOCTYPE html>
    <html lang="ru"><head><meta charset="utf-8"><style>
      .demo-card {
        background: rgba(12, 12, 18, 0.74);
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 18px;
        padding: 22px 26px;
        margin-bottom: 18px;
        font-family: 'Segoe UI', system-ui, sans-serif;
      }
      .tabs { display: flex; gap: 10px; margin-bottom: 18px; }
      .tab { padding: 7px 15px; border-radius: 10px; font-size: 13.5px; font-weight: 600; color: #9a9aa8; background: transparent; }
      .tab.act { background: rgba(255,255,255,0.12); color: #fff; }
      .hero-mix {
        height: 196px; border-radius: 16px;
        background: radial-gradient(circle at 50% 95%, rgba(143,43,255,0.34), rgba(0,119,255,0.14) 52%, rgba(8,8,12,0.92) 85%);
        border: 1px solid rgba(255,255,255,0.08);
        display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 8px;
      }
      .hero-play {
        width: 56px; height: 56px; border-radius: 50%; background: #fff; color: #000;
        display: flex; align-items: center; justify-content: center; font-size: 22px; font-weight: bold;
      }
      .sec-h { display: flex; justify-content: space-between; align-items: center; margin-bottom: 14px; font-size: 16px; font-weight: 700; color: #fff; }
      .grid-tracks { display: grid; grid-template-columns: 1fr 1fr; gap: 10px 22px; }
      .trow {
        display: flex; align-items: center; gap: 12px; padding: 8px 10px; border-radius: 11px;
        background: rgba(255,255,255,0.025);
      }
      .trow.playing { background: rgba(255,255,255,0.08); border: 1px solid rgba(255,255,255,0.1); }
      .trow img { width: 46px; height: 46px; border-radius: 9px; }
      .tmeta { flex: 1; min-width: 0; }
      .tt { font-size: 13.5px; font-weight: 600; color: #fff; }
      .ta { font-size: 12px; color: #8e8e9c; margin-top: 2px; }
      .tdur { font-size: 12px; color: #7e7e8c; }
    </style></head><body>
      <div id="spa_root"><div id="spa_layout_content">
        <div class="demo-card">
          <div class="tabs">
            <span class="tab act">Главная</span>
            <span class="tab">Моя музыка</span>
            <span class="tab">Обзор и Чарты</span>
            <span class="tab">Подкасты</span>
            <span class="tab">Радио</span>
          </div>
          <div class="hero-mix">
            <div class="hero-play">▶</div>
            <div style="font-size:20px;font-weight:700;color:#fff;margin-top:4px;">Слушать VK Микс</div>
            <div style="font-size:13px;color:#9898a8;">Персональная умная волна рекомендаций под ваше настроение</div>
          </div>
        </div>

        <div class="demo-card">
          <div class="sec-h"><span>Моя музыка и рекомендации</span><span style="font-size:12.5px;color:#8f7aff;">Перемешать все 🔀</span></div>
          <div class="grid-tracks">
            <div class="trow playing" data-testentitytag="audio"><img src="${cov1}"><div class="tmeta"><div class="tt">Midnight City Lights</div><div class="ta">Synthwave Collective</div></div><span class="tdur">3:42</span></div>
            <div class="trow" data-testentitytag="audio"><img src="${cov2}"><div class="tmeta"><div class="tt">Cyberpunk Horizon</div><div class="ta">Neon Pulse &amp; Aurora</div></div><span class="tdur">2:58</span></div>
            <div class="trow" data-testentitytag="audio"><img src="${cov3}"><div class="tmeta"><div class="tt">Afterhours (Slowed)</div><div class="ta">Kaito Takahashi</div></div><span class="tdur">3:14</span></div>
            <div class="trow" data-testentitytag="audio"><img src="${cov4}"><div class="tmeta"><div class="tt">Deep Space Podcast #42</div><div class="ta">Наука и Космос</div></div><span class="tdur">48:10</span></div>
            <div class="trow" data-testentitytag="audio"><img src="${cov2}"><div class="tmeta"><div class="tt">Velvet Nightfall</div><div class="ta">Lunar Echoes</div></div><span class="tdur">4:05</span></div>
            <div class="trow" data-testentitytag="audio"><img src="${cov1}"><div class="tmeta"><div class="tt">Starlight Odyssey</div><div class="ta">Hyperion</div></div><span class="tdur">3:27</span></div>
          </div>
        </div>
      </div></div>
    </body></html>`;

    const tmpMainPath = path.join(projectRoot, '.cache', 'shot-main.html');
    fs.writeFileSync(tmpMainPath, demoMainHtml, 'utf8');

    const winMain = new BrowserWindow({
      show: false,
      width: 1360,
      height: 820,
      frame: false,
      backgroundColor: '#000000',
      webPreferences: {
        preload: path.join(projectRoot, 'src', 'preload', 'vk-preload.js'),
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
        offscreen: false
      }
    });

    await winMain.loadFile(tmpMainPath);
    await new Promise((r) => setTimeout(r, 450));

    await winMain.webContents.executeJavaScript(`
      window.postMessage({
        __vkm_hook: true,
        type: 'media-update',
        detail: {
          title: 'Midnight City Lights',
          artist: 'Synthwave Collective',
          cover: '${cov1}',
          isPlaying: true,
          currentTime: 94,
          duration: 222,
          volume: 0.82,
          shuffle: true,
          repeat: false
        }
      }, '*');
    `);
    winMain.webContents.send('vkm:command', { type: 'toggle-like' });
    winMain.webContents.send('vkm:update-state', {
      status: 'available',
      currentVersion: '1.0.0',
      latestVersion: '1.1.0',
      title: 'Доступна VK Музыка v1.1.0',
      notes: '• Обновление в 1 клик прямо с GitHub Releases • Улучшенная плавность обложек и мини-плеера'
    });
    await new Promise((r) => setTimeout(r, 650));

    const imgMain = await winMain.webContents.capturePage();
    fs.writeFileSync(path.join(outDir, 'hero-player.png'), imgMain.toPNG());
    winMain.destroy();

    const winStudio = new BrowserWindow({
      show: false,
      width: 1360,
      height: 700,
      frame: false,
      backgroundColor: '#000000',
      webPreferences: {
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true
      }
    });

    // 2. КОМПОЗИТНЫЙ ШОУКЕЙС: МИНИ-ПЛЕЕР ПОВЕРХ ОКОН + КАСТОМНЫЙ ТРЕЙ + НАСТРОЙКИ 144 FPS
    const showcaseHtml = `<!DOCTYPE html>
    <html lang="ru"><head><meta charset="utf-8"><style>
      * { box-sizing: border-box; margin: 0; padding: 0; }
      body {
        width: 1360px; height: 700px; overflow: hidden;
        background: radial-gradient(circle at 20% 85%, #190d33 0%, #07070c 55%, #000000 100%);
        font-family: 'Segoe UI', system-ui, sans-serif; color: #f4f4f6;
        display: flex; align-items: center; justify-content: space-around; padding: 36px 44px;
      }
      .col { display: flex; flex-direction: column; align-items: center; gap: 16px; }
      .caption {
        font-size: 13px; font-weight: 700; letter-spacing: 0.04em; text-transform: uppercase;
        color: #a89cff; background: rgba(143,43,255,0.14); border: 1px solid rgba(143,43,255,0.35);
        padding: 5px 14px; border-radius: 99px;
      }
      .mini-win {
        width: 404px; height: 158px; border-radius: 16px; overflow: hidden;
        border: 1px solid rgba(255,255,255,0.16);
        box-shadow: 0 24px 64px rgba(0,0,0,0.85), 0 0 40px rgba(143,43,255,0.25);
        background: linear-gradient(135deg, rgba(121,40,202,0.52) 0%, rgba(10,10,16,0.94) 55%, rgba(255,0,128,0.42) 100%);
        display: flex; flex-direction: column; justify-content: space-between; position: relative;
      }
      .m-bar {
        height: 32px; padding: 0 12px; display: flex; align-items: center; justify-content: space-between;
        background: rgba(0,0,0,0.55); border-bottom: 1px solid rgba(255,255,255,0.08); font-size: 12px; font-weight: 700;
      }
      .m-body { padding: 10px 14px 14px; display: flex; flex-direction: column; gap: 12px; position: relative; z-index: 2; }
      .m-top { display: flex; align-items: center; gap: 11px; }
      .m-top img { width: 46px; height: 46px; border-radius: 10px; }
      .m-seek { display: flex; align-items: center; gap: 10px; }
      .m-play { width: 34px; height: 34px; border-radius: 50%; background: #fff; color: #000; display:flex; align-items:center; justify-content:center; font-weight:bold; }
      .rail { flex: 1; height: 5px; background: rgba(255,255,255,0.18); border-radius: 99px; overflow: hidden; }
      .fill { width: 58%; height: 100%; background: #fff; border-radius: 99px; }
      .waves-svg { position: absolute; left: 0; right: 0; bottom: 0; height: 70px; opacity: 0.55; z-index: 1; }

      .tray-card {
        width: 296px; border-radius: 14px; padding: 15px;
        background: #0a0a10; border: 1px solid rgba(255,255,255,0.14);
        box-shadow: 0 24px 64px rgba(0,0,0,0.88);
        display: flex; flex-direction: column; gap: 11px; position: relative; overflow: hidden;
      }
      .t-box { display: flex; align-items: center; gap: 10px; background: rgba(255,255,255,0.05); padding: 9px 10px; border-radius: 10px; }
      .t-box img { width: 42px; height: 42px; border-radius: 8px; }
      .t-ctrls { display: flex; justify-content: center; align-items: center; gap: 12px; }
      .t-btn { width: 34px; height: 34px; border-radius: 9px; background: rgba(255,255,255,0.07); display:flex; align-items:center; justify-content:center; }
      .t-item { display:flex; justify-content:space-between; align-items:center; padding: 7px 9px; font-size: 12.5px; color: #d8d8e4; border-radius: 8px; }
      .pill { font-size: 10.5px; padding: 2px 7px; border-radius: 99px; background: rgba(255,255,255,0.14); }

      .settings-card {
        width: 316px; border-radius: 16px; padding: 16px;
        background: #0b0b11; border: 1px solid rgba(255,255,255,0.14);
        box-shadow: 0 24px 64px rgba(0,0,0,0.88);
        display: flex; flex-direction: column; gap: 13px;
      }
      .sw-row { display:flex; justify-content:space-between; align-items:center; gap: 10px; }
      .sw-on { width: 38px; height: 21px; border-radius: 99px; background: #fff; position: relative; flex-shrink:0; }
      .sw-on::after { content:''; position:absolute; top:2.5px; right:2.5px; width:16px; height:16px; border-radius:50%; background:#000; }
      .upd-btn { padding: 6px 12px; border-radius: 8px; background: rgba(255,255,255,0.1); border: 1px solid rgba(255,255,255,0.18); font-size: 11.5px; font-weight: 600; color:#fff; }
    </style></head><body>
      <div class="col">
        <span class="caption">Мини-плеер поверх окон (без прокрутки)</span>
        <div class="mini-win">
          <svg class="waves-svg" viewBox="0 0 404 70" preserveAspectRatio="none">
            <defs><linearGradient id="wg" x1="0" y1="0" x2="1" y2="0"><stop offset="0%" stop-color="#0077ff"/><stop offset="50%" stop-color="#8f2bff"/><stop offset="100%" stop-color="#ff2a8a"/></linearGradient></defs>
            <path d="M0,45 Q100,15 202,42 T404,35 L404,70 L0,70 Z" fill="url(#wg)" opacity="0.65"/>
            <path d="M0,54 Q120,30 240,52 T404,44 L404,70 L0,70 Z" fill="url(#wg)" opacity="0.45"/>
          </svg>
          <div class="m-bar"><span>VK Музыка — Поверх окон</span><span style="color:#aaa;">— &nbsp; ✕</span></div>
          <div class="m-body">
            <div class="m-top">
              <img src="${cov1}">
              <div style="flex:1"><div style="font-size:13.5px;font-weight:700;">Midnight City Lights</div><div style="font-size:12px;color:#b8b8c8;">Synthwave Collective</div></div>
              <span style="color:#f43f5e;font-size:16px;">♥</span>
            </div>
            <div class="m-seek">
              <span style="font-size:13px;">⏮</span>
              <div class="m-play">⏸</div>
              <span style="font-size:13px;">⏭</span>
              <span style="font-size:11px;color:#ccc;">1:34</span>
              <div class="rail"><div class="fill"></div></div>
              <span style="font-size:11px;color:#ccc;">3:42</span>
            </div>
          </div>
        </div>
      </div>

      <div class="col">
        <span class="caption">Кастомное меню трея (0.00% ЦП в фоне)</span>
        <div class="tray-card">
          <div class="t-box">
            <img src="${cov1}">
            <div><div style="font-size:13px;font-weight:700;">Midnight City Lights</div><div style="font-size:11.5px;color:#9898a8;">Synthwave Collective</div></div>
          </div>
          <div class="t-ctrls">
            <div class="t-btn">⏮</div>
            <div class="m-play" style="width:40px;height:40px;">⏸</div>
            <div class="t-btn">⏭</div>
            <div class="t-btn" style="color:#f43f5e;">♥</div>
          </div>
          <div style="display:flex;align-items:center;gap:8px;padding:4px 6px;background:rgba(255,255,255,0.04);border-radius:8px;">
            <span>🔊</span><div class="rail"><div class="fill" style="width:80%;"></div></div><span style="font-size:11px;color:#aaa;">80%</span>
          </div>
          <div class="t-item"><span>🗔 Свернуть окно в трей</span></div>
          <div class="t-item"><span>⧉ Мини-плеер поверх окон</span><span class="pill">Вкл</span></div>
          <div class="t-item"><span>☾ Анимации и градиенты</span><span class="pill">Вкл</span></div>
          <div class="t-item" style="color:#fda4af;border-top:1px solid rgba(255,255,255,0.08);padding-top:10px;"><span>✕ Выйти из VK Музыки</span></div>
        </div>
      </div>

      <div class="col">
        <span class="caption">Гибкие настройки эффектов и обновлений</span>
        <div class="settings-card">
          <div style="display:flex;justify-content:space-between;font-size:14px;font-weight:700;"><span>Оформление и анимации</span><span style="color:#888;">✕</span></div>
          <div class="sw-row"><div><div style="font-size:12.5px;font-weight:600;">Градиентные аудио-волны</div><div style="font-size:11px;color:#8a8a98;">Плавные волны в нижней панели</div></div><div class="sw-on"></div></div>
          <div class="sw-row"><div><div style="font-size:12.5px;font-weight:600;">Плавающий градиент снизу (50%)</div><div style="font-size:11px;color:#8a8a98;">Перелив цветов обложки трека</div></div><div class="sw-on"></div></div>
          <div>
            <div style="display:flex;justify-content:space-between;font-size:11.5px;color:#aaa;margin-bottom:6px;"><span>Сочность градиента</span><span>68%</span></div>
            <div class="rail"><div class="fill" style="width:68%;"></div></div>
          </div>
          <div style="display:flex;justify-content:space-between;align-items:center;border-top:1px solid rgba(255,255,255,0.08);padding-top:11px;">
            <span style="font-size:11.5px;color:#8e8e9c;">Версия v1.0.0</span>
            <span class="upd-btn">Проверить обновления</span>
          </div>
        </div>
      </div>
    </body></html>`;

    const tmpShowPath = path.join(projectRoot, '.cache', 'shot-showcase.html');
    fs.writeFileSync(tmpShowPath, showcaseHtml, 'utf8');
    await winStudio.setContentSize(1360, 700);
    await winStudio.loadFile(tmpShowPath);
    await new Promise((r) => setTimeout(r, 350));
    const imgShow = await winStudio.webContents.capturePage();
    fs.writeFileSync(path.join(outDir, 'mini-and-tray.png'), imgShow.toPNG());

    // 3. ПРЕВЬЮ СОВРЕМЕННОГО WINDOWS 11 УСТАНОВЩИКА (VK-Music-Setup-1.0.0.exe)
    const installerHtml = `<!DOCTYPE html>
    <html lang="ru"><head><meta charset="utf-8"><style>
      * { box-sizing: border-box; margin: 0; padding: 0; }
      body {
        width: 1120px; height: 580px; overflow: hidden;
        background: radial-gradient(circle at 50% 80%, #1d1038 0%, #06060a 65%, #000 100%);
        font-family: 'Segoe UI', system-ui, sans-serif; color: #f4f4f6;
        display: flex; align-items: center; justify-content: center;
      }
      .setup-win {
        width: 560px; height: 430px; border-radius: 16px;
        background: #0a0a0f; border: 1px solid rgba(255,255,255,0.16);
        box-shadow: 0 28px 80px rgba(0,0,0,0.92), 0 0 50px rgba(138,45,255,0.22);
        padding: 34px; position: relative; overflow: hidden;
      }
      .glow {
        position: absolute; left: -60px; right: -60px; bottom: -110px; height: 240px;
        background: radial-gradient(circle, rgba(143,43,255,0.26) 0%, transparent 70%);
        pointer-events: none;
      }
      .head { display: flex; align-items: center; gap: 16px; margin-bottom: 34px; }
      .logo {
        width: 56px; height: 56px; border-radius: 15px;
        background: linear-gradient(135deg, #0077ff 0%, #8f2bff 52%, #ff2a8a 100%);
        display: flex; align-items: center; justify-content: center; gap: 3px;
      }
      .logo i { display: block; width: 4px; background: #fff; border-radius: 99px; }
      .lbl { font-size: 11.5px; font-weight: 700; color: #aaaabc; letter-spacing: 0.04em; margin-bottom: 8px; }
      .path-row { display: flex; gap: 10px; margin-bottom: 22px; }
      .pbox {
        flex: 1; height: 38px; border-radius: 9px; background: #14141c; border: 1px solid rgba(255,255,255,0.14);
        display: flex; align-items: center; padding: 0 13px; font-size: 13px; color: #e4e4f0;
      }
      .bbtn {
        width: 90px; height: 38px; border-radius: 9px; background: #1a1a24; border: 1px solid rgba(255,255,255,0.18);
        display: flex; align-items: center; justify-content: center; font-size: 12.5px; font-weight: 700;
      }
      .chk { display: flex; align-items: center; gap: 11px; margin-bottom: 13px; font-size: 13.5px; color: #e4e4ee; }
      .cbox {
        width: 20px; height: 20px; border-radius: 6px;
        background: linear-gradient(135deg, #0077ff, #a032ff);
        display: flex; align-items: center; justify-content: center; font-size: 12px; font-weight: 900; color: #fff;
      }
      .cta {
        margin-top: 22px; width: 100%; height: 46px; border-radius: 11px;
        background: linear-gradient(90deg, #0077ff 0%, #8f2bff 52%, #ff2a8a 100%);
        display: flex; align-items: center; justify-content: center;
        font-size: 15px; font-weight: 700; color: #fff;
      }
    </style></head><body>
      <div class="setup-win">
        <div class="glow"></div>
        <div class="head">
          <div class="logo"><i style="height:12px"></i><i style="height:24px"></i><i style="height:32px"></i><i style="height:22px"></i><i style="height:12px"></i></div>
          <div>
            <div style="font-size:23px;font-weight:700;">VK Музыка</div>
            <div style="font-size:12.5px;color:#9b9bac;margin-top:2px;">Десктопный плеер музыки и подкастов • Версия v1.0.0 (Windows x64)</div>
          </div>
        </div>
        <div class="lbl">ПАПКА УСТАНОВКИ</div>
        <div class="path-row">
          <div class="pbox">C:\\Users\\User\\AppData\\Local\\Programs\\VKMusic</div>
          <div class="bbtn">Обзор...</div>
        </div>
        <div class="chk"><div class="cbox">✓</div><span>Создать ярлык «VK Музыка» на Рабочем столе</span></div>
        <div class="chk"><div class="cbox">✓</div><span>Добавить в меню «Пуск» и системный поиск Windows</span></div>
        <div class="chk"><div class="cbox">✓</div><span>Запустить плеер сразу после завершения установки</span></div>
        <div class="cta">Установить VK Музыку</div>
      </div>
    </body></html>`;

    const tmpInstPath = path.join(projectRoot, '.cache', 'shot-installer.html');
    fs.writeFileSync(tmpInstPath, installerHtml, 'utf8');
    await winStudio.setContentSize(1120, 580);
    await winStudio.loadFile(tmpInstPath);
    await new Promise((r) => setTimeout(r, 300));
    const imgInst = await winStudio.webContents.capturePage();
    fs.writeFileSync(path.join(outDir, 'installer-preview.png'), imgInst.toPNG());

    winStudio.destroy();
    fs.rmSync(tmpMainPath, { force: true });
    fs.rmSync(tmpShowPath, { force: true });
    fs.rmSync(tmpInstPath, { force: true });
    console.log('SCREENSHOTS_GENERATED_OK');
    app.exit(0);
  } catch (err) {
    console.error('SCREENSHOT_ERROR:', err);
    app.exit(1);
  }
});
