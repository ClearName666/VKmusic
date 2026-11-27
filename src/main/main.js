/**
 * Главный процесс Electron (VK Музыка):
 *  - Сверхбыстрое C++ извлечение цветовой палитры из обложки трека (nativeImage 16x16, обход CORS)
 *  - Управление стильным кастомным меню в системном трее (0 МБ ОЗУ в закрытом виде)
 *  - Расширенная блокировка фоновой телеметрии/клипов/историй ВК + 0,00% ЦП в трее
 */
const {
  app,
  BrowserWindow,
  WebContentsView,
  nativeTheme,
  ipcMain,
  session,
  shell,
  dialog,
  nativeImage,
  net
} = require('electron');
const path = require('path');
const fs = require('fs');
const os = require('os');
const {
  NavigationGuard,
  isAuthHost,
  isChallengeUrl,
  VK_SOCIAL_HOSTS,
  ALLOWED_MUSIC_PREFIXES
} = require('./navigation-guard');
const { AppTray } = require('./tray');
const { AppUpdater } = require('./updater');
const { TurboCache } = require('./turbo-cache');

// Точное определение сборки Windows: Windows 10 (build < 22000) vs Windows 11 (build >= 22000)
const WIN_BUILD = parseInt((os.release().split('.')[2] || '0'), 10) || 0;
const IS_WIN11 = process.platform === 'win32' && WIN_BUILD >= 22000;
const IS_WIN10 = process.platform === 'win32' && WIN_BUILD > 0 && WIN_BUILD < 22000;

const appRootDir = app.isPackaged
  ? path.dirname(app.getPath('exe'))
  : path.resolve(__dirname, '..', '..');

// При установке через официальный Windows-инсталлятор (installed.json) данные сессии хранятся в %APPDATA%\VKMusicDesktop
// по стандартам Windows, чтобы автообновление программы никогда не затрагивало вход пользователя!
// В портативном/локальном режиме используется папка user-data внутри папки приложения.
const isInstalledBuild = fs.existsSync(path.join(appRootDir, 'installed.json'));
const portableDataDir = isInstalledBuild
  ? path.join(app.getPath('appData'), 'VKMusicDesktop')
  : path.join(appRootDir, 'user-data');
const sessionDir = path.join(portableDataDir, 'session');
fs.mkdirSync(portableDataDir, { recursive: true });

(function migratePartitionBeforeInit() {
  try {
    const partDir = path.join(portableDataDir, 'Partitions', 'vkmusic');
    const partCookies = path.join(partDir, 'Network', 'Cookies');
    const mainCookies = path.join(sessionDir, 'Network', 'Cookies');
    if (fs.existsSync(partCookies)) {
      const needCopy =
        !fs.existsSync(mainCookies) ||
        fs.statSync(partCookies).mtimeMs > fs.statSync(mainCookies).mtimeMs;
      if (needCopy) {
        for (const sub of ['Network', 'Local Storage', 'Session Storage']) {
          const s = path.join(partDir, sub);
          const d = path.join(sessionDir, sub);
          if (fs.existsSync(s)) fs.cpSync(s, d, { recursive: true, force: true });
        }
      }
    }
  } catch (_) {}
})();

app.setPath('userData', portableDataDir);
app.setPath('sessionData', sessionDir);
app.setAppUserModelId('com.vkmusic.desktop.player');
nativeTheme.themeSource = 'dark';

app.commandLine.appendSwitch(
  'enable-features',
  'HardwareMediaKeyHandling,MediaSessionService,SystemMediaTransportControls,BackForwardCache,CanvasOopRasterization'
);
app.commandLine.appendSwitch(
  'disable-features',
  'Translate,OptimizationHints,MediaRouter,DialMediaRouteProvider,AutofillServerCommunication,CertificateTransparencyComponentUpdater,SpareRendererForSitePerProcess'
);
// Увеличенный быстрый SSD-кэш (до 1 ГБ для обложек/баннеров/скриптов и 512 МБ для аудио-треков — 0 МБ нагрузки на ОЗУ!)
app.commandLine.appendSwitch('disk-cache-size', '1073741824');
app.commandLine.appendSwitch('media-cache-size', '536870912');
app.commandLine.appendSwitch('enable-gpu-rasterization');
app.commandLine.appendSwitch('enable-zero-copy');
app.commandLine.appendSwitch('high-dpi-support', '1');
app.commandLine.appendSwitch('renderer-process-limit', '1');
app.commandLine.appendSwitch('disable-Speech-api');

const STATE_FILE = path.join(portableDataDir, 'app-state.json');
const IS_SMOKE_TEST = process.argv.includes('--smoke-test');
const CHROME_USER_AGENT =
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36';

const AUTH_COOKIE_NAMES = new Set([
  'remixsid',
  'remixnsid',
  'remixdsid',
  'remixstlid',
  'remixluas2',
  'p',
  'l',
  's',
  'h'
]);

let mainWindow = null;
let challengeWindow = null;
let appTray = null;
let appUpdater = null;
let turboCache = null;
let isQuitting = false;
let shuttingDown = false;
let isMiniMode = false;
let lastThumbarPlaying = null;
let flushTimer = null;
const rewrittenCookies = new Set();
const paletteCache = new Map();

function loadSavedState() {
  try {
    if (fs.existsSync(STATE_FILE)) {
      return JSON.parse(fs.readFileSync(STATE_FILE, 'utf8')) || {};
    }
  } catch (_) {}
  return {};
}

function saveAppState(patch) {
  try {
    const cur = loadSavedState();
    const next = { ...cur, ...patch };
    fs.writeFileSync(STATE_FILE, JSON.stringify(next, null, 2), 'utf8');
  } catch (_) {}
}

const savedState = loadSavedState();
let normalBounds = savedState.bounds || { width: 1260, height: 820 };
const navGuard = new NavigationGuard(savedState.userId || null);

const gotLock = app.requestSingleInstanceLock();
if (!gotLock) {
  app.exit(0);
} else {
  app.on('second-instance', () => {
    restoreFromTrayMode();
  });
}

function getVkSession() {
  return session.defaultSession;
}

async function flushVkCookiesNow() {
  try {
    await getVkSession().cookies.flushStore();
  } catch (_) {}
}

function scheduleCookieFlush() {
  clearTimeout(flushTimer);
  flushTimer = setTimeout(() => {
    flushVkCookiesNow();
  }, 800);
}

// Сверхбыстрое извлечение 3 насыщенных цветов из обложки трека в C++ (nativeImage 16x16)
function extractVibrantPaletteFromBuffer(buf) {
  const img = nativeImage.createFromBuffer(buf);
  if (img.isEmpty()) return null;
  const small = img.resize({ width: 16, height: 16, quality: 'good' });
  const bmp = small.toBitmap(); // BGRA
  const candidates = [];

  for (let i = 0; i < bmp.length; i += 4) {
    const b = bmp[i];
    const g = bmp[i + 1];
    const r = bmp[i + 2];
    const max = Math.max(r, g, b);
    const min = Math.min(r, g, b);
    const sat = max === 0 ? 0 : (max - min) / max;
    const lum = (r + g + b) / 3;
    if (lum > 24 && lum < 238) {
      candidates.push({ r, g, b, score: sat * 1.6 + (lum / 255) * 0.4 });
    }
  }

  if (candidates.length < 3) {
    return [[110, 65, 255], [0, 175, 255], [255, 50, 145]];
  }

  candidates.sort((a, b) => b.score - a.score);
  const picked = [[candidates[0].r, candidates[0].g, candidates[0].b]];

  for (const c of candidates) {
    if (picked.length >= 3) break;
    const distinct = picked.every(
      (p) => Math.hypot(p[0] - c.r, p[1] - c.g, p[2] - c.b) > 58
    );
    if (distinct) picked.push([c.r, c.g, c.b]);
  }

  while (picked.length < 3) {
    const base = picked[0];
    picked.push([
      Math.min(255, Math.round(base[0] * 0.75 + 55)),
      Math.min(255, Math.round(base[1] * 0.8 + 30)),
      Math.min(255, Math.round(base[2] * 0.9 + 45))
    ]);
  }

  // Усиливаем сочность и яркость цветов обложки, чтобы градиент выглядел насыщенно на черном фоне
  return picked.map(([r, g, b]) => {
    const avg = (r + g + b) / 3;
    let nr = avg + (r - avg) * 1.65;
    let ng = avg + (g - avg) * 1.65;
    let nb = avg + (b - avg) * 1.65;
    const peak = Math.max(nr, ng, nb, 1);
    if (peak < 165) {
      const lift = 165 / peak;
      nr *= lift;
      ng *= lift;
      nb *= lift;
    }
    return [
      Math.max(20, Math.min(255, Math.round(nr))),
      Math.max(20, Math.min(255, Math.round(ng))),
      Math.max(20, Math.min(255, Math.round(nb)))
    ];
  });
}

async function shutdownApplication() {
  if (shuttingDown) return;
  shuttingDown = true;
  isQuitting = true;
  clearTimeout(flushTimer);

  setTimeout(() => {
    app.exit(0);
  }, 450);

  try {
    if (!isMiniMode && mainWindow && !mainWindow.isDestroyed() && !mainWindow.isMaximized()) {
      saveAppState({ bounds: mainWindow.getBounds() });
    }
  } catch (_) {}

  try {
    closeInAppChallengeModal(false);
  } catch (_) {}

  try {
    if (appTray) {
      appTray.destroy();
      appTray = null;
    }
  } catch (_) {}

  await Promise.race([
    flushVkCookiesNow(),
    new Promise((resolve) => setTimeout(resolve, 300))
  ]);

  try {
    for (const win of BrowserWindow.getAllWindows()) {
      if (!win.isDestroyed()) win.destroy();
    }
  } catch (_) {}

  app.exit(0);
}

function createTinyGlyphImage(drawFn) {
  const size = 16;
  const rgba = Buffer.alloc(size * size * 4, 0);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      if (drawFn(x, y)) {
        const i = (y * size + x) * 4;
        rgba[i] = 255;
        rgba[i + 1] = 255;
        rgba[i + 2] = 255;
        rgba[i + 3] = 255;
      }
    }
  }
  return nativeImage.createFromBitmap(rgba, { width: size, height: size });
}

const thumbarIcons = { prev: null, play: null, pause: null, next: null };

function ensureThumbarIcons() {
  if (thumbarIcons.play) return;
  thumbarIcons.prev = createTinyGlyphImage((x, y) =>
    (x >= 3 && x <= 4 && y >= 3 && y <= 12) ||
    (x >= 5 && x <= 12 && Math.abs(y - 7.5) <= (x - 4) * 0.65)
  );
  thumbarIcons.play = createTinyGlyphImage((x, y) =>
    x >= 4 && x <= 13 && Math.abs(y - 7.5) <= (13 - x) * 0.62
  );
  thumbarIcons.pause = createTinyGlyphImage((x, y) =>
    ((x >= 4 && x <= 6) || (x >= 9 && x <= 11)) && y >= 3 && y <= 12
  );
  thumbarIcons.next = createTinyGlyphImage((x, y) =>
    (x >= 11 && x <= 12 && y >= 3 && y <= 12) ||
    (x >= 3 && x <= 10 && Math.abs(y - 7.5) <= (11 - x) * 0.65)
  );
}

function updateWindowsThumbar(isPlaying) {
  if (!mainWindow || mainWindow.isDestroyed() || IS_SMOKE_TEST) return;
  if (lastThumbarPlaying === isPlaying) return;
  lastThumbarPlaying = isPlaying;
  ensureThumbarIcons();

  try {
    mainWindow.setThumbarButtons([
      { tooltip: 'Предыдущий трек', icon: thumbarIcons.prev, click: () => sendPlayerCmd({ type: 'prev' }) },
      {
        tooltip: isPlaying ? 'Пауза' : 'Воспроизвести',
        icon: isPlaying ? thumbarIcons.pause : thumbarIcons.play,
        click: () => sendPlayerCmd({ type: 'toggle-play' })
      },
      { tooltip: 'Следующий трек', icon: thumbarIcons.next, click: () => sendPlayerCmd({ type: 'next' }) }
    ]);
  } catch (_) {}
}

function sendPlayerCmd(cmdObj) {
  if (mainWindow && !mainWindow.isDestroyed()) {
    mainWindow.webContents.send('vkm:command', cmdObj);
  }
}

async function checkVkAuthenticated() {
  try {
    const ses = getVkSession();
    const [cookiesRu, cookiesCom] = await Promise.all([
      ses.cookies.get({ domain: 'vk.ru' }),
      ses.cookies.get({ domain: 'vk.com' })
    ]);
    return [...cookiesRu, ...cookiesCom].some(
      (c) =>
        (c.name === 'remixsid' || c.name === 'remixnsid' || c.name === 'remixdsid') &&
        c.value &&
        c.value !== 'DELETED' &&
        c.value.length > 10
    );
  } catch (_) {
    return false;
  }
}

function setupPersistentLeanSession() {
  const ses = getVkSession();
  ses.setUserAgent(CHROME_USER_AGENT);
  ses.clearStorageData({ storages: ['serviceworkers'] }).catch(() => {});

  // Сразу задаем системные куки темной темы ВКонтакте, чтобы даже на чистой установке ВК отдавал темную цветовую схему!
  const oneYear = Math.floor(Date.now() / 1000) + 365 * 24 * 3600;
  for (const [url, domain] of [['https://vk.ru/', '.vk.ru'], ['https://vk.com/', '.vk.com']]) {
    ses.cookies.set({ url, domain, name: 'remixdark_color_scheme', value: '1', path: '/', secure: true, expirationDate: oneYear }).catch(() => {});
    ses.cookies.set({ url, domain, name: 'remixcolor_scheme_mode', value: 'dark', path: '/', secure: true, expirationDate: oneYear }).catch(() => {});
  }

  ses.cookies.on('changed', async (_event, cookie, _cause, removed) => {
    if (removed || !cookie) return;
    scheduleCookieFlush();

    const dom = (cookie.domain || '').toLowerCase();
    const isVkDomain = dom.includes('vk.ru') || dom.includes('vk.com');
    if (!isVkDomain) return;

    if (cookie.session && AUTH_COOKIE_NAMES.has(cookie.name) && cookie.value && cookie.value !== 'DELETED') {
      const key = `${cookie.domain}|${cookie.name}|${cookie.value}`;
      if (rewrittenCookies.has(key)) return;
      rewrittenCookies.add(key);

      const cleanHost = cookie.domain.startsWith('.') ? cookie.domain.slice(1) : cookie.domain;
      const scheme = cookie.secure ? 'https://' : 'http://';
      const url = `${scheme}${cleanHost}${cookie.path || '/'}`;
      const oneYearLater = Math.floor(Date.now() / 1000) + 365 * 24 * 3600;

      try {
        await ses.cookies.set({
          url,
          name: cookie.name,
          value: cookie.value,
          domain: cookie.domain,
          path: cookie.path || '/',
          secure: cookie.secure,
          httpOnly: cookie.httpOnly,
          sameSite: cookie.sameSite || 'unspecified',
          expirationDate: oneYearLater
        });
        scheduleCookieFlush();
      } catch (_) {}
    }
  });

  // Расширенная блокировка фоновых сервисов, телеметрии, клипов, историй и рекламы ВК
  try {
    ses.webRequest.onBeforeRequest(
      {
        urls: [
          '*://ad.mail.ru/*',
          '*://target.my.com/*',
          '*://*.mradx.net/*',
          '*://top-fwz1.mail.ru/*',
          '*://an.yandex.ru/*',
          '*://mc.yandex.ru/*',
          '*://stats.vk-portal.net/*',
          '*://vk.ru/ads_rotate.php*',
          '*://vk.com/ads_rotate.php*',
          '*://vk.ru/al_ad.php*',
          '*://vk.com/al_ad.php*',
          '*://vk.ru/al_im.php*',
          '*://vk.com/al_im.php*',
          '*://vk.ru/al_notifier.php*',
          '*://vk.com/al_notifier.php*',
          '*://vk.ru/al_stories.php*',
          '*://vk.ru/al_clips.php*',
          '*://vk.ru/al_video.php*',
          '*://vk.ru/wkview.php*',
          '*://vk.ru/sw.js*',
          '*://vk.com/sw.js*',
          '*://*.vkuservideo.net/*',
          '*://*/*lottie*.json*'
        ]
      },
      (_details, callback) => {
        callback({ cancel: true });
      }
    );
  } catch (_) {}
}

function setWindowPowerMode(isBackground, traySleep = false) {
  if (!mainWindow || mainWindow.isDestroyed()) return;
  try {
    mainWindow.webContents.setFrameRate(isBackground ? 1 : 60);
    mainWindow.webContents.send('vkm:visibility', { hidden: isBackground, traySleep });
  } catch (_) {}
}

function enterTrayBackgroundMode() {
  if (!mainWindow || mainWindow.isDestroyed() || shuttingDown) return;
  try {
    if (!isMiniMode && !mainWindow.isMaximized()) {
      saveAppState({ bounds: mainWindow.getBounds() });
    }
  } catch (_) {}
  flushVkCookiesNow();
  setWindowPowerMode(true, true);
  mainWindow.setSkipTaskbar(true);
  mainWindow.hide();
  if (appTray) appTray.updateState({ windowVisible: false });
}

function restoreFromTrayMode() {
  if (!mainWindow || mainWindow.isDestroyed() || shuttingDown) return;
  setWindowPowerMode(false, false);
  mainWindow.setSkipTaskbar(false);
  mainWindow.show();
  if (mainWindow.isMinimized()) mainWindow.restore();
  mainWindow.focus();
  lastThumbarPlaying = null;
  updateWindowsThumbar(appTray ? appTray.state.isPlaying : false);
  if (appTray) appTray.updateState({ windowVisible: true });
}

function isMusicSessionUrl(rawUrl) {
  if (!rawUrl) return false;
  try {
    const u = new URL(rawUrl);
    const h = u.hostname.toLowerCase();
    const p = (u.pathname || '').toLowerCase();
    return VK_SOCIAL_HOSTS.has(h) && ALLOWED_MUSIC_PREFIXES.some((pref) => p.startsWith(pref));
  } catch (_) {
    return false;
  }
}

function layoutEmbeddedChallengeView() {
  if (!challengeWindow || !mainWindow || mainWindow.isDestroyed()) return;
  try {
    const [winW, winH] = mainWindow.getContentSize();
    const cardW = Math.min(448, Math.max(320, winW - 32));
    const cardH = Math.min(486, Math.max(320, winH - 128));
    const x = Math.max(16, Math.round((winW - cardW) / 2));
    const y = 108;
    challengeWindow.setBounds({ x, y, width: cardW, height: cardH });
  } catch (_) {}
}

function closeInAppChallengeModal(completed = false) {
  if (challengeWindow) {
    try {
      if (mainWindow && !mainWindow.isDestroyed() && mainWindow.contentView) {
        mainWindow.contentView.removeChildView(challengeWindow);
      }
    } catch (_) {}
    try {
      if (challengeWindow.webContents && !challengeWindow.webContents.isDestroyed()) {
        challengeWindow.webContents.close();
      }
    } catch (_) {}
    challengeWindow = null;
  }

  if (mainWindow && !mainWindow.isDestroyed()) {
    mainWindow.webContents.send('vkm:challenge-modal', { open: false });
    if (completed) {
      mainWindow.webContents.send('vkm:challenge-completed');
    }
  }
}

/**
 * Встраивает плашку «Подтвердите, что вы не робот» СТРОГО ВНУТРИ интерфейса приложения (через WebContentsView поверх плеера):
 *  - Никакие отдельные окна Windows не выскакивают наружу!
 *  - Музыка продолжает играть, а цепочка из 1, 2 и более проверок проходит прямо внутри темной карточки плеера.
 */
function openChallengePopupWindow(challengeUrl) {
  if (!challengeUrl || shuttingDown || !mainWindow || mainWindow.isDestroyed()) return;

  if (!mainWindow.isVisible()) {
    restoreFromTrayMode();
  }

  if (challengeWindow && challengeWindow.webContents && !challengeWindow.webContents.isDestroyed()) {
    challengeWindow.webContents.loadURL(challengeUrl);
    layoutEmbeddedChallengeView();
    mainWindow.webContents.send('vkm:challenge-modal', { open: true });
    return;
  }

  challengeWindow = new WebContentsView({
    webPreferences: {
      preload: path.join(__dirname, '..', 'preload', 'vk-preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      spellcheck: false
    }
  });

  try {
    challengeWindow.setBackgroundColor('#0d0d14');
    if (typeof challengeWindow.setBorderRadius === 'function') {
      challengeWindow.setBorderRadius(18);
    }
  } catch (_) {}

  challengeWindow.webContents.setUserAgent(CHROME_USER_AGENT);

  const handlePostChallengeUrl = async (event, nextUrl, isMainFrame) => {
    if (isMainFrame === false) return;
    try {
      const parsed = new URL(nextUrl);
      const host = parsed.hostname.toLowerCase();
      const lowerPath = (parsed.pathname || '').toLowerCase();

      if (
        isChallengeUrl(nextUrl) ||
        isAuthHost(host) ||
        lowerPath.startsWith('/login') ||
        lowerPath.startsWith('/auth') ||
        lowerPath.startsWith('/restore')
      ) {
        return;
      }

      if (VK_SOCIAL_HOSTS.has(host)) {
        if (event && typeof event.preventDefault === 'function') {
          event.preventDefault();
        }
        await flushVkCookiesNow();
        closeInAppChallengeModal(true);
      }
    } catch (_) {}
  };

  challengeWindow.webContents.on('will-navigate', (event, nextUrl) => {
    handlePostChallengeUrl(event, nextUrl, true);
  });
  challengeWindow.webContents.on('did-redirect-navigation', (event, nextUrl, _isInPlace, isMainFrame) => {
    handlePostChallengeUrl(event, nextUrl, isMainFrame);
  });
  challengeWindow.webContents.on('did-navigate', (_e, nextUrl) => {
    handlePostChallengeUrl(null, nextUrl, true);
  });

  mainWindow.contentView.addChildView(challengeWindow);
  layoutEmbeddedChallengeView();
  mainWindow.webContents.send('vkm:challenge-modal', { open: true });
  challengeWindow.webContents.loadURL(challengeUrl);
}

async function createMainWindow() {
  const iconPath = path.join(__dirname, '..', '..', 'assets', 'icon.ico');
  const isAuth = await checkVkAuthenticated();
  const startUrl = navGuard.getStartupUrl(isAuth);

  mainWindow = new BrowserWindow({
    width: normalBounds.width,
    height: normalBounds.height,
    minWidth: 480,
    minHeight: 420,
    frame: false,
    hasShadow: true,
    roundedCorners: IS_WIN11,
    backgroundColor: '#000000',
    icon: iconPath,
    title: 'VK Музыка',
    show: false,
    webPreferences: {
      preload: path.join(__dirname, '..', 'preload', 'vk-preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      spellcheck: false,
      backgroundThrottling: true
    }
  });

  mainWindow.webContents.setUserAgent(CHROME_USER_AGENT);

  mainWindow.webContents.setWindowOpenHandler(({ url }) => {
    try {
      const parsed = new URL(url);
      const host = parsed.hostname.toLowerCase();
      const inMusicSession = isMusicSessionUrl(mainWindow.webContents.getURL());

      // Все проверки «Вы не робот» открываются СТРОГО внутри главного окна плеера (никаких внешних окон!)
      if (isChallengeUrl(url)) {
        if (inMusicSession) openChallengePopupWindow(url);
        else mainWindow.webContents.loadURL(url);
        return { action: 'deny' };
      }

      if (
        isAuthHost(host) ||
        parsed.pathname.startsWith('/login') ||
        parsed.pathname.startsWith('/auth')
      ) {
        // Во время входа на vk.ru/login открываем VK ID прямо в основном окне с темным дизайном, без второго окна!
        if (!inMusicSession && (host.includes('vk.ru') || host.includes('vk.com'))) {
          mainWindow.webContents.loadURL(url);
          return { action: 'deny' };
        }
        return {
          action: 'allow',
          overrideBrowserWindowOptions: {
            width: 480,
            height: 580,
            parent: mainWindow,
            frame: false,
            modal: false,
            autoHideMenuBar: true,
            backgroundColor: '#000000',
            icon: iconPath,
            title: 'VK Музыка — Авторизация',
            webPreferences: {
              preload: path.join(__dirname, '..', 'preload', 'vk-preload.js'),
              nodeIntegration: false,
              contextIsolation: true,
              sandbox: true
            }
          }
        };
      }

      const decision = navGuard.evaluateUrl(url, true, { inMusicSession: true });
      if (decision.action === 'allow' && decision.mode === 'music') {
        mainWindow.webContents.loadURL(url);
      }
    } catch (_) {}
    return { action: 'deny' };
  });

  // СИНХРОННЫЙ перехват навигации (event.preventDefault в Electron работает ТОЛЬКО синхронно до любых await!):
  // 1) Пока пользователь еще НЕ вошел в музыкальный раздел (!inMusicSession), пропускаем ВСЕ редиректы входа
  //    (id.vk.ru -> login.vk.ru -> vk.ru/feed), чтобы браузер гарантированно принял HTTP-заголовки Set-Cookie!
  // 2) Когда пользователь УЖЕ слушает музыку (inMusicSession === true), синхронно перехватываем проверки «Вы не робот»
  //    во всплывающее окно и блокируем уход в ленту/мессенджер!
  mainWindow.webContents.on('will-navigate', (event, url) => {
    const currentUrl = mainWindow.webContents.getURL();
    const inMusicSession = isMusicSessionUrl(currentUrl);

    if (!inMusicSession) {
      try {
        const parsed = new URL(url);
        if (parsed.protocol !== 'https:' && parsed.protocol !== 'http:') {
          event.preventDefault();
        }
      } catch (_) {
        event.preventDefault();
      }
      return;
    }

    const decision = navGuard.evaluateUrl(url, true, { inMusicSession: true });
    if (navGuard.knownUserId) saveAppState({ userId: navGuard.knownUserId });

    if (decision.action === 'challenge-popup') {
      event.preventDefault();
      openChallengePopupWindow(decision.target);
      return;
    }

    if (decision.action === 'block') {
      event.preventDefault();
      return;
    }

    if (decision.action === 'redirect-music') {
      event.preventDefault();
      mainWindow.webContents.loadURL(decision.target);
    }
  });

  // Обработка ЗАВЕРШИВШИХСЯ переходов (когда все куки входа Set-Cookie от ВК уже получены и записаны в сессию!):
  // Как только вход через QR / VK ID завершился и ВК перенаправил на /feed или /, мгновенно открываем личную Музыку!
  const handlePostAuthLanding = async (url) => {
    if (!mainWindow || mainWindow.isDestroyed()) return;
    const uidFromUrl = navGuard.extractUserIdFromUrl(url);
    if (uidFromUrl) saveAppState({ userId: uidFromUrl });
    scheduleCookieFlush();

    if (isChallengeUrl(url) || isMusicSessionUrl(url)) return;

    try {
      const parsed = new URL(url);
      const host = parsed.hostname.toLowerCase();
      if (!VK_SOCIAL_HOSTS.has(host)) return;

      const authed = await checkVkAuthenticated();
      if (!authed) return;

      // Пытаемся сразу считать числовой ID пользователя из window.vk.id на странице ВК после входа
      if (!navGuard.knownUserId) {
        try {
          const pageVkId = await mainWindow.webContents.executeJavaScript(
            '(window.vk && window.vk.id && Number(window.vk.id) > 0) ? String(window.vk.id) : ""'
          );
          if (pageVkId && navGuard.setKnownUserId(pageVkId)) {
            saveAppState({ userId: pageVkId });
          }
        } catch (_) {}
      }

      await flushVkCookiesNow();
      const targetMusicUrl = navGuard.getMusicHomeUrl();
      if (mainWindow && !mainWindow.isDestroyed() && mainWindow.webContents.getURL() !== targetMusicUrl) {
        mainWindow.webContents.loadURL(targetMusicUrl);
      }
    } catch (_) {}
  };

  mainWindow.webContents.on('did-navigate-in-page', (_event, url, isMainFrame) => {
    if (!isMainFrame) return;
    handlePostAuthLanding(url);
  });

  mainWindow.webContents.on('did-navigate', (_event, url) => {
    handlePostAuthLanding(url);
  });

  let windowShownOnce = false;
  const showCleanMainWindowOnce = () => {
    if (windowShownOnce || IS_SMOKE_TEST || shuttingDown || !mainWindow || mainWindow.isDestroyed()) return;
    windowShownOnce = true;
    mainWindow.show();
    updateWindowsThumbar(false);
  };

  // Показываем окно только после первичной отрисовки черного интерфейса (или через 450 мс офлайн), исключая стартовую вспышку!
  const fallbackShowTimer = !IS_SMOKE_TEST ? setTimeout(showCleanMainWindowOnce, 450) : null;

  mainWindow.once('ready-to-show', () => {
    if (fallbackShowTimer) clearTimeout(fallbackShowTimer);
    if (IS_SMOKE_TEST) {
      console.log('SMOKE_TEST_READY');
      enterTrayBackgroundMode();
      setTimeout(async () => {
        const metrics = app.getAppMetrics();
        const totalMb = metrics.reduce((sum, m) => sum + (m.memory.workingSetSize || 0), 0) / 1024;
        const totalCpu = metrics.reduce((sum, m) => sum + (m.cpu.percentCPUUsage || 0), 0);
        console.log(`TRAY_METRICS: processes=${metrics.length}, ramMB=${totalMb.toFixed(1)}, trayCpuPct=${totalCpu.toFixed(2)}`);
        console.log('SMOKE_TEST_TRAY_QUIT');
        await shutdownApplication();
      }, 4000);
    } else {
      showCleanMainWindowOnce();
    }
  });

  mainWindow.on('resize', () => {
    layoutEmbeddedChallengeView();
  });

  mainWindow.on('minimize', () => {
    flushVkCookiesNow();
    setWindowPowerMode(true, false);
  });
  mainWindow.on('hide', () => {
    flushVkCookiesNow();
    setWindowPowerMode(true, true);
  });
  mainWindow.on('restore', () => setWindowPowerMode(false, false));
  mainWindow.on('show', () => {
    setWindowPowerMode(false, false);
    mainWindow.setSkipTaskbar(false);
    lastThumbarPlaying = null;
    updateWindowsThumbar(appTray ? appTray.state.isPlaying : false);
  });

  // Автоматическое восстановление, если рендер-процесс когда-либо перезапустится ОС или драйвером
  mainWindow.webContents.on('render-process-gone', (_event, details) => {
    if (!shuttingDown && details && details.reason !== 'clean-exit') {
      try {
        mainWindow.webContents.reload();
      } catch (_) {}
    }
  });

  mainWindow.webContents.on('will-prevent-unload', (event) => {
    event.preventDefault();
  });

  mainWindow.webContents.on('before-input-event', (event, input) => {
    if (input.alt && input.key === 'F4' && !shuttingDown) {
      event.preventDefault();
      enterTrayBackgroundMode();
    }
  });

  mainWindow.on('close', (e) => {
    if (!shuttingDown) {
      e.preventDefault();
      enterTrayBackgroundMode();
    }
  });

  mainWindow.loadURL(startUrl);
}

function toggleMiniPlayerMode() {
  if (!mainWindow || mainWindow.isDestroyed()) return;
  if (!mainWindow.isVisible()) restoreFromTrayMode();

  isMiniMode = !isMiniMode;
  if (isMiniMode) {
    if (mainWindow.isMaximized()) mainWindow.unmaximize();
    normalBounds = mainWindow.getBounds();
    mainWindow.setResizable(true);
    mainWindow.setMinimumSize(400, 154);
    mainWindow.setAlwaysOnTop(true, 'floating');
    mainWindow.setBounds({
      width: 404,
      height: 156,
      x: normalBounds.x + Math.max(0, normalBounds.width - 424),
      y: normalBounds.y + 40
    });
    mainWindow.setResizable(false);
  } else {
    mainWindow.setResizable(true);
    mainWindow.setAlwaysOnTop(false);
    mainWindow.setMinimumSize(480, 420);
    mainWindow.setBounds(normalBounds);
  }

  mainWindow.webContents.send('vkm:mini-mode', isMiniMode);
  if (appTray) appTray.updateState({ isMiniMode });
}

function setupIpcHandlers() {
  const vkCleanCssPath = path.join(__dirname, '..', 'renderer', 'styles', 'vk-clean.css');
  const shellCssPath = path.join(__dirname, '..', 'renderer', 'styles', 'shell.css');
  const vkMediaHookPath = path.join(__dirname, '..', 'preload', 'vk-media-hook.js');

  const cachedAssets = {
    appVersion: app.getVersion() || '1.1.0',
    isWin10: IS_WIN10,
    isWin11: IS_WIN11,
    vkCleanCss: fs.readFileSync(vkCleanCssPath, 'utf8'),
    shellCss: fs.readFileSync(shellCssPath, 'utf8'),
    hookJs: fs.readFileSync(vkMediaHookPath, 'utf8')
  };

  ipcMain.on('get-vk-assets-sync', (event) => {
    event.returnValue = cachedAssets;
  });

  ipcMain.handle('vkm:get-cache-stats', async () => {
    if (!turboCache) return { bytes: 0, formatted: '0.0 МБ' };
    return turboCache.getCacheStats();
  });

  ipcMain.handle('vkm:clear-cache', async () => {
    paletteCache.clear();
    if (!turboCache) return { ok: true, bytes: 0, formatted: '0.0 МБ' };
    return turboCache.clearAllCaches();
  });

  ipcMain.on('vkm:check-updates', () => {
    if (appUpdater) {
      appUpdater.checkForUpdates({ manual: true });
    }
  });

  ipcMain.on('vkm:install-update', () => {
    if (appUpdater) {
      appUpdater.downloadAndInstall();
    }
  });

  ipcMain.on('vkm:close-challenge-modal', () => {
    closeInAppChallengeModal(false);
  });

  ipcMain.handle('sample-cover-colors', async (_e, coverUrl) => {
    if (!coverUrl || typeof coverUrl !== 'string') return null;
    if (paletteCache.has(coverUrl)) return paletteCache.get(coverUrl);
    if (turboCache) {
      const diskHit = turboCache.getPalette(coverUrl);
      if (diskHit) {
        paletteCache.set(coverUrl, diskHit);
        return diskHit;
      }
    }
    try {
      const resp = await net.fetch(coverUrl);
      if (!resp.ok) return null;
      const ab = await resp.arrayBuffer();
      const colors = extractVibrantPaletteFromBuffer(Buffer.from(ab));
      if (colors) {
        if (paletteCache.size > 120) paletteCache.clear();
        paletteCache.set(coverUrl, colors);
        if (turboCache) turboCache.setPalette(coverUrl, colors);
      }
      return colors;
    } catch (_) {
      return null;
    }
  });

  ipcMain.handle('tray-get-state', () => {
    if (!appTray) return {};
    return {
      ...appTray.state,
      windowVisible: mainWindow && !mainWindow.isDestroyed() ? mainWindow.isVisible() : false
    };
  });

  ipcMain.on('tray-menu-action', (_e, { action, value }) => {
    switch (action) {
      case 'prev':
      case 'toggle-play':
      case 'next':
      case 'toggle-like':
        sendPlayerCmd({ type: action });
        break;
      case 'set-volume':
        sendPlayerCmd({ type: 'set-volume', volume: value });
        if (appTray) appTray.updateState({ volume: value });
        break;
      case 'toggle-window':
        if (appTray) appTray.closePopup();
        if (mainWindow && mainWindow.isVisible()) enterTrayBackgroundMode();
        else restoreFromTrayMode();
        break;
      case 'toggle-mini':
        if (appTray) appTray.closePopup();
        toggleMiniPlayerMode();
        break;
      case 'toggle-fx':
        sendPlayerCmd({ type: 'toggle-fx' });
        break;
      case 'close-menu':
        if (appTray) appTray.closePopup();
        break;
      case 'quit':
        if (appTray) appTray.closePopup();
        shutdownApplication();
        break;
    }
  });

  ipcMain.on('set-known-uid', (_e, uid) => {
    if (navGuard.setKnownUserId(uid)) {
      saveAppState({ userId: String(uid) });
      scheduleCookieFlush();
    }
  });

  ipcMain.on('sync-media-main', (_e, state) => {
    if (!state) return;
    if (appTray) appTray.updateState(state);
    if (typeof state.isPlaying === 'boolean') {
      updateWindowsThumbar(state.isPlaying);
    }
  });

  ipcMain.on('nav-history-action', (_e, action) => {
    if (!mainWindow || mainWindow.isDestroyed()) return;
    const wc = mainWindow.webContents;
    if (action === 'back' && wc.navigationHistory.canGoBack()) wc.navigationHistory.goBack();
    else if (action === 'forward' && wc.navigationHistory.canGoForward()) wc.navigationHistory.goForward();
    else if (action === 'reload') wc.reload();
  });

  ipcMain.on('window-control', (_e, action) => {
    if (!mainWindow || mainWindow.isDestroyed()) return;
    switch (action) {
      case 'minimize':
        mainWindow.minimize();
        break;
      case 'maximize':
        if (isMiniMode) toggleMiniPlayerMode();
        else if (mainWindow.isMaximized()) mainWindow.unmaximize();
        else mainWindow.maximize();
        break;
      case 'hide-to-tray':
        enterTrayBackgroundMode();
        break;
      case 'quit':
        shutdownApplication();
        break;
      case 'toggle-mini':
        toggleMiniPlayerMode();
        break;
    }
  });

  ipcMain.handle('logout-vk', async () => {
    const ses = getVkSession();
    rewrittenCookies.clear();
    await ses.clearStorageData({
      storages: ['cookies', 'localstorage', 'sessionstorage', 'indexdb', 'serviceworkers']
    });
    await flushVkCookiesNow();
    navGuard.knownUserId = null;
    saveAppState({ userId: null });
    if (mainWindow && !mainWindow.isDestroyed()) {
      mainWindow.webContents.loadURL('https://vk.ru/login');
    }
    return true;
  });

  ipcMain.handle('create-desktop-shortcut', async () => {
    const { response } = await dialog.showMessageBox(mainWindow, {
      type: 'question',
      buttons: ['Создать ярлык', 'Отмена'],
      defaultId: 0,
      cancelId: 1,
      title: 'Ярлык на рабочем столе',
      message: 'Создать ярлык «VK Музыка» на вашем Рабочем столе Windows?'
    });

    if (response !== 0) return { created: false };

    const desktopDir = app.getPath('desktop');
    const shortcutPath = path.join(desktopDir, 'VK Музыка.lnk');
    const iconPath = path.join(__dirname, '..', '..', 'assets', 'icon.ico');
    const distExe = path.join(appRootDir, 'dist', 'VK Music-win32-x64', 'VK Music.exe');
    const targetExe = app.isPackaged
      ? process.execPath
      : fs.existsSync(distExe)
        ? distExe
        : process.execPath;
    const args = !app.isPackaged && targetExe === process.execPath ? `"${appRootDir}"` : '';

    const ok = shell.writeShortcutLink(shortcutPath, 'create', {
      target: targetExe,
      args,
      cwd: path.dirname(targetExe),
      description: 'VK Музыка — Плеер музыки и подкастов',
      icon: iconPath,
      iconIndex: 0
    });

    return { created: ok, shortcutPath };
  });
}

app.whenReady().then(async () => {
  turboCache = new TurboCache({
    portableDataDir,
    sessionDir,
    getSession: getVkSession
  });
  setupPersistentLeanSession();
  turboCache.installNetworkAccelerator();
  setupIpcHandlers();
  await createMainWindow();

  appTray = new AppTray({
    isMainWindowVisible: () => mainWindow && !mainWindow.isDestroyed() && mainWindow.isVisible(),
    onToggleWindow: () => {
      if (!mainWindow || mainWindow.isDestroyed()) return;
      if (mainWindow.isVisible()) enterTrayBackgroundMode();
      else restoreFromTrayMode();
    }
  });

  appUpdater = new AppUpdater({
    getMainWindow: () => mainWindow,
    getUserDataDir: () => portableDataDir,
    getInstallDir: () => (app.isPackaged ? appRootDir : ''),
    onReadyToQuitForUpdate: async () => {
      shuttingDown = true;
      isQuitting = true;
      clearTimeout(flushTimer);
      if (appTray) {
        appTray.destroy();
        appTray = null;
      }
      await Promise.race([
        flushVkCookiesNow(),
        new Promise((r) => setTimeout(r, 400))
      ]);
    }
  });

  // Автоматическая фоновая проверка обновлений на GitHub сразу при запуске приложения
  if (!IS_SMOKE_TEST) {
    setTimeout(() => {
      if (!shuttingDown && appUpdater) {
        appUpdater.checkForUpdates({ manual: false });
      }
    }, 1800);
  }
});

app.on('before-quit', () => {
  isQuitting = true;
  if (appTray) {
    appTray.destroy();
    appTray = null;
  }
});

app.on('window-all-closed', () => {
  if (shuttingDown) {
    app.exit(0);
  }
});
