/**
 * Единый сверхлегкий Preload-мост (VK Музыка):
 *  - Сочный плавающий градиент в нижних 50% экрана, объединяющий боковое меню и контент (верх — чистый черный #000000!)
 *  - Плавный перелив цветов при смене треков (0 морганий, задержка 900 мс на межтрековую паузу)
 *  - Плавный 144 FPS ползунок в окне настроек (меняет GPU opacity на лету без лагов)
 */

if (window.__vkmPreloadExecuted) {
  // Prevent duplicate execution in same document
} else {
window.__vkmPreloadExecuted = true;

const __vkmListeners = new Map();
const __vkmPendingRpc = new Map();
let __vkmRpcSeq = 0;

function __postRust(obj) {
  try {
    if (window.ipc && typeof window.ipc.postMessage === 'function') {
      window.ipc.postMessage(JSON.stringify(obj));
    }
  } catch (_) {}
}

window.__vkmRustEmit = function (channel, payload) {
  const list = __vkmListeners.get(channel);
  if (list) {
    for (const fn of list) {
      try { fn(null, payload); } catch (_) {}
    }
  }
};

window.__vkmRustDeliverRpc = function (reqId, result) {
  const resolver = __vkmPendingRpc.get(reqId);
  if (resolver) {
    __vkmPendingRpc.delete(reqId);
    resolver(result);
  }
};

const ipcRenderer = {
  sendSync(channel) {
    if (channel === 'get-vk-assets-sync') {
      return window.__VKM_BOOT_ASSETS__ || {};
    }
    return {};
  },
  send(channel, payload) {
    if (channel === 'nav-history-action') {
      if (payload === 'back') window.history.back();
      else if (payload === 'forward') window.history.forward();
      else if (payload === 'reload') window.location.reload();
      return;
    }
    __postRust({ kind: 'send', channel, payload: payload === undefined ? null : payload });
  },
  invoke(channel, payload) {
    const reqId = ++__vkmRpcSeq;
    return new Promise((resolve) => {
      __vkmPendingRpc.set(reqId, resolve);
      __postRust({ kind: 'invoke', reqId, channel, payload: payload === undefined ? null : payload });
      setTimeout(() => {
        if (__vkmPendingRpc.has(reqId)) {
          __vkmPendingRpc.delete(reqId);
          resolve(null);
        }
      }, 15000);
    });
  },
  on(channel, fn) {
    if (!__vkmListeners.has(channel)) __vkmListeners.set(channel, []);
    __vkmListeners.get(channel).push(fn);
  }
};

let __vkmErrLogCount = 0;
function vkmLog(level, stage, message) {
  try {
    ipcRenderer.send('vkm:log', {
      level: String(level || 'INFO'),
      stage: String(stage || 'PRELOAD'),
      message: String(message || '')
    });
  } catch (_) {}
}

window.addEventListener(
  'error',
  (ev) => {
    if (__vkmErrLogCount > 60) return;
    const target = ev && ev.target;
    if (target && target !== window && target.tagName) {
      const tag = String(target.tagName).toUpperCase();
      if (tag === 'SCRIPT' || tag === 'LINK') {
        __vkmErrLogCount++;
        vkmLog('WARN', 'RESOURCE_ERR', `Failed to load <${tag.toLowerCase()}> url=${target.src || target.href || ''}`);
      }
      return;
    }
    if (ev && ev.message) {
      __vkmErrLogCount++;
      vkmLog('ERROR', 'WINDOW_ERR', `${ev.message} (${ev.filename || ''}:${ev.lineno || 0})`);
    }
  },
  true
);

window.addEventListener('unhandledrejection', (ev) => {
  if (__vkmErrLogCount > 60) return;
  const r = ev && ev.reason;
  const txt = r && r.message ? r.message : String(r || 'Unhandled rejection');
  if (txt && !txt.includes('AbortError') && !txt.includes('play() request was interrupted')) {
    __vkmErrLogCount++;
    vkmLog('WARN', 'PROMISE_ERR', txt.slice(0, 320));
  }
});

function __injectCssCspSafe(cssText) {
  if (!cssText) return;
  const apply = () => {
    try {
      if (typeof CSSStyleSheet !== 'undefined' && document.adoptedStyleSheets) {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync(cssText);
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
        return;
      }
    } catch (_) {}
    const st = document.createElement('style');
    st.textContent = cssText;
    (document.head || document.documentElement).appendChild(st);
  };
  if (document.documentElement) apply();
  else {
    const obs = new MutationObserver(() => {
      if (document.documentElement) {
        obs.disconnect();
        apply();
      }
    });
    obs.observe(document, { childList: true });
  }
}

function __runBuiltInMediaHook() {
/* __VKM_MEDIA_HOOK_SPLICE__ */
}

const webFrame = {
  insertCSS(cssText) {
    __injectCssCspSafe(cssText);
  },
  executeJavaScript(_code) {
    try { __runBuiltInMediaHook(); } catch (_) {}
    return Promise.resolve();
  }
};


function decodeEntities(str) {
  if (!str || typeof str !== 'string') return '';
  let out = str;
  for (let pass = 0; pass < 2; pass++) {
    if (!out.includes('&')) break;
    const next = out
      .replace(/&amp;/gi, '&')
      .replace(/&#x([0-9a-fA-F]+);?/g, (m, hex) => {
        const cp = parseInt(hex, 16);
        return Number.isFinite(cp) && cp > 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : m;
      })
      .replace(/&#(\d+);?/g, (m, dec) => {
        const cp = parseInt(dec, 10);
        return Number.isFinite(cp) && cp > 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : m;
      })
      .replace(/&quot;/gi, '"')
      .replace(/&#0*39;|&apos;/gi, "'")
      .replace(/&lt;/gi, '<')
      .replace(/&gt;/gi, '>')
      .replace(/&ndash;/gi, '–')
      .replace(/&mdash;/gi, '—')
      .replace(/&nbsp;/gi, ' ');
    if (next === out) break;
    out = next;
  }
  return out;
}

function isChallengeUrl(rawUrl) {
  try {
    const u = new URL(rawUrl);
    const h = u.hostname.toLowerCase();
    const p = (u.pathname || '').toLowerCase();
    const s = (u.search || '').toLowerCase();
    return (
      p.startsWith('/challenge') ||
      p.startsWith('/captcha') ||
      p.includes('not_robot') ||
      p.includes('captcha') ||
      p.includes('security_check') ||
      h.includes('captcha') ||
      s.includes('not_robot')
    );
  } catch (_) {
    return false;
  }
}

// Внешние страницы авторизации VK ID (id.vk.ru, login.vk.ru, oauth.vk.ru и др.) УЖЕ имеют минималистичный дизайн без ленты и рекламы.
// На них КАТЕГОРИЧЕСКИ НЕЛЬЗЯ инжектировать скрывающий CSS (у id.vk.ru корневой контейнер называется Footer_pageWrapper__*,
// поэтому любые широкие селекторы по классам скрывали бы всю карточку входа в серый экран!).
function isStandaloneVkIdUrl(rawUrl) {
  try {
    const u = new URL(rawUrl);
    const h = u.hostname.toLowerCase();
    return (
      h.includes('id.vk.') ||
      h.includes('login.vk.') ||
      h.includes('oauth.vk.') ||
      h.includes('qr.vk.') ||
      h.includes('connect.vk.') ||
      h.includes('passkey.vk.') ||
      h.includes('auth.vk.') ||
      h.includes('sso.vk.') ||
      h.endsWith('.mail.ru') ||
      h.endsWith('.ok.ru') ||
      h.endsWith('.gosuslugi.ru')
    );
  } catch (_) {
    return false;
  }
}

// Страница входа непосредственно на домене vk.ru/login (где есть левая промо-колонка мобильного приложения)
function isVkSiteLoginPageUrl(rawUrl) {
  try {
    const u = new URL(rawUrl);
    const h = u.hostname.toLowerCase();
    const p = u.pathname.toLowerCase();
    if (isStandaloneVkIdUrl(rawUrl)) return false;
    if (h === 'vkm.localhost' && p.startsWith('/login')) return true;
    if (h !== 'vk.ru' && h !== 'www.vk.ru' && h !== 'vk.com' && h !== 'www.vk.com') return false;
    return (
      p === '/' ||
      p === '/index.php' ||
      p.startsWith('/login') ||
      p.startsWith('/al_login') ||
      p.startsWith('/join') ||
      p.startsWith('/restore') ||
      p.startsWith('/auth')
    );
  } catch (_) {
    return false;
  }
}

function isMusicPageOrLocalTestUrl(rawUrl) {
  try {
    const u = new URL(rawUrl);
    if (
      u.protocol === 'file:' ||
      (u.hostname === 'vkm.localhost' &&
        (u.pathname.startsWith('/__selftest__') || u.pathname.startsWith('/offline-shell')))
    ) {
      return true;
    }
    const h = u.hostname.toLowerCase();
    const p = (u.pathname || '').toLowerCase();
    const isVkMain =
      h === 'vk.ru' || h === 'www.vk.ru' || h === 'm.vk.ru' ||
      h === 'vk.com' || h === 'www.vk.com' || h === 'm.vk.com';
    if (!isVkMain) return false;
    return (
      p.startsWith('/audio') ||
      p.startsWith('/music') ||
      p.startsWith('/artist/') ||
      p.startsWith('/artist?') ||
      p.startsWith('/podcast') ||
      p.startsWith('/al_audio.php')
    );
  } catch (_) {
    return false;
  }
}

// Единая черная тема (#000000) для ВСЕХ экранов входа (и vk.ru/login, и id.vk.ru):
//  - Полностью убирает ярко-синий фон ВК (rgb(0,119,255) и фоновые обои sun9-*.vkuserphoto.ru)
//  - Убирает верхнюю шапку «Создать страницу для бизнеса» и нижний копирайт сайта
//  - Строго защищает корневой контейнер PageWrapper / Footer_pageWrapper через :not(...), чтобы карточка QR/входа всегда была видна!
const UNIFIED_AUTH_DARK_CSS = `
  ::-webkit-scrollbar { width: 6px; height: 6px; }
  ::-webkit-scrollbar-track { background: #000000; }
  ::-webkit-scrollbar-thumb { background: #22222b; border-radius: 99px; }
  html, body {
    background: #000000 !important;
    background-color: #000000 !important;
    background-image: none !important;
    color: #f4f4f6 !important;
    color-scheme: dark !important;
    overflow-x: hidden !important;
    margin: 0 !important;
  }
  #root,
  .vkui__root,
  .vkuiAppRoot__host,
  [class*="AuthRoot-module__rootContainer"],
  [class*="PageWrapper_wrapper"],
  [class*="DefaultSkin-module__root"],
  #page_wrap,
  #page_layout,
  #page_body,
  #content {
    background: #000000 !important;
    background-color: #000000 !important;
    background-image: none !important;
  }
  #page_header_cont,
  #page_header_wrap,
  [class*="TopNavigation"],
  header:not([class*="ContentHeader"]),
  footer,
  [class*="Footer_body"]:not([class*="PageWrapper"]):not([class*="pageWrapper"]),
  [class*="Footer__"]:not([class*="PageWrapper"]):not([class*="pageWrapper"]),
  [class*="LoginFooter"]:not([class*="PageWrapper"]):not([class*="pageWrapper"]),
  [class*="PromoBox-module__mobileBox"],
  #side_bar,
  #index_lcolumn,
  .LoginMobilePromo,
  #footer_wrap,
  #bottom_nav,
  #stl_left,
  #stl_bg,
  #ads_left,
  #ads_wrapper,
  a[href*="vk.ru/business"],
  a[href*="vk.com/business"],
  [class*="SideBar__"],
  [class*="Sidebar__"],
  [class*="LeftMenu__"],
  nav:has(a[href*="/video"]),
  aside:has(a[href*="/video"]),
  a[href*="browser.yandex"] {
    display: none !important;
  }
  #page_wrap,
  #page_layout,
  #page_body,
  #content {
    width: 100% !important;
    max-width: 100% !important;
    margin: 0 auto !important;
    padding-top: 52px !important;
    box-sizing: border-box !important;
  }
  #index_rcolumn {
    float: none !important;
    width: 100% !important;
    max-width: 420px !important;
    margin: 24px auto !important;
  }
  #index_login,
  .VkIdForm,
  [class*="PromoBox-module__promoBoxWithQr"],
  [class*="DefaultSkin-module__content"] {
    background: #0d0d14 !important;
    color: #f4f4f6 !important;
    border: 1px solid rgba(255, 255, 255, 0.1) !important;
    border-radius: 20px !important;
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.92) !important;
  }
  /* Сохраняем четкую белую подложку под самим SVG QR-кодом для мгновенного считывания камерой телефона */
  svg[class*="QRCode" i],
  [class*="QrCode" i] > svg {
    background: #ffffff !important;
    padding: 10px !important;
    border-radius: 14px !important;
    box-sizing: content-box !important;
  }
`;

// Единая черная тема (#000000) для экрана «Подтвердите, что вы человек / не робот» (/challenge.html и not_robot_captcha)
const UNIFIED_CHALLENGE_DARK_CSS = `
  html, body, #root, .vkui__root, [class*="AuthRoot-module__rootContainer"] {
    background: #06060a !important;
    background-color: #06060a !important;
    background-image: none !important;
    color: #f4f4f6 !important;
    color-scheme: dark !important;
    margin: 0 !important;
    overflow-x: hidden !important;
  }
  header, footer, nav, aside, #page_header_cont, #page_header_wrap, #side_bar, #footer_wrap, [class*="TopNavigation"], [class*="Footer_body"]:not([class*="PageWrapper"]) {
    display: none !important;
  }
  .modal {
    background: #0e0e16 !important;
    color: #f4f4f6 !important;
    border: 1px solid rgba(255, 255, 255, 0.12) !important;
    border-radius: 20px !important;
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.92) !important;
  }
  .modal h1, .modal h2, .modal p, .modal div, .modal span {
    color: #f4f4f6 !important;
  }
  .modal button, .modal .button, .modal input[type="submit"] {
    background: linear-gradient(135deg, #0077ff 0%, #8f2bff 52%, #ff2a8a 100%) !important;
    color: #ffffff !important;
    border: none !important;
    border-radius: 10px !important;
    font-weight: 600 !important;
    cursor: pointer !important;
  }
`;

// Черный защитный экран на время транзитных редиректов (/feed -> /audios после QR-входа), чтобы сайт ВК не мелькнул ни на 1 мс!
const TRANSIT_SHIELD_CSS = `
  html, body {
    background: #000000 !important;
    background-color: #000000 !important;
    margin: 0 !important;
    overflow: hidden !important;
    color-scheme: dark !important;
  }
  body > *:not(#vkm-auth-titlebar) {
    opacity: 0 !important;
    pointer-events: none !important;
    position: fixed !important;
    top: -9999px !important;
  }
`;

function loadVisualSettings() {
  const defaults = {
    audioWaves: true,
    ambientAura: true,
    auraIntensity: 68
  };
  try {
    const raw = localStorage.getItem('__vkm_fx_settings_v2');
    if (raw) return { ...defaults, ...JSON.parse(raw) };
  } catch (_) {}
  return defaults;
}

function saveVisualSettings(s) {
  try {
    localStorage.setItem('__vkm_fx_settings_v2', JSON.stringify(s));
  } catch (_) {}
}

function mountCleanShell(shadowRoot, ambientCanvas, shellCss, bridge) {
  try {
    if (typeof CSSStyleSheet !== 'undefined' && shadowRoot.adoptedStyleSheets) {
      const sheet = new CSSStyleSheet();
      sheet.replaceSync(shellCss);
      shadowRoot.adoptedStyleSheets = [sheet];
    } else {
      throw new Error('fallback');
    }
  } catch (_) {
    const st = document.createElement('style');
    st.textContent = shellCss;
    shadowRoot.appendChild(st);
  }

  const RATES = [1.0, 1.25, 1.5, 1.75, 2.0, 0.75];
  const SLEEP_CYCLE = [0, 15, 30, 45, 60];
  const fx = loadVisualSettings();

  const PODCAST_TOPICS = [
    ['Популярные', 'подкаст'],
    ['IT и Технологии', 'подкаст технологии IT'],
    ['Наука', 'подкаст наука космос'],
    ['История', 'подкаст история'],
    ['Тру-крайм', 'подкаст тру крайм'],
    ['Психология', 'подкаст психология'],
    ['Юмор', 'подкаст юмор стендап'],
    ['Бизнес', 'подкаст бизнес'],
    ['Кино и Игры', 'подкаст кино игры'],
    ['Аудиокниги', 'аудиокнига']
  ];

  const SEARCH_FILTERS = [
    ['Всё', ''],
    ['Ремиксы', ' remix'],
    ['Slowed / Phonk', ' slowed'],
    ['Live', ' live'],
    ['Подкасты', ' подкаст']
  ];

  const root = document.createElement('div');
  root.className = 'shell' + (bridge.isWin10 ? ' win10' : '');
  root.innerHTML = `
    
    <div class="vkm-rz n" data-dir="North"></div>
    <div class="vkm-rz s" data-dir="South"></div>
    <div class="vkm-rz w" data-dir="West"></div>
    <div class="vkm-rz e" data-dir="East"></div>
    <div class="vkm-rz nw" data-dir="NorthWest"></div>
    <div class="vkm-rz ne" data-dir="NorthEast"></div>
    <div class="vkm-rz sw" data-dir="SouthWest"></div>
    <div class="vkm-rz se" data-dir="SouthEast"></div>

    <div class="offline-banner hidden-state" id="offline-banner">
      <div class="ob-radar" id="ob-icon">
        <svg id="ob-svg-off" viewBox="0 0 24 24"><path d="M23.64 7c-.45-.34-4.93-4-11.64-4-1.5 0-2.89.19-4.15.48L18.18 13.8 23.64 7zm-6.6 8.22L3.27 1.44 2 2.72l2.05 2.06C1.91 5.76.59 6.82.36 7l11.63 14.49.01.01.01-.01 3.9-4.86 3.32 3.32 1.27-1.27-3.46-3.46z"/></svg>
        <svg id="ob-svg-on" class="hidden" viewBox="0 0 24 24"><path d="M12 3C5.28 3 .81 6.66.36 7l11.63 14.49.01.01.01-.01L23.64 7C23.19 6.66 18.72 3 12 3zm-1.35 12.65-3.3-3.3 1.41-1.41 1.89 1.89 4.59-4.59 1.41 1.41-6 6z"/></svg>
      </div>
      <div class="ob-body">
        <span class="ob-title" id="ob-title">Нет подключения к интернету</span>
        <span class="ob-sub" id="ob-sub">Показаны сохранённые баннеры и треки из Турбо-кэша • Автоподключение...</span>
      </div>
      <button class="ob-retry" id="ob-retry" type="button">Обновить</button>
    </div>

    <div class="content-curtain" id="content-curtain">
      <div class="vkm-center-loader" id="cc-loader">
        <div class="vkm-logo-orb" id="cc-logo-orb">
          <div class="vkm-logo-squircle">
            <i></i><i></i><i></i><i></i><i></i>
          </div>
        </div>
        <div class="vkm-loader-title" id="cc-loader-title">Загружаем медиатеку VK Музыки</div>
        <div class="vkm-loader-sub" id="cc-loader-sub">Подключаемся к серверам и синхронизируем плейлисты...</div>
        <div class="vkm-loader-err-box hidden" id="cc-err-box">
          <div class="vkm-err-reason" id="cc-err-reason"></div>
          <div class="vkm-err-actions">
            <button type="button" class="vkm-err-btn primary" id="cc-err-retry">Повторить попытку</button>
            <button type="button" class="vkm-err-btn" id="cc-err-log">Открыть лог</button>
          </div>
        </div>
      </div>
    </div>
    <header class="titlebar">
      <div class="tb-left">
        <div class="brand">
          <div class="brand-icon"><i></i><i></i><i></i><i></i><i></i></div>
          <span class="brand-name">VK Музыка</span>
          <span class="beta-pill" id="tb-beta-pill">BETA</span>
        </div>
        <div class="nav-arrows">
          <button class="icon-btn" id="n-back" title="Назад"><svg viewBox="0 0 24 24"><path d="M15.41 7.41 14 6l-6 6 6 6 1.41-1.41L10.83 12z"/></svg></button>
          <button class="icon-btn" id="n-fwd" title="Вперед"><svg viewBox="0 0 24 24"><path d="M8.59 16.59 10 18l6-6-6-6-1.41 1.41L13.17 12z"/></svg></button>
          <button class="icon-btn" id="n-rel" title="Обновить"><svg viewBox="0 0 24 24"><path d="M17.65 6.35A7.95 7.95 0 0 0 12 4a8 8 0 1 0 7.73 10h-2.08A5.99 5.99 0 1 1 12 6c1.66 0 3.14.69 4.22 1.78L13 11h7V4l-2.35 2.35z"/></svg></button>
        </div>
      </div>

      <div class="search-wrap">
        <form class="search-form" id="s-form" autocomplete="off">
          <svg viewBox="0 0 24 24"><path d="M15.5 14h-.79l-.28-.27a6.5 6.5 0 1 0-.7.7l.27.28v.79l5 4.99L20.49 19l-4.99-5zm-6 0a4.5 4.5 0 1 1 0-9 4.5 4.5 0 0 1 0 9z"/></svg>
          <input id="s-input" type="text" placeholder="Поиск музыки, артистов, подкастов... (Ctrl+K)" />
          <button type="button" id="s-clear" class="search-clear hidden">✕</button>
          <button type="submit" class="search-go">Найти</button>
        </form>
      </div>

      <div class="win-btns">
        <button class="win-btn" id="w-settings" title="Настройки градиента и волн"><svg viewBox="0 0 24 24"><path d="M19.14 12.94c.04-.3.06-.61.06-.94 0-.32-.02-.64-.07-.94l2.03-1.58a.49.49 0 0 0 .12-.61l-1.92-3.32a.49.49 0 0 0-.59-.22l-2.39.96c-.5-.38-1.03-.7-1.62-.94l-.36-2.54a.48.48 0 0 0-.48-.41h-3.84c-.24 0-.43.17-.47.41l-.36 2.54c-.59.24-1.13.57-1.62.94l-2.39-.96a.49.49 0 0 0-.59.22L2.74 8.87c-.12.21-.08.47.12.61l2.03 1.58c-.05.3-.07.62-.07.94s.02.64.07.94l-2.03 1.58a.49.49 0 0 0-.12.61l1.92 3.32c.12.22.37.29.59.22l2.39-.96c.5.38 1.03.7 1.62.94l.36 2.54c.05.24.24.41.48.41h3.84c.24 0 .44-.17.47-.41l.36-2.54c.59-.24 1.13-.56 1.62-.94l2.39.96c.22.08.47 0 .59-.22l1.92-3.32c.12-.22.07-.47-.12-.61l-2.01-1.58zM12 15.6A3.6 3.6 0 1 1 12 8.4a3.6 3.6 0 0 1 0 7.2z"/></svg></button>
        <button class="win-btn" id="w-mini" title="Мини-плеер поверх окон (Ctrl+M)"><svg viewBox="0 0 24 24"><path d="M19 11h-8v6h8v-6zm4 8V4.98C23 3.88 22.1 3 21 3H3c-1.1 0-2 .88-2 1.98V19c0 1.1.9 2 2 2h18c1.1 0 2-.9 2-2zm-2 .02H3V4.97h18v14.05z"/></svg></button>
        <button class="win-btn" id="w-tray" title="Свернуть в системный трей"><svg viewBox="0 0 24 24"><path d="M12 16l-5-5 1.41-1.41L11 12.17V4h2v8.17l2.59-2.58L17 11l-5 5zm-7 2h14v2H5v-2z"/></svg></button>
        <button class="win-btn" id="w-min" title="Свернуть окно"><svg viewBox="0 0 24 24"><path d="M6 19h12v2H6z"/></svg></button>
        <button class="win-btn" id="w-max" title="Развернуть"><svg viewBox="0 0 24 24"><path d="M4 4h16v16H4V4zm2 2v12h12V6H6z"/></svg></button>
        <button class="win-btn close" id="w-close" title="Свернуть в трей (Выход — через меню трея)"><svg viewBox="0 0 24 24"><path d="M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"/></svg></button>
      </div>
    </header>

    <div class="settings-popover hidden" id="settings-pop">
      <div class="sp-head">
        <strong>Оформление и анимации</strong>
        <button class="sp-close" id="sp-close">✕</button>
      </div>

      <div class="sp-row" id="opt-waves">
        <div class="sp-text">
          <span>Градиентные аудио-волны</span>
          <small>Плавные волны в нижней панели плеера</small>
        </div>
        <div class="switch" id="sw-waves"></div>
      </div>

      <div class="sp-row" id="opt-aura">
        <div class="sp-text">
          <span>Плавающий градиент снизу (50%)</span>
          <small>Сочный перелив цветов обложки снизу экрана</small>
        </div>
        <div class="switch" id="sw-aura"></div>
      </div>

      <div class="sp-range-wrap" id="aura-slider-wrap">
        <div class="sp-range-top">
          <span>Сочность градиента</span>
          <span id="aura-val">68%</span>
        </div>
        <input type="range" class="sp-range" id="aura-range" min="10" max="100" value="68" />
      </div>

      <div class="sp-cache-box">
        <div class="sp-cache-info">
          <span class="sp-cache-title">Турбо-кэш: <span class="sp-cache-size" id="sp-cache-val">...</span></span>
          <span class="sp-cache-sub">Треки, обложки, баннеры и ускорение ВК</span>
        </div>
        <button class="sp-clear-btn" id="sp-clear-cache" type="button">Очистить</button>
      </div>

      <div class="sp-cache-box sp-log-box">
        <div class="sp-cache-info">
          <span class="sp-cache-title">Журнал диагностики <span class="sp-beta-tag">BETA</span></span>
          <span class="sp-cache-sub">Запись этапов работы в файл vkm-player.log</span>
        </div>
        <button class="sp-upd-btn" id="sp-open-log" type="button">Открыть лог</button>
      </div>

      <div class="sp-note">
        Верхняя половина экрана всегда остается чисто черной (#000000). В трее все анимации автоматически засыпают (0% ЦП).
      </div>

      <div class="sp-upd-row">
        <span class="sp-ver" id="sp-ver-label">Версия v1.0.0</span>
        <button class="sp-upd-btn" id="sp-check-upd" type="button">Проверить обновления</button>
      </div>
    </div>

    <div class="update-banner hidden" id="update-banner">
      <div class="ub-top">
        <span class="ub-badge" id="ub-badge">ДОСТУПНО ОБНОВЛЕНИЕ</span>
        <button class="ub-close" id="ub-close" title="Скрыть">✕</button>
      </div>
      <div class="ub-title" id="ub-title">Установить обновление VK Музыки?</div>
      <div class="ub-notes" id="ub-notes">Приложение скачает новую версию, установит её и автоматически перезапустится с сохранением входа.</div>
      <div class="ub-prog-wrap hidden" id="ub-prog-wrap">
        <div class="ub-prog-rail"><div class="ub-prog-fill" id="ub-prog-fill"></div></div>
        <span class="ub-prog-txt" id="ub-prog-txt">Подготовка к загрузке...</span>
      </div>
      <div class="ub-actions" id="ub-actions">
        <button class="ub-btn-main" id="ub-install" type="button">Установить и перезапустить</button>
        <button class="ub-btn-later" id="ub-later" type="button">Отложить</button>
      </div>
    </div>

    <aside class="sidebar">
      <button class="mix-btn" id="b-mix" title="Слушать VK Микс">
        <div class="mix-play"><svg viewBox="0 0 24 24"><path d="M8 5v14l11-7z"/></svg></div>
        <div class="mix-label"><strong>VK Микс</strong><small>Моя умная волна</small></div>
      </button>

      <nav class="nav-list">
        <div class="nav-sec-title">МУЗЫКА</div>
        <button class="nav-btn active" data-sec="general" title="Главная"><svg viewBox="0 0 24 24"><path d="M10 20v-6h4v6h5v-8h3L12 3 2 12h3v8z"/></svg><span>Главная</span></button>
        <button class="nav-btn" data-sec="all" title="Моя музыка"><svg viewBox="0 0 24 24"><path d="M12 3v10.55A4 4 0 1 0 14 17V7h4V3h-6z"/></svg><span>Моя музыка</span></button>
        <button class="nav-btn" data-sec="explore" title="Обзор и Чарты"><svg viewBox="0 0 24 24"><path d="M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm2.19 12.19L6 18l3.81-8.19L18 6l-3.81 8.19z"/></svg><span>Обзор и Чарты</span></button>
        <button class="nav-btn" data-sec="updates" title="Новинки"><svg viewBox="0 0 24 24"><path d="M12 22a2 2 0 0 0 2-2h-4a2 2 0 0 0 2 2zm6-6v-5c0-3.07-1.63-5.64-4.5-6.32V4a1.5 1.5 0 0 0-3 0v.68C7.64 5.36 6 7.92 6 11v5l-2 2v1h16v-1l-2-2z"/></svg><span>Новинки</span></button>

        <div class="nav-sec-title">ШОУ И ЭФИР</div>
        <button class="nav-btn" data-sec="podcasts" title="Подкасты и Книги"><svg viewBox="0 0 24 24"><path d="M12 1a9 9 0 0 0-9 9c0 4.17 2.84 7.67 6.69 8.69L12 22l2.31-3.31C18.16 17.67 21 14.17 21 10a9 9 0 0 0-9-9zm0 11a2 2 0 1 1 0-4 2 2 0 0 1 0 4z"/></svg><span>Подкасты и Книги</span></button>
        <button class="nav-btn" data-sec="radiostations" title="Радиостанции"><svg viewBox="0 0 24 24"><path d="M3.24 6.15C2.51 6.43 2 7.17 2 8v12a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V8c0-1.11-.89-2-2-2H8.3l8.26-3.34L15.88 1 3.24 6.15zM7 20a3 3 0 1 1 0-6 3 3 0 0 1 0 6z"/></svg><span>Радиостанции</span></button>
      </nav>

      <div class="side-footer">
        <button class="foot-btn" id="b-settings-side" title="Настройки эффектов"><svg viewBox="0 0 24 24"><path d="M12 3a9 9 0 1 0 9 9c0-.46-.04-.92-.1-1.36a5.389 5.389 0 0 1-4.4 2.26 5.403 5.403 0 0 1-3.14-9.8c-.44-.06-.9-.1-1.36-.1z"/></svg><span>Анимации</span></button>
        <button class="foot-btn" id="b-short" title="Ярлык на Рабочий стол"><svg viewBox="0 0 24 24"><path d="M19 9h-4V3H9v6H5l7 7 7-7zM5 18v2h14v-2H5z"/></svg><span>Ярлык на стол</span></button>
        <button class="foot-btn logout" id="b-logout" title="Сменить аккаунт"><svg viewBox="0 0 24 24"><path d="M17 7l-1.41 1.41L18.17 11H8v2h10.17l-2.58 2.58L17 17l5-5zM4 5h8V3H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h8v-2H4V5z"/></svg><span>Сменить аккаунт</span></button>
      </div>
    </aside>

    <div class="subbar hidden" id="subbar"></div>

    <footer class="player" id="player">
      <canvas class="wave-canvas" id="wave-canvas"></canvas>

      <div class="p-left">
        <div class="cover-box" id="p-cover-box">
          <img id="p-cover-a" alt="" />
          <img id="p-cover-b" alt="" />
          <svg id="p-ph" viewBox="0 0 24 24"><path d="M12 3v10.55A4 4 0 1 0 14 17V7h4V3h-6z"/></svg>
        </div>

        <div class="track-info-row">
          <div class="meta">
            <div class="t-title" id="p-title">VK Музыка готова</div>
            <div class="t-artist" id="p-artist">Включите любой трек или нажмите ▶</div>
          </div>

          <button class="heart-btn" id="c-like" title="Добавить в Мою музыку">
            <svg id="i-heart-out" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
              <path d="M19 14c1.49-1.46 3-3.21 3-5.5A5.5 5.5 0 0 0 16.5 3c-1.76 0-3 .5-4.5 2-1.5-1.5-2.74-2-4.5-2A5.5 5.5 0 0 0 2 8.5c0 2.3 1.5 4.05 3 5.5l7 7Z"/>
            </svg>
            <svg id="i-heart-fill" class="hidden" viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round">
              <path d="M19 14c1.49-1.46 3-3.21 3-5.5A5.5 5.5 0 0 0 16.5 3c-1.76 0-3 .5-4.5 2-1.5-1.5-2.74-2-4.5-2A5.5 5.5 0 0 0 2 8.5c0 2.3 1.5 4.05 3 5.5l7 7Z"/>
            </svg>
          </button>
        </div>
      </div>

      <div class="p-center">
        <div class="controls">
          <button class="c-btn" id="c-shuf" title="Перемешать"><svg viewBox="0 0 24 24"><path d="M10.59 9.17 5.41 4 4 5.41l5.17 5.17 1.42-1.41zM14.5 4l2.04 2.04L4 18.59 5.41 20 17.96 7.46 20 9.5V4h-5.5zm.33 9.41-1.41 1.41 3.13 3.13L14.5 20H20v-5.5l-2.04 2.04-3.13-3.13z"/></svg></button>
          <button class="c-btn" id="c-b15" title="-15 секунд">-15с</button>
          <button class="c-btn" id="c-prev" title="Предыдущий трек"><svg viewBox="0 0 24 24"><path d="M6 6h2v12H6zm3.5 6 8.5 6V6z"/></svg></button>
          <button class="play-main" id="c-play" title="Play / Pause">
            <svg id="i-play" viewBox="0 0 24 24"><path d="M8 5v14l11-7z"/></svg>
            <svg id="i-pause" class="hidden" viewBox="0 0 24 24"><path d="M6 19h4V5H6v14zm8-14v14h4V5h-4z"/></svg>
          </button>
          <button class="c-btn" id="c-next" title="Следующий трек"><svg viewBox="0 0 24 24"><path d="m6 18 8.5-6L6 6v12zM16 6v12h2V6h-2z"/></svg></button>
          <button class="c-btn" id="c-f30" title="+30 секунд">+30с</button>
          <button class="c-btn" id="c-rep" title="Повтор трека"><svg viewBox="0 0 24 24"><path d="M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4z"/></svg></button>
        </div>

        <div class="seek-row">
          <span class="t-time cur" id="t-cur">0:00</span>
          <div class="seek-bar" id="seek-bar">
            <div class="seek-rail"><div class="seek-fill" id="seek-fill"></div></div>
            <div class="seek-thumb" id="seek-thumb"></div>
            <div class="seek-tooltip hidden" id="seek-tip">0:00</div>
          </div>
          <span class="t-time" id="t-dur">0:00</span>
        </div>
      </div>

      <div class="p-right">
        <button class="speed-pill" id="c-speed" title="Скорость воспроизведения">1.0x</button>
        <button class="c-btn" id="c-sleep" title="Таймер сна"><svg viewBox="0 0 24 24"><path d="M12.34 2.02C6.59 1.82 2 6.42 2 12c0 5.52 4.48 10 10 10 3.71 0 6.93-2.02 8.66-5.02-7.51-.25-12.09-8.43-8.32-14.96z"/></svg><span class="badge hidden" id="sleep-b"></span></button>
        <button class="c-btn" id="c-mini2" title="Мини-плеер"><svg viewBox="0 0 24 24"><path d="M19 7H5c-1.1 0-2 .9-2 2v6c0 1.1.9 2 2 2h14c1.1 0 2-.9 2-2V9c0-1.1-.9-2-2-2zm0 8H5V9h14v6z"/></svg></button>
        <div class="vol-wrap">
          <button class="c-btn" id="c-mute" title="Звук Вкл / Выкл"><svg viewBox="0 0 24 24"><path d="M3 9v6h4l5 5V4L7 9H3zm13.5 3A4.5 4.5 0 0 0 14 7.97v8.05c1.48-.73 2.5-2.25 2.5-4.02z"/></svg></button>
          <input type="range" class="vol-slider" id="v-slider" min="0" max="100" value="80" />
          <span class="vol-pct" id="v-pct">80%</span>
        </div>
      </div>
    </footer>

    <div class="toast hidden" id="toast"></div>

    <div class="challenge-backdrop hidden" id="challenge-backdrop">
      <div class="cb-bar">
        <span>Подтверждение безопасности ВКонтакте</span>
        <button class="cb-close" id="cb-close" type="button">Закрыть ✕</button>
      </div>
    </div>
  `;

  shadowRoot.appendChild(root);

  const $ = (id) => shadowRoot.getElementById(id);
  const els = {
    subbar: $('subbar'),
    sForm: $('s-form'),
    sInput: $('s-input'),
    sClear: $('s-clear'),
    settingsPop: $('settings-pop'),
    wSettings: $('w-settings'),
    swWaves: $('sw-waves'),
    swAura: $('sw-aura'),
    auraRange: $('aura-range'),
    auraVal: $('aura-val'),
    auraWrap: $('aura-slider-wrap'),
    waveCanvas: $('wave-canvas'),
    player: $('player'),
    coverBox: $('p-cover-box'),
    coverA: $('p-cover-a'),
    coverB: $('p-cover-b'),
    ph: $('p-ph'),
    curtain: $('content-curtain'),
    offBanner: $('offline-banner'),
    obTitle: $('ob-title'),
    obSub: $('ob-sub'),
    obRetry: $('ob-retry'),
    obSvgOff: $('ob-svg-off'),
    obSvgOn: $('ob-svg-on'),
    spCacheVal: $('sp-cache-val'),
    spClearCache: $('sp-clear-cache'),
    spOpenLog: $('sp-open-log'),
    spVerLabel: $('sp-ver-label'),
    spCheckUpd: $('sp-check-upd'),
    ccLoader: $('cc-loader'),
    ccLogoOrb: $('cc-logo-orb'),
    ccLoaderTitle: $('cc-loader-title'),
    ccLoaderSub: $('cc-loader-sub'),
    ccErrBox: $('cc-err-box'),
    ccErrReason: $('cc-err-reason'),
    ccErrRetry: $('cc-err-retry'),
    ccErrLog: $('cc-err-log'),
    updBanner: $('update-banner'),
    ubBadge: $('ub-badge'),
    ubTitle: $('ub-title'),
    ubNotes: $('ub-notes'),
    ubProgWrap: $('ub-prog-wrap'),
    ubProgFill: $('ub-prog-fill'),
    ubProgTxt: $('ub-prog-txt'),
    ubInstall: $('ub-install'),
    ubLater: $('ub-later'),
    ubClose: $('ub-close'),
    chBackdrop: $('challenge-backdrop'),
    cbClose: $('cb-close'),
    title: $('p-title'),
    artist: $('p-artist'),
    likeBtn: $('c-like'),
    heartOut: $('i-heart-out'),
    heartFill: $('i-heart-fill'),
    cPlay: $('c-play'),
    iPlay: $('i-play'),
    iPause: $('i-pause'),
    tCur: $('t-cur'),
    tDur: $('t-dur'),
    seekBar: $('seek-bar'),
    seekFill: $('seek-fill'),
    seekThumb: $('seek-thumb'),
    seekTip: $('seek-tip'),
    speed: $('c-speed'),
    shuf: $('c-shuf'),
    rep: $('c-rep'),
    sleep: $('c-sleep'),
    sleepB: $('sleep-b'),
    vSlider: $('v-slider'),
    vPct: $('v-pct'),
    toast: $('toast'),
    navBtns: Array.from(shadowRoot.querySelectorAll('.nav-btn'))
  };

  let curDuration = 0;
  let curRate = 1.0;
  let isPlayingRaw = false;
  let animActive = false; // С защитой от микро-пауз при переключении треков (0 морганий!)
  let activeCoverSlot = 0;
  let targetCoverUrl = '';
  let coverLoadSeq = 0;
  let coverCleanupTimer = null;
  let lastUiTrackSig = '';
  let isDraggingSeek = false;
  let dragSeekRatio = 0;
  let seekCommitGuardUntil = 0;
  let seekCommittedTime = 0;
  let isDraggingVolume = false;
  let auraSyncTimer = null;

  if (els.spVerLabel && bridge.appVersion) {
    els.spVerLabel.textContent = `Версия v${bridge.appVersion}`;
  }

  /**
   * Плавно меняет обложку трека без единого кадра моргания И мгновенно снимает палитру прямо с загруженного <img>!
   */
  function smoothSetCover(nextUrl) {
    if (!nextUrl || typeof nextUrl !== 'string') return;
    if (nextUrl === targetCoverUrl) return;
    targetCoverUrl = nextUrl;
    const seq = ++coverLoadSeq;

    const incoming = activeCoverSlot === 0 ? els.coverB : els.coverA;
    const outgoing = activeCoverSlot === 0 ? els.coverA : els.coverB;

    if (!nextUrl.startsWith('data:')) {
      incoming.crossOrigin = 'anonymous';
    } else {
      incoming.removeAttribute('crossorigin');
    }

    let retriedNoCors = false;
    incoming.onload = () => {
      if (seq !== coverLoadSeq) return;
      clearTimeout(coverCleanupTimer);
      incoming.classList.add('front');
      outgoing.classList.remove('front');
      els.ph.classList.add('hidden');

      if (bridge.onCoverElementLoaded) {
        bridge.onCoverElementLoaded(nextUrl, incoming, !retriedNoCors);
      }

      if (document.hidden || isBgHidden) {
        incoming.style.transition = 'none';
        outgoing.style.transition = 'none';
        incoming.classList.add('visible');
        outgoing.classList.remove('visible');
        void incoming.offsetWidth;
        incoming.style.transition = '';
        outgoing.style.transition = '';
        activeCoverSlot = activeCoverSlot === 0 ? 1 : 0;
      } else {
        void incoming.offsetWidth;
        incoming.classList.add('visible');
        activeCoverSlot = activeCoverSlot === 0 ? 1 : 0;
        coverCleanupTimer = setTimeout(() => {
          outgoing.classList.remove('visible');
        }, 260);
      }
    };
    incoming.onerror = () => {
      if (seq !== coverLoadSeq) return;
      if (!retriedNoCors && incoming.hasAttribute('crossorigin')) {
        retriedNoCors = true;
        incoming.removeAttribute('crossorigin');
        incoming.src = nextUrl;
      } else {
        clearCoverToPlaceholder();
      }
    };
    incoming.src = nextUrl;
  }

  function clearCoverToPlaceholder() {
    targetCoverUrl = '';
    ++coverLoadSeq;
    clearTimeout(coverCleanupTimer);
    els.coverA.classList.remove('visible', 'front');
    els.coverB.classList.remove('visible', 'front');
    els.ph.classList.remove('hidden');
  }
  let pauseDebounceTimer = null;
  let isBgHidden = false;
  let lastSearchBase = '';
  let activeSec = 'general';
  let sleepMin = 0;
  let sleepTimer = null;
  let toastTimer = null;

  // Сочная стартовая палитра и плавная интерполяция к цветам обложки (без резких скачков и морганий)
  const palette = [
    [138, 56, 255],
    [0, 185, 255],
    [255, 42, 138]
  ];
  let targetPalette = palette.map((c) => [...c]);

  let animRaf = null;
  let wavePhase = 0;
  let auraPhase = 0;
  let lastFrameMs = 0;
  let lastVisualTickPerfMs = 0;
  let smoothWaveAmp = 0.22;
  let cachedPlayerWidth = 800;

  // Инициализация сверхлегкого фонового холста 72x40 (билинейное сглаживание GPU дает идеальное размытие без шейдеров и лагов!)
  let ambientCtx = null;
  if (ambientCanvas) {
    ambientCanvas.width = 72;
    ambientCanvas.height = 40;
    ambientCtx = ambientCanvas.getContext('2d', { alpha: true });
  }
  const waveCtx = els.waveCanvas ? els.waveCanvas.getContext('2d', { alpha: true }) : null;

  // Кэшируем ширину плеера через ResizeObserver, чтобы НИКОГДА не вызывать синхронный layout reflow (clientWidth) в rAF!
  const updateCachedWidth = () => {
    const w = els.player && els.player.offsetWidth ? els.player.offsetWidth : window.innerWidth || 800;
    if (w > 0) cachedPlayerWidth = w;
  };
  updateCachedWidth();
  if (typeof ResizeObserver !== 'undefined' && els.player) {
    try {
      const ro = new ResizeObserver((entries) => {
        for (const entry of entries) {
          const w = entry.contentRect ? entry.contentRect.width : 0;
          if (w > 0) cachedPlayerWidth = w;
        }
      });
      ro.observe(els.player);
    } catch (_) {
      window.addEventListener('resize', updateCachedWidth, { passive: true });
    }
  } else {
    window.addEventListener('resize', updateCachedWidth, { passive: true });
  }

  function renderAmbientFrame(c1, c2, c3) {
    if (shadowRoot && shadowRoot.host) {
      shadowRoot.host.style.setProperty('--c1', `${c1[0]}, ${c1[1]}, ${c1[2]}`);
      shadowRoot.host.style.setProperty('--c2', `${c2[0]}, ${c2[1]}, ${c2[2]}`);
      shadowRoot.host.style.setProperty('--c3', `${c3[0]}, ${c3[1]}, ${c3[2]}`);
    }
    if (!ambientCtx || !fx.ambientAura) return;

    const w = 72;
    const h = 40;
    ambientCtx.clearRect(0, 0, w, h);

    // 3 чистых неперемешивающихся облака ('source-over' вместо 'screen' — 0% искажения оттенка обложки!)
    const blobs = [
      {
        x: w * (0.18 + Math.sin(auraPhase * 0.7) * 0.09),
        y: h * (0.80 + Math.cos(auraPhase * 0.55) * 0.11),
        r: w * 0.52,
        col: c1,
        a: 0.84
      },
      {
        x: w * (0.52 + Math.cos(auraPhase * 0.62) * 0.12),
        y: h * (0.84 + Math.sin(auraPhase * 0.8) * 0.10),
        r: w * 0.50,
        col: c2,
        a: 0.76
      },
      {
        x: w * (0.85 + Math.sin(auraPhase * 0.5 + 1.8) * 0.09),
        y: h * (0.79 + Math.cos(auraPhase * 0.72 + 1.1) * 0.11),
        r: w * 0.48,
        col: c3,
        a: 0.80
      }
    ];

    ambientCtx.globalCompositeOperation = 'source-over';
    for (const b of blobs) {
      const g = ambientCtx.createRadialGradient(b.x, b.y, 0, b.x, b.y, b.r);
      g.addColorStop(0, `rgba(${b.col[0]}, ${b.col[1]}, ${b.col[2]}, ${b.a})`);
      g.addColorStop(0.55, `rgba(${b.col[0]}, ${b.col[1]}, ${b.col[2]}, ${b.a * 0.42})`);
      g.addColorStop(1, `rgba(${b.col[0]}, ${b.col[1]}, ${b.col[2]}, 0)`);
      ambientCtx.fillStyle = g;
      ambientCtx.fillRect(0, 0, w, h);
    }
  }

  function renderWavesFrame(c1, c2, c3) {
    if (!waveCtx || !fx.audioWaves) return;
    const cw = Math.max(160, Math.floor(cachedPlayerWidth * 0.5));
    const ch = 46;
    if (els.waveCanvas.width !== cw || els.waveCanvas.height !== ch) {
      els.waveCanvas.width = cw;
      els.waveCanvas.height = ch;
    }

    waveCtx.clearRect(0, 0, cw, ch);

    const grad = waveCtx.createLinearGradient(0, 0, cw, 0);
    grad.addColorStop(0, `rgba(${c1[0]}, ${c1[1]}, ${c1[2]}, 0.58)`);
    grad.addColorStop(0.5, `rgba(${c2[0]}, ${c2[1]}, ${c2[2]}, 0.54)`);
    grad.addColorStop(1, `rgba(${c3[0]}, ${c3[1]}, ${c3[2]}, 0.58)`);

    for (let layer = 0; layer < 3; layer++) {
      waveCtx.beginPath();
      waveCtx.moveTo(0, ch);
      const maxAmp = 7.2 - layer * 1.5;
      const amp = 1.4 + (maxAmp - 1.4) * smoothWaveAmp;
      const freq = 0.014 + layer * 0.005;
      const speed = wavePhase * (1 + layer * 0.32) + layer * 1.7;
      const baseY = ch - 13 - layer * 4;

      for (let x = 0; x <= cw; x += 6) {
        const env = Math.sin((x / cw) * Math.PI);
        const y =
          baseY +
          Math.sin(x * freq + speed) * amp * env +
          Math.cos(x * freq * 1.8 - speed * 0.7) * (amp * 0.45) * env;
        waveCtx.lineTo(x, y);
      }
      waveCtx.lineTo(cw, ch);
      waveCtx.closePath();
      waveCtx.fillStyle = grad;
      waveCtx.globalAlpha = 0.82 - layer * 0.2;
      waveCtx.fill();
    }
    waveCtx.globalAlpha = 1;
  }

  function tickUnifiedVisuals(ts) {
    animRaf = null;
    if (isBgHidden || (!fx.audioWaves && !fx.ambientAura)) {
      lastFrameMs = 0;
      return;
    }
    lastVisualTickPerfMs = performance.now();

    // Честная частота обновления монитора (60/120/144/165 FPS) на основе точного delta-time (0 рывков и микрофризов!)
    const rawDt = lastFrameMs > 0 ? (ts - lastFrameMs) / 1000 : 1 / 60;
    const dt = Math.min(0.05, Math.max(0.001, rawDt));
    lastFrameMs = ts;

    // Независимый от герцовки плавный мягкий перелив к палитре новой обложки трека (~1.4 сек без резких скачков!)
    const colorBlend = 1 - Math.exp(-dt * 1.95);
    let colorStillTransitioning = false;
    for (let i = 0; i < 3; i++) {
      for (let c = 0; c < 3; c++) {
        const diff = targetPalette[i][c] - palette[i][c];
        if (Math.abs(diff) > 0.35) colorStillTransitioning = true;
        palette[i][c] += diff * colorBlend;
      }
    }

    const targetAmp = animActive ? 1.0 : 0.0;
    const ampDiff = targetAmp - smoothWaveAmp;
    const ampStillTransitioning = Math.abs(ampDiff) > 0.01;
    smoothWaveAmp += ampDiff * (1 - Math.exp(-dt * 5.2));

    if (animActive || ampStillTransitioning) {
      wavePhase += dt * 1.95;
      auraPhase += dt * 0.78;
    } else if (colorStillTransitioning) {
      auraPhase += dt * 0.28;
    }

    const c1 = palette[0].map(Math.round);
    const c2 = palette[1].map(Math.round);
    const c3 = palette[2].map(Math.round);

    renderAmbientFrame(c1, c2, c3);
    renderWavesFrame(c1, c2, c3);

    if (animActive || colorStillTransitioning || ampStillTransitioning) {
      animRaf = requestAnimationFrame(tickUnifiedVisuals);
    } else {
      lastFrameMs = 0;
    }
  }

  function applyVibrancyOpacity() {
    const norm = Math.max(10, Math.min(100, Number(fx.auraIntensity) || 68)) / 100;
    if (ambientCanvas) {
      ambientCanvas.style.opacity = (norm * 0.76).toFixed(3);
    }
    if (els.waveCanvas) {
      els.waveCanvas.style.opacity = (0.10 + norm * 0.90).toFixed(3);
    }
  }

  function refreshVisualState() {
    els.waveCanvas.classList.toggle('hidden', !fx.audioWaves);
    if (ambientCanvas) {
      ambientCanvas.classList.toggle('hidden', !fx.ambientAura);
    }
    applyVibrancyOpacity();

    if (!isBgHidden && (fx.audioWaves || fx.ambientAura)) {
      const c1 = palette[0].map(Math.round);
      const c2 = palette[1].map(Math.round);
      const c3 = palette[2].map(Math.round);
      renderAmbientFrame(c1, c2, c3);
      renderWavesFrame(c1, c2, c3);
      if (!animRaf) {
        lastFrameMs = 0;
        animRaf = requestAnimationFrame(tickUnifiedVisuals);
      }
    } else if (animRaf) {
      cancelAnimationFrame(animRaf);
      animRaf = null;
      lastFrameMs = 0;
    }
  }

  function forceRestartVisualLoop() {
    if (animRaf !== null) {
      cancelAnimationFrame(animRaf);
      animRaf = null;
    }
    lastFrameMs = 0;
    refreshVisualState();
  }

  window.addEventListener('focus', () => {
    if (!isBgHidden) forceRestartVisualLoop();
  });
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden && !isBgHidden) forceRestartVisualLoop();
  });
  setInterval(() => {
    if (
      !isBgHidden &&
      !document.hidden &&
      animActive &&
      (fx.audioWaves || fx.ambientAura) &&
      performance.now() - lastVisualTickPerfMs > 1100
    ) {
      forceRestartVisualLoop();
    }
  }, 1200);

  function syncSettingsControls() {
    els.swWaves.classList.toggle('on', !!fx.audioWaves);
    els.swAura.classList.toggle('on', !!fx.ambientAura);
    els.auraRange.value = fx.auraIntensity;
    els.auraVal.textContent = `${fx.auraIntensity}%`;
    els.auraWrap.style.opacity = fx.ambientAura || fx.audioWaves ? '1' : '0.4';
    refreshVisualState();
    bridge.syncFxState(!!(fx.audioWaves || fx.ambientAura), fx.auraIntensity);
  }

  function setCoverPalette(colors) {
    if (!Array.isArray(colors) || colors.length < 3) return;
    targetPalette = colors.map((c) => [Number(c[0]) || 0, Number(c[1]) || 0, Number(c[2]) || 0]);
    if (!isBgHidden && (fx.audioWaves || fx.ambientAura)) {
      if (!animRaf) {
        lastFrameMs = 0;
        animRaf = requestAnimationFrame(tickUnifiedVisuals);
      }
    } else {
      for (let i = 0; i < 3; i++) {
        palette[i] = [...targetPalette[i]];
      }
    }
  }

  function toast(msg) {
    els.toast.textContent = msg;
    els.toast.classList.remove('hidden');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => els.toast.classList.add('hidden'), 2400);
  }

  function setLikedUI(isLiked) {
    els.likeBtn.classList.toggle('liked', !!isLiked);
    els.heartFill.classList.toggle('hidden', !isLiked);
    els.heartOut.classList.toggle('hidden', !!isLiked);
    els.likeBtn.title = isLiked ? 'В вашей музыке (нажмите, чтобы убрать)' : 'Добавить в Мою музыку';
  }

  function fmt(sec) {
    const s = Math.max(0, Math.floor(Number(sec) || 0));
    const h = Math.floor(s / 3600);
    const m = Math.floor((s % 3600) / 60);
    const r = s % 60;
    return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${String(r).padStart(2, '0')}` : `${m}:${String(r).padStart(2, '0')}`;
  }

  function setSubbarChips(items, onPick) {
    els.subbar.innerHTML = '';
    if (!items) {
      els.subbar.classList.add('hidden');
      document.documentElement.style.setProperty('--vkm-top-offset', '46px');
      return;
    }
    items.forEach(([label, val], idx) => {
      const b = document.createElement('button');
      b.className = 'chip' + (idx === 0 ? ' active' : '');
      b.textContent = label;
      b.addEventListener('click', () => {
        els.subbar.querySelectorAll('.chip').forEach((c) => c.classList.remove('active'));
        b.classList.add('active');
        onPick(val);
      });
      els.subbar.appendChild(b);
    });
    els.subbar.classList.remove('hidden');
    requestAnimationFrame(() => {
      const h = els.subbar.offsetHeight || 42;
      document.documentElement.style.setProperty('--vkm-top-offset', `${46 + h}px`);
    });
  }

  function highlightNav(sec) {
    activeSec = sec;
    els.navBtns.forEach((b) => b.classList.toggle('active', b.dataset.sec === sec));
    if (sec !== 'podcasts' && sec !== 'search') setSubbarChips(null);
  }

  const refreshCacheSizeUI = async () => {
    if (!bridge.getCacheStats) return;
    try {
      const st = await bridge.getCacheStats();
      if (st && st.formatted) els.spCacheVal.textContent = st.formatted;
    } catch (_) {}
  };

  const toggleSettingsPop = () => {
    const hiddenNow = els.settingsPop.classList.toggle('hidden');
    els.wSettings.classList.toggle('active', !hiddenNow);
    if (!hiddenNow) {
      refreshCacheSizeUI();
    }
  };
  els.wSettings.addEventListener('click', toggleSettingsPop);
  $('b-settings-side').addEventListener('click', toggleSettingsPop);
  $('sp-close').addEventListener('click', () => {
    els.settingsPop.classList.add('hidden');
    els.wSettings.classList.remove('active');
  });

  els.spClearCache.addEventListener('click', async () => {
    if (!bridge.clearCache) return;
    els.spClearCache.disabled = true;
    els.spClearCache.textContent = 'Очистка...';
    try {
      const res = await bridge.clearCache();
      els.spCacheVal.textContent = (res && res.formatted) || '0.0 МБ';
      toast('Кэш треков и обложек очищен (аккаунт сохранен)');
    } catch (_) {
      toast('Не удалось очистить кэш');
    } finally {
      els.spClearCache.disabled = false;
      els.spClearCache.textContent = 'Очистить';
    }
  });

  if (els.spOpenLog) {
    els.spOpenLog.addEventListener('click', () => {
      if (bridge.openLogFile) bridge.openLogFile();
      toast('Открываем файл лога vkm-player.log...');
    });
  }
  if (els.ccErrRetry) {
    els.ccErrRetry.addEventListener('click', () => {
      if (bridge.retryConnection) bridge.retryConnection();
      bridge.history('reload');
    });
  }
  if (els.ccErrLog) {
    els.ccErrLog.addEventListener('click', () => {
      if (bridge.openLogFile) bridge.openLogFile();
    });
  }

  $('opt-waves').addEventListener('click', () => {
    fx.audioWaves = !fx.audioWaves;
    saveVisualSettings(fx);
    syncSettingsControls();
  });
  $('opt-aura').addEventListener('click', () => {
    fx.ambientAura = !fx.ambientAura;
    saveVisualSettings(fx);
    syncSettingsControls();
  });

  // 144 FPS без малейших лагов: во время перетаскивания меняем GPU opacity И градиента приложения, И нижних аудио-волн!
  els.auraRange.addEventListener('input', () => {
    const v = Number(els.auraRange.value);
    fx.auraIntensity = v;
    els.auraVal.textContent = `${v}%`;
    applyVibrancyOpacity();
    if (!auraSyncTimer) {
      auraSyncTimer = setTimeout(() => {
        auraSyncTimer = null;
        bridge.syncFxState(!!(fx.audioWaves || fx.ambientAura), fx.auraIntensity);
      }, 80);
    }
  });
  // Запись на диск в localStorage — только один раз при отпускании бегунка
  els.auraRange.addEventListener('change', () => {
    saveVisualSettings(fx);
    bridge.syncFxState(!!(fx.audioWaves || fx.ambientAura), fx.auraIntensity);
  });

  // Закрытие поповера настроек по клику вне него (с учетом Shadow DOM composedPath!)
  window.addEventListener('pointerdown', (e) => {
    if (els.settingsPop.classList.contains('hidden')) return;
    const path = typeof e.composedPath === 'function' ? e.composedPath() : [];
    const sideSettingsBtn = $('b-settings-side');
    if (
      !path.includes(els.settingsPop) &&
      !path.includes(els.wSettings) &&
      (!sideSettingsBtn || !path.includes(sideSettingsBtn))
    ) {
      els.settingsPop.classList.add('hidden');
      els.wSettings.classList.remove('active');
    }
  });

  
  const tbEl = shadowRoot.querySelector('.titlebar');
  if (tbEl) {
    tbEl.addEventListener('mousedown', (e) => {
      if (e.button !== 0) return;
      if (e.target.closest('button, input, form, .nav-arrows, .search-wrap, .win-btns')) return;
      if (e.detail === 2) bridge.win('maximize');
      else ipcRenderer.send('window-drag');
    });
  }
  shadowRoot.querySelectorAll('.vkm-rz').forEach((rz) => {
    rz.addEventListener('mousedown', (e) => {
      if (e.button === 0) ipcRenderer.send('window-resize', rz.dataset.dir);
    });
  });

  $('w-min').addEventListener('click', () => bridge.win('minimize'));
  $('w-max').addEventListener('click', () => bridge.win('maximize'));
  $('w-tray').addEventListener('click', () => bridge.win('hide-to-tray'));
  $('w-close').addEventListener('click', () => bridge.win('hide-to-tray'));
  $('w-mini').addEventListener('click', () => bridge.win('toggle-mini'));
  $('c-mini2').addEventListener('click', () => bridge.win('toggle-mini'));

  $('n-back').addEventListener('click', () => bridge.history('back'));
  $('n-fwd').addEventListener('click', () => bridge.history('forward'));
  $('n-rel').addEventListener('click', () => bridge.history('reload'));

  $('b-mix').addEventListener('click', () => {
    highlightNav('general');
    bridge.cmd({ type: 'play-vk-mix' });
    toast('Запускаю персональную волну VK Микс...');
  });

  els.navBtns.forEach((btn) => {
    btn.addEventListener('click', () => {
      const sec = btn.dataset.sec;
      highlightNav(sec);
      if (sec === 'podcasts') {
        setSubbarChips(PODCAST_TOPICS, (q) => bridge.cmd({ type: 'search', query: q }));
        bridge.cmd({ type: 'search', query: PODCAST_TOPICS[0][1] });
      } else {
        bridge.cmd({ type: 'navigate-section', section: sec });
      }
    });
  });

  els.sInput.addEventListener('input', () => {
    els.sClear.classList.toggle('hidden', !els.sInput.value);
  });

  els.sClear.addEventListener('click', () => {
    els.sInput.value = '';
    els.sClear.classList.add('hidden');
    setSubbarChips(null);
    els.sInput.focus();
  });

  els.sForm.addEventListener('submit', (e) => {
    e.preventDefault();
    const q = els.sInput.value.trim();
    if (!q) return;
    lastSearchBase = q;
    highlightNav('search');
    setSubbarChips(SEARCH_FILTERS, (suf) => bridge.cmd({ type: 'search', query: lastSearchBase + suf }));
    bridge.cmd({ type: 'search', query: q });
    els.sInput.blur();
  });

  $('b-short').addEventListener('click', async () => {
    const res = await bridge.shortcut();
    if (res && res.created) toast('Ярлык создан на Рабочем столе!');
  });

  $('b-logout').addEventListener('click', () => {
    if (window.confirm('Выйти из текущего аккаунта ВКонтакте?')) bridge.logout();
  });

  $('c-play').addEventListener('click', () => bridge.cmd({ type: 'toggle-play' }));
  $('c-next').addEventListener('click', () => bridge.cmd({ type: 'next' }));
  $('c-prev').addEventListener('click', () => bridge.cmd({ type: 'prev' }));
  $('c-b15').addEventListener('click', () => bridge.cmd({ type: 'seek-relative', delta: -15 }));
  $('c-f30').addEventListener('click', () => bridge.cmd({ type: 'seek-relative', delta: 30 }));
  $('c-shuf').addEventListener('click', () => bridge.cmd({ type: 'toggle-shuffle' }));
  $('c-rep').addEventListener('click', () => bridge.cmd({ type: 'toggle-repeat' }));
  els.likeBtn.addEventListener('click', () => bridge.cmd({ type: 'toggle-like' }));

  // Управление проверкой и установкой обновлений с GitHub
  els.spCheckUpd.addEventListener('click', () => {
    els.spCheckUpd.textContent = 'Проверка...';
    els.spCheckUpd.disabled = true;
    bridge.checkUpdates();
  });
  els.ubInstall.addEventListener('click', () => {
    els.ubInstall.disabled = true;
    els.ubInstall.textContent = 'Загрузка обновления...';
    els.ubProgWrap.classList.remove('hidden');
    bridge.installUpdate();
  });
  if (els.obRetry) {
    els.obRetry.addEventListener('click', () => {
      if (bridge.retryConnection) bridge.retryConnection();
    });
  }
  const hideUpdateBanner = () => els.updBanner.classList.add('hidden');
  els.ubLater.addEventListener('click', hideUpdateBanner);
  els.ubClose.addEventListener('click', hideUpdateBanner);
  els.cbClose.addEventListener('click', () => bridge.closeChallenge());

  els.speed.addEventListener('click', () => {
    const i = RATES.findIndex((r) => Math.abs(r - curRate) < 0.01);
    const next = RATES[(i + 1) % RATES.length];
    bridge.cmd({ type: 'set-rate', rate: next });
    toast(`Скорость: ${next}x`);
  });

  els.sleep.addEventListener('click', () => {
    const nextIdx = SLEEP_CYCLE.findIndex((m) => m > sleepMin);
    sleepMin = nextIdx >= 0 ? SLEEP_CYCLE[nextIdx] : 0;
    clearInterval(sleepTimer);

    if (sleepMin === 0) {
      els.sleep.classList.remove('active');
      els.sleepB.classList.add('hidden');
      toast('Таймер сна выключен');
      return;
    }

    els.sleep.classList.add('active');
    els.sleepB.textContent = `${sleepMin}м`;
    els.sleepB.classList.remove('hidden');
    toast(`Таймер сна: ${sleepMin} мин.`);

    sleepTimer = setInterval(() => {
      sleepMin -= 1;
      if (sleepMin <= 0) {
        clearInterval(sleepTimer);
        els.sleep.classList.remove('active');
        els.sleepB.classList.add('hidden');
        bridge.cmd({ type: 'pause' });
        toast('Таймер сна остановил музыку');
      } else {
        els.sleepB.textContent = `${sleepMin}м`;
      }
    }, 60000);
  });

  function setSeekVisualRatio(ratio, previewTime) {
    const r = Math.max(0, Math.min(1, Number(ratio) || 0));
    const pct = `${(r * 100).toFixed(3)}%`;
    els.seekFill.style.width = pct;
    els.seekBar.style.setProperty('--seek-pct', pct);
    if (typeof previewTime === 'number' && Number.isFinite(previewTime)) {
      els.tCur.textContent = fmt(previewTime);
    }
  }

  function updateSeekHoverTooltip(clientX) {
    if (!els.seekTip || curDuration <= 0) return 0;
    const rect = els.seekBar.getBoundingClientRect();
    if (!rect.width || rect.width <= 0) return 0;
    const ratio = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    const px = Math.max(20, Math.min(rect.width - 20, ratio * rect.width));
    els.seekTip.style.left = `${px}px`;
    els.seekTip.textContent = fmt(ratio * curDuration);
    els.seekTip.classList.remove('hidden');
    return ratio;
  }

  let activeSeekPointerId = null;

  function abortSeekDrag() {
    if (!isDraggingSeek) return;
    isDraggingSeek = false;
    activeSeekPointerId = null;
    els.seekBar.classList.remove('dragging');
    if (els.seekTip) els.seekTip.classList.add('hidden');
  }

  function finishSeekDrag(e) {
    if (!isDraggingSeek) return;
    if (e && typeof e.pointerId === 'number' && activeSeekPointerId !== null && e.pointerId !== activeSeekPointerId) {
      return;
    }
    isDraggingSeek = false;
    const pid = activeSeekPointerId;
    activeSeekPointerId = null;
    els.seekBar.classList.remove('dragging');
    if (pid !== null) {
      try {
        els.seekBar.releasePointerCapture(pid);
      } catch (_) {}
    }
    const rect = els.seekBar.getBoundingClientRect();
    if (e && rect.width > 0 && Number.isFinite(e.clientX)) {
      dragSeekRatio = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width));
    }
    if (els.seekTip) els.seekTip.classList.add('hidden');
    if (curDuration > 0) {
      const rawTarget = dragSeekRatio * curDuration;
      seekCommittedTime = curDuration > 1 ? Math.min(Math.max(0, curDuration - 0.35), rawTarget) : rawTarget;
      seekCommitGuardUntil = performance.now() + 1450;
      const clampedRatio = curDuration > 0 ? seekCommittedTime / curDuration : dragSeekRatio;
      setSeekVisualRatio(clampedRatio, seekCommittedTime);
      bridge.cmd({ type: 'seek', time: seekCommittedTime });
    }
  }

  els.seekBar.addEventListener('pointermove', (e) => {
    if (curDuration <= 0) return;
    updateSeekHoverTooltip(e.clientX);
  });

  els.seekBar.addEventListener('pointerleave', () => {
    if (!isDraggingSeek && els.seekTip) {
      els.seekTip.classList.add('hidden');
    }
  });

  els.seekBar.addEventListener('pointerdown', (e) => {
    if (e.button !== 0 || curDuration <= 0) return;
    e.preventDefault();
    isDraggingSeek = true;
    activeSeekPointerId = typeof e.pointerId === 'number' ? e.pointerId : null;
    els.seekBar.classList.add('dragging');
    if (activeSeekPointerId !== null) {
      try {
        els.seekBar.setPointerCapture(activeSeekPointerId);
      } catch (_) {}
    }
    dragSeekRatio = updateSeekHoverTooltip(e.clientX);
    setSeekVisualRatio(dragSeekRatio, dragSeekRatio * curDuration);
  });

  const onWindowSeekPointerMove = (e) => {
    if (!isDraggingSeek || curDuration <= 0) return;
    if (typeof e.pointerId === 'number' && activeSeekPointerId !== null && e.pointerId !== activeSeekPointerId) {
      return;
    }
    dragSeekRatio = updateSeekHoverTooltip(e.clientX);
    setSeekVisualRatio(dragSeekRatio, dragSeekRatio * curDuration);
  };

  window.addEventListener('pointermove', onWindowSeekPointerMove, true);
  window.addEventListener('pointerup', finishSeekDrag, true);
  els.seekBar.addEventListener('pointerup', finishSeekDrag);
  window.addEventListener('pointercancel', abortSeekDrag, true);
  window.addEventListener('blur', abortSeekDrag);

  const endVolDrag = () => {
    isDraggingVolume = false;
  };
  els.vSlider.addEventListener('pointerdown', (e) => {
    isDraggingVolume = true;
    try {
      els.vSlider.setPointerCapture(e.pointerId);
    } catch (_) {}
  });
  els.vSlider.addEventListener('pointerup', endVolDrag);
  els.vSlider.addEventListener('pointercancel', endVolDrag);
  els.vSlider.addEventListener('lostpointercapture', endVolDrag);
  els.vSlider.addEventListener('change', endVolDrag);
  window.addEventListener('blur', endVolDrag);

  els.vSlider.addEventListener('input', () => {
    const pct = Number(els.vSlider.value);
    els.vPct.textContent = `${pct}%`;
    bridge.cmd({ type: 'set-volume', volume: pct / 100 });
  });

  const applyWheelVolumeStep = (e, showMiniToast) => {
    e.preventDefault();
    const curPct = Number(els.vSlider.value) || 0;
    const step = e.deltaY < 0 ? 4 : -4;
    const nextPct = Math.max(0, Math.min(100, curPct + step));
    els.vSlider.value = nextPct;
    els.vPct.textContent = `${nextPct}%`;
    bridge.cmd({ type: 'set-volume', volume: nextPct / 100 });
    if (showMiniToast) {
      toast(`Громкость: ${nextPct}%`);
    }
  };

  const volWrapEl = shadowRoot.querySelector('.vol-wrap');
  if (volWrapEl) {
    volWrapEl.addEventListener('wheel', (e) => applyWheelVolumeStep(e, false), { passive: false });
  }
  els.player.addEventListener(
    'wheel',
    (e) => {
      if (root.classList.contains('mini')) {
        applyWheelVolumeStep(e, true);
      }
    },
    { passive: false }
  );

  $('c-mute').addEventListener('click', () => bridge.cmd({ type: 'toggle-mute' }));

  const isTypingTarget = (el) => {
    if (!el) return false;
    const tag = (el.tagName || '').toUpperCase();
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || el.isContentEditable) return true;
    const role = el.getAttribute && el.getAttribute('role');
    return role === 'textbox' || role === 'searchbox' || role === 'slider';
  };

  window.addEventListener('keydown', (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      els.sInput.focus();
      els.sInput.select();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'm') {
      e.preventDefault();
      bridge.win('toggle-mini');
      return;
    }
    if (e.key === 'Escape') {
      if (isDraggingSeek) {
        e.preventDefault();
        abortSeekDrag();
        return;
      }
      if (!els.settingsPop.classList.contains('hidden')) {
        e.preventDefault();
        els.settingsPop.classList.add('hidden');
        els.wSettings.classList.remove('active');
        return;
      }
      return;
    }

    const typing = isTypingTarget(document.activeElement) || isTypingTarget(shadowRoot.activeElement);
    if (typing) return;

    if (e.code === 'Space' && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      bridge.cmd({ type: 'toggle-play' });
    } else if (e.key === 'ArrowLeft' && !e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
      e.preventDefault();
      bridge.cmd({ type: 'seek-relative', delta: -5 });
    } else if (e.key === 'ArrowRight' && !e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
      e.preventDefault();
      bridge.cmd({ type: 'seek-relative', delta: 5 });
    }
  });

  syncSettingsControls();

  return {
    updateMedia(d) {
      if (d.title) {
        const cleanTitle = decodeEntities(d.title);
        const nextSig = `${cleanTitle.toLowerCase()}|${decodeEntities(d.artist || '').toLowerCase()}`;
        if (lastUiTrackSig && nextSig !== lastUiTrackSig) {
          abortSeekDrag();
          seekCommitGuardUntil = 0;
        }
        lastUiTrackSig = nextSig;
        els.title.textContent = cleanTitle;
        els.title.title = cleanTitle;
      }
      if (d.artist) {
        const cleanArtist = decodeEntities(d.artist);
        els.artist.textContent = cleanArtist;
        els.artist.title = cleanArtist;
      } else if (d.isBuffering && d.title) {
        els.artist.textContent = 'Загрузка потока...';
      }
      if (d.cover) {
        smoothSetCover(d.cover);
      }
      if (typeof d.isBuffering === 'boolean') {
        if (els.cPlay) els.cPlay.classList.toggle('loading', d.isBuffering);
        if (els.coverBox) els.coverBox.classList.toggle('loading', d.isBuffering);
        els.seekBar.classList.toggle('loading', d.isBuffering);
      }
      if (typeof d.isLiked === 'boolean') {
        setLikedUI(d.isLiked);
      }
      if (typeof d.isPlaying === 'boolean') {
        isPlayingRaw = d.isPlaying;
        els.player.classList.toggle('playing', d.isPlaying);
        els.iPlay.classList.toggle('hidden', d.isPlaying);
        els.iPause.classList.toggle('hidden', !d.isPlaying);

        // Анти-моргание при переключении треков: микро-пауза 50-300 мс между песнями не дергает анимацию!
        clearTimeout(pauseDebounceTimer);
        if (d.isPlaying) {
          animActive = true;
          refreshVisualState();
        } else {
          pauseDebounceTimer = setTimeout(() => {
            if (!isPlayingRaw) {
              animActive = false;
              refreshVisualState();
            }
          }, 900);
        }
      }
      if (typeof d.duration === 'number' && d.duration >= 0) {
        curDuration = d.duration;
        els.tDur.textContent = fmt(curDuration);
      }
      if (typeof d.currentTime === 'number') {
        if (seekCommitGuardUntil > 0 && Math.abs(d.currentTime - seekCommittedTime) < 1.5) {
          seekCommitGuardUntil = 0;
        }
        if (!isDraggingSeek && performance.now() >= seekCommitGuardUntil) {
          const ratio = curDuration > 0 ? Math.min(1, Math.max(0, d.currentTime / curDuration)) : 0;
          setSeekVisualRatio(ratio, d.currentTime);
        }
      }
      if (!isDraggingVolume && typeof d.volume === 'number') {
        const pct = Math.round(d.volume * 100);
        els.vSlider.value = pct;
        els.vPct.textContent = `${pct}%`;
      }
      if (typeof d.playbackRate === 'number') {
        curRate = d.playbackRate;
        els.speed.textContent = `${curRate}x`;
        els.speed.classList.toggle('active', Math.abs(curRate - 1.0) > 0.01);
      }
      if (typeof d.shuffle === 'boolean') els.shuf.classList.toggle('active', d.shuffle);
      if (typeof d.repeat === 'boolean') els.rep.classList.toggle('active', d.repeat);
    },
    setLikedUI,
    setCoverPalette,
    clearCover: clearCoverToPlaceholder,
    getPaletteSnapshot() {
      return {
        current: palette.map((c) => c.map(Math.round)),
        target: targetPalette.map((c) => c.map(Math.round))
      };
    },
    setNetworkOnlineState(isOnline, reconnected) {
      if (!els.offBanner) return;
      clearTimeout(els._obHideTimer);
      if (!isOnline) {
        els.offBanner.classList.remove('reconnected', 'hidden-state');
        els.obSvgOff.classList.remove('hidden');
        els.obSvgOn.classList.add('hidden');
        els.obTitle.textContent = 'Нет подключения к интернету';
        els.obSub.textContent = 'Показаны сохранённые баннеры и треки из кэша • Ожидание сети...';
        els.obRetry.classList.remove('hidden');
      } else if (reconnected) {
        els.offBanner.classList.add('reconnected');
        els.offBanner.classList.remove('hidden-state');
        els.obSvgOff.classList.add('hidden');
        els.obSvgOn.classList.remove('hidden');
        els.obTitle.textContent = 'Соединение восстановлено';
        els.obSub.textContent = 'Медиатека обновляется в реальном времени...';
        els.obRetry.classList.add('hidden');
        els._obHideTimer = setTimeout(() => {
          els.offBanner.classList.add('hidden-state');
        }, 2300);
      } else {
        els.offBanner.classList.add('hidden-state');
      }
    },
    renderCachedSnapshotStage(secKey, snapshot, isOffline, handlers) {
      if (!els.curtain) return false;
      const hasPlaylists = snapshot && Array.isArray(snapshot.playlists) && snapshot.playlists.length > 0;
      const hasTracks = snapshot && Array.isArray(snapshot.tracks) && snapshot.tracks.length > 0;
      if (!hasPlaylists && !hasTracks) {
        return false;
      }

      const esc = (s) =>
        String(s || '')
          .replace(/&/g, '&amp;')
          .replace(/</g, '&lt;')
          .replace(/>/g, '&gt;')
          .replace(/"/g, '&quot;');

      const tabs = [
        ['general', 'Главная'],
        ['all', 'Моя музыка'],
        ['explore', 'Обзор'],
        ['updates', 'Обновления']
      ];

      const tabsHtml = tabs
        .map(
          ([k, lbl]) =>
            `<button type="button" class="cc-tab${k === secKey ? ' active' : ''}" data-cc-sec="${k}">${lbl}</button>`
        )
        .join('');

      const syncLabel = isOffline ? 'Автономный кэш' : 'Синхронизация в реальном времени...';
      const mixHtml =
        secKey === 'general'
          ? `<div class="cc-mix-banner" id="cc-mix-go">
               <div class="cc-mix-play"><svg viewBox="0 0 24 24"><path d="M8 5v14l11-7z"/></svg></div>
               <div class="cc-mix-title">Слушать VK Микс</div>
               <div class="cc-mix-sub">Музыкальные рекомендации для вас</div>
             </div>`
          : '';

      const plHtml = hasPlaylists
        ? `<div class="cc-card">
             <div class="cc-sec-head"><span>Плейлисты и подборки</span></div>
             <div class="cc-pl-row">
               ${snapshot.playlists
                 .slice(0, 8)
                 .map(
                   (pl, idx) => `
                 <div class="cc-pl-item" data-cc-pl="${idx}">
                   ${pl.thumb ? `<img class="cc-pl-cov" src="${esc(pl.thumb)}" alt="" />` : `<div class="cc-pl-cov"></div>`}
                   <div class="cc-pl-name">${esc(pl.title)}</div>
                   <div class="cc-pl-sub">${esc(pl.sub || '')}</div>
                 </div>`
                 )
                 .join('')}
             </div>
           </div>`
        : '';

      const trHtml = hasTracks
        ? `<div class="cc-card">
             <div class="cc-sec-head"><span>${secKey === 'all' ? 'Мои треки' : 'Недавно прослушанные и треки'}</span></div>
             <div class="cc-tracks-grid">
               ${snapshot.tracks
                 .slice(0, 28)
                 .map(
                   (tr, idx) => `
                 <div class="cc-tr" data-cc-tr="${idx}">
                   ${
                     tr.thumb
                       ? `<img class="cc-tr-cov" src="${esc(tr.thumb)}" alt="" />`
                       : `<div class="cc-tr-ph"><svg viewBox="0 0 24 24"><path d="M12 3v10.55A4 4 0 1 0 14 17V7h4V3h-6z"/></svg></div>`
                   }
                   <div class="cc-tr-meta">
                     <div class="cc-tr-t">${esc(tr.title)}</div>
                     <div class="cc-tr-a">${esc(tr.artist)}</div>
                   </div>
                   <div class="cc-tr-d">${esc(tr.durText || '')}</div>
                 </div>`
                 )
                 .join('')}
             </div>
           </div>`
        : '';

      els.curtain.innerHTML = `
        <div class="cc-stage" id="cc-stage">
          <div class="cc-card">
            <div class="cc-top-tabs">
              <div class="cc-tabs-left">${tabsHtml}</div>
              <div class="cc-sync-pill"><span class="cc-sync-dot"></span><span>${syncLabel}</span></div>
            </div>
            ${mixHtml}
          </div>
          ${plHtml}
          ${trHtml}
        </div>
      `;

      els.curtain.querySelectorAll('[data-cc-sec]').forEach((btn) => {
        btn.addEventListener('click', () => {
          const s = btn.getAttribute('data-cc-sec');
          if (handlers && handlers.onSelectSection) handlers.onSelectSection(s);
        });
      });

      const mixEl = els.curtain.querySelector('#cc-mix-go');
      if (mixEl) {
        mixEl.addEventListener('click', () => {
          if (handlers && handlers.onPlayMix) handlers.onPlayMix();
        });
      }

      els.curtain.querySelectorAll('[data-cc-tr]').forEach((row) => {
        row.addEventListener('click', () => {
          els.curtain.querySelectorAll('.cc-tr').forEach((r) => r.classList.remove('queued'));
          row.classList.add('queued');
          const idx = Number(row.getAttribute('data-cc-tr'));
          const tr = snapshot.tracks[idx];
          if (tr && handlers && handlers.onPickTrack) handlers.onPickTrack(tr);
        });
      });

      els.curtain.querySelectorAll('[data-cc-pl]').forEach((card) => {
        card.addEventListener('click', () => {
          const idx = Number(card.getAttribute('data-cc-pl'));
          const pl = snapshot.playlists[idx];
          if (pl && handlers && handlers.onPickPlaylist) handlers.onPickPlaylist(pl);
        });
      });

      return true;
    },
    setBackgroundHidden(hidden) {
      isBgHidden = !!hidden;
      root.classList.toggle('tray-hidden', !!hidden);
      if (!hidden) {
        forceRestartVisualLoop();
      } else {
        refreshVisualState();
      }
    },
    toggleAllFxFromTray() {
      const anyOn = !!(fx.audioWaves || fx.ambientAura);
      const nextState = !anyOn;
      fx.audioWaves = nextState;
      fx.ambientAura = nextState;
      saveVisualSettings(fx);
      syncSettingsControls();
      toast(nextState ? 'Анимации и градиент включены' : 'Все анимации отключены');
    },
    toast,
    updateRoute(sec) {
      if (sec && activeSec !== 'podcasts') highlightNav(sec);
    },
    setMiniMode(mini) {
      root.classList.toggle('mini', !!mini);
      document.documentElement.classList.toggle('vkm-mini-active', !!mini);
      if (mini) {
        window.scrollTo(0, 0);
        refreshVisualState();
      }
    },
    handleUpdateState(u) {
      if (!u || !u.status) return;
      els.spCheckUpd.disabled = false;
      els.spCheckUpd.textContent = 'Проверить обновления';

      if (u.status === 'checking') {
        els.spCheckUpd.disabled = true;
        els.spCheckUpd.textContent = 'Проверка...';
      } else if (u.status === 'up-to-date') {
        toast(`У вас установлена актуальная версия (v${u.currentVersion || bridge.appVersion})`);
      } else if (u.status === 'available') {
        els.ubBadge.textContent = `НОВАЯ ВЕРСИЯ v${u.latestVersion}`;
        els.ubTitle.textContent = `Установить обновление VK Музыка v${u.latestVersion}?`;
        els.ubNotes.textContent =
          u.notes || 'Доступна свежая версия. После установки приложение автоматически перезапустится.';
        els.ubProgWrap.classList.add('hidden');
        els.ubInstall.disabled = false;
        els.ubInstall.textContent = 'Установить и перезапустить';
        els.ubLater.classList.remove('hidden');
        els.updBanner.classList.remove('hidden');
      } else if (u.status === 'downloading') {
        const pct = Math.max(0, Math.min(100, Number(u.percent) || 0));
        els.updBanner.classList.remove('hidden');
        els.ubProgWrap.classList.remove('hidden');
        els.ubProgFill.style.width = `${pct}%`;
        els.ubProgTxt.textContent = `Скачивание обновления v${u.latestVersion || ''}... ${pct}%`;
        els.ubInstall.disabled = true;
        els.ubInstall.textContent = `${pct}%`;
        els.ubLater.classList.add('hidden');
      } else if (u.status === 'installing') {
        els.updBanner.classList.remove('hidden');
        els.ubProgWrap.classList.remove('hidden');
        els.ubProgFill.style.width = '100%';
        els.ubProgTxt.textContent = 'Установка обновления и автоматический перезапуск...';
        els.ubInstall.disabled = true;
        els.ubInstall.textContent = 'Перезапуск...';
        els.ubLater.classList.add('hidden');
      } else if (u.status === 'error') {
        els.ubInstall.disabled = false;
        els.ubInstall.textContent = 'Повторить попытку';
        els.ubLater.classList.remove('hidden');
        toast(u.message || 'Не удалось проверить обновления');
      }
    },
    setChallengeModalOpen(isOpen) {
      els.chBackdrop.classList.toggle('hidden', !isOpen);
    },
    showCurtainLoaderState(titleText, subText) {
      if (!els.curtain || !els.ccLoader) return;
      els.curtain.classList.remove('settled', 'error-mode');
      if (els.ccLogoOrb) els.ccLogoOrb.classList.remove('error');
      if (els.ccLoaderTitle && titleText) els.ccLoaderTitle.textContent = titleText;
      if (els.ccLoaderSub && subText) els.ccLoaderSub.textContent = subText;
      if (els.ccErrBox) els.ccErrBox.classList.add('hidden');
    },
    showCurtainDiagnosticError(titleText, reasonText) {
      if (!els.curtain || !els.ccLoader) return;
      els.curtain.classList.remove('settled');
      els.curtain.classList.add('error-mode');
      if (els.ccLogoOrb) els.ccLogoOrb.classList.add('error');
      if (els.ccLoaderTitle) {
        els.ccLoaderTitle.textContent = titleText || 'Не удалось загрузить интерфейс медиатеки';
      }
      if (els.ccLoaderSub) {
        els.ccLoaderSub.textContent = 'Приложение сохранило оболочку и записало подробности в лог-файл:';
      }
      if (els.ccErrReason) {
        els.ccErrReason.textContent =
          reasonText || 'Сервер ВКонтакте не ответил вовремя или соединение было прервано.';
      }
      if (els.ccErrBox) {
        els.ccErrBox.classList.remove('hidden');
      }
    },
    isVisualLoopRunning() {
      return animRaf !== null;
    },
    setCurtainSettled(isSettled) {
      if (!els.curtain) return;
      if (!isSettled) {
        els.curtain.style.transition = 'none';
        els.curtain.classList.remove('settled', 'error-mode');
        if (els.ccLogoOrb) els.ccLogoOrb.classList.remove('error');
        if (els.ccErrBox) els.ccErrBox.classList.add('hidden');
        void els.curtain.offsetWidth;
        els.curtain.style.transition = '';
      } else {
        els.curtain.classList.add('settled');
      }
    }
  };
}

const assets = ipcRenderer.sendSync('get-vk-assets-sync') || {};

function arePageStylesheetsLoaded() {
  try {
    const links = document.querySelectorAll('link[rel="stylesheet"]');
    for (const lnk of links) {
      if (!lnk.sheet && !lnk.disabled) return false;
    }
    return true;
  } catch (_) {
    return true;
  }
}

function runWhenRootReady(fn) {
  if (document.documentElement) {
    fn();
    return;
  }
  const obs = new MutationObserver(() => {
    if (document.documentElement) {
      obs.disconnect();
      fn();
    }
  });
  obs.observe(document, { childList: true });
  window.addEventListener(
    'DOMContentLoaded',
    () => {
      obs.disconnect();
      fn();
    },
    { once: true }
  );
}

// Фирменная единая шапка приложения 46px + нижнее фоновое свечение для экранов входа, проверки и загрузки
// Использует Constructable Stylesheets (adoptedStyleSheets), которые не блокируются строгим CSP на id.vk.ru!
function mountUnifiedStandaloneFrame(subtitleText, showTransitLoader = false) {
  if (document.getElementById('vkm-auth-titlebar')) return;
  const host = document.createElement('div');
  host.id = 'vkm-auth-titlebar';
  const sr = host.attachShadow({ mode: 'open' });
  const frameCss = `
    :host { all: initial; }
    * { box-sizing: border-box; margin: 0; padding: 0; }
    .bar {
      position: fixed; top: 0; left: 0; right: 0; height: 46px;
      background: rgba(12, 12, 18, 0.72);
      -webkit-backdrop-filter: blur(24px) saturate(180%);
      backdrop-filter: blur(24px) saturate(180%);
      border-bottom: 1px solid rgba(255, 255, 255, 0.12);
      box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.14);
      display: flex; align-items: center; justify-content: space-between;
      padding: 0 6px 0 14px; z-index: 2147483647; -webkit-app-region: drag;
      font-family: 'Segoe UI Variable Display', 'Segoe UI', system-ui, sans-serif; color: #fff; user-select: none;
    }
    .left { display: flex; align-items: center; gap: 10px; }
    .brand-icon {
      width: 27px; height: 27px; border-radius: 8px;
      background: linear-gradient(135deg, #0077ff 0%, #8f2bff 52%, #ff2a8a 100%);
      display: flex; align-items: center; justify-content: center; gap: 2px;
      box-shadow: inset 0 1px 0 rgba(255,255,255,0.35), 0 4px 14px rgba(143, 43, 255, 0.35);
    }
    .brand-icon i { display: block; width: 2.3px; border-radius: 99px; background: #fff; }
    .brand-icon i:nth-child(1) { height: 6px; }
    .brand-icon i:nth-child(2) { height: 12px; }
    .brand-icon i:nth-child(3) { height: 16px; }
    .brand-icon i:nth-child(4) { height: 11px; }
    .brand-icon i:nth-child(5) { height: 6px; }
    .name { font-size: 14px; font-weight: 700; color: #ffffff; }
    .beta {
      font-size: 9.5px; font-weight: 800; letter-spacing: 0.6px; color: #e9d5ff;
      padding: 2px 6px; border-radius: 99px;
      background: rgba(168, 85, 247, 0.22); border: 1px solid rgba(192, 132, 252, 0.38);
    }
    .sub {
      font-size: 11.5px; font-weight: 600; color: #c4b5fd;
      padding: 2px 10px; border-radius: 99px;
      background: rgba(255, 255, 255, 0.07); border: 1px solid rgba(255, 255, 255, 0.14);
    }
    .btns { display: flex; gap: 2px; -webkit-app-region: no-drag; }
    button {
      width: 36px; height: 30px; border: none; border-radius: 7px;
      background: transparent; color: #9a9aa6; cursor: pointer; font-size: 13px;
    }
    button:hover { color: #ffffff; background: rgba(255,255,255,0.1); }
    button.cl:hover { background: #e11d48; color: #fff; }
    .ambient {
      position: fixed; left: 0; right: 0; bottom: 0; height: 48vh; pointer-events: none; z-index: 0;
      background: radial-gradient(ellipse at 50% 100%, rgba(138, 45, 255, 0.24) 0%, rgba(0, 119, 255, 0.10) 45%, transparent 75%);
    }
    .loader-wrap {
      position: fixed; inset: 46px 0 0 0; background: #000000;
      display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 16px;
      z-index: 2147483640; font-family: 'Segoe UI Variable Display', 'Segoe UI', system-ui, sans-serif; color: #f4f4f6;
      opacity: 1; transition: opacity 0.2s ease; padding: 24px; text-align: center;
    }
    .loader-wrap.settled {
      opacity: 0; pointer-events: none;
    }
    .music-orb {
      width: 78px; height: 78px; border-radius: 24px;
      background: linear-gradient(145deg, rgba(255,255,255,0.14) 0%, rgba(255,255,255,0.04) 100%);
      border: 1px solid rgba(255,255,255,0.22);
      box-shadow: inset 0 1px 0 rgba(255,255,255,0.32), 0 18px 46px rgba(138, 56, 255, 0.34);
      display: flex; align-items: center; justify-content: center; gap: 4.5px;
      position: relative;
    }
    .music-orb::before {
      content: ""; position: absolute; inset: -10px; border-radius: 30px;
      background: radial-gradient(circle, rgba(143,43,255,0.36) 0%, rgba(0,119,255,0.16) 55%, transparent 75%);
      z-index: -1; animation: orbGlow 2.1s ease-in-out infinite alternate;
    }
    .music-orb i {
      display: block; width: 5px; border-radius: 99px;
      background: linear-gradient(180deg, #ffffff 0%, #c4b5fd 55%, #38bdf8 100%);
      animation: eqBounce 0.92s ease-in-out infinite alternate;
    }
    .music-orb i:nth-child(1) { height: 16px; animation-delay: 0.00s; }
    .music-orb i:nth-child(2) { height: 30px; animation-delay: 0.14s; }
    .music-orb i:nth-child(3) { height: 38px; animation-delay: 0.28s; }
    .music-orb i:nth-child(4) { height: 26px; animation-delay: 0.18s; }
    .music-orb i:nth-child(5) { height: 15px; animation-delay: 0.06s; }
    @keyframes eqBounce {
      0% { transform: scaleY(0.42); opacity: 0.72; }
      100% { transform: scaleY(1.08); opacity: 1; }
    }
    @keyframes orbGlow {
      0% { transform: scale(0.92); opacity: 0.65; }
      100% { transform: scale(1.08); opacity: 1; }
    }
    .lw-title { font-size: 16px; font-weight: 700; color: #ffffff; }
    .lw-sub { font-size: 12.5px; color: #9a9aa8; max-width: 420px; line-height: 1.45; }
    .lw-err {
      margin-top: 6px; padding: 14px 18px; border-radius: 16px; max-width: 460px;
      background: rgba(24, 16, 28, 0.78); border: 1px solid rgba(251, 113, 133, 0.36);
      box-shadow: inset 0 1px 0 rgba(255,255,255,0.12), 0 16px 40px rgba(0,0,0,0.75);
      display: none; flex-direction: column; gap: 11px; align-items: center;
    }
    .lw-err.vis { display: flex; }
    .lw-err-txt { font-size: 12px; color: #fda4af; line-height: 1.4; }
    .lw-actions { display: flex; gap: 8px; flex-wrap: wrap; justify-content: center; }
    .lw-btn {
      width: auto; height: 32px; padding: 0 14px; border-radius: 9px; font-size: 12px; font-weight: 600;
      background: rgba(255,255,255,0.09); border: 1px solid rgba(255,255,255,0.16); color: #fff;
    }
    .lw-btn.pri { background: #ffffff; color: #000000; border-color: #ffffff; }
    .rz { position: fixed; z-index: 2147483648; -webkit-app-region: no-drag; }
    .rz.n { top: 0; left: 10px; right: 10px; height: 5px; cursor: ns-resize; }
    .rz.s { bottom: 0; left: 10px; right: 10px; height: 5px; cursor: ns-resize; }
    .rz.w { left: 0; top: 10px; bottom: 10px; width: 5px; cursor: ew-resize; }
    .rz.e { right: 0; top: 10px; bottom: 10px; width: 5px; cursor: ew-resize; }
    .rz.nw { top: 0; left: 0; width: 10px; height: 10px; cursor: nwse-resize; }
    .rz.ne { top: 0; right: 0; width: 10px; height: 10px; cursor: nesw-resize; }
    .rz.sw { bottom: 0; left: 0; width: 10px; height: 10px; cursor: nesw-resize; }
    .rz.se { bottom: 0; right: 0; width: 10px; height: 10px; cursor: nwse-resize; }
  `;
  try {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(frameCss);
    sr.adoptedStyleSheets = [sheet];
  } catch (_) {
    const st = document.createElement('style');
    st.textContent = frameCss;
    sr.appendChild(st);
  }

  const wrap = document.createElement('div');
  wrap.innerHTML = `
    <div class="rz n" data-dir="North"></div>
    <div class="rz s" data-dir="South"></div>
    <div class="rz w" data-dir="West"></div>
    <div class="rz e" data-dir="East"></div>
    <div class="rz nw" data-dir="NorthWest"></div>
    <div class="rz ne" data-dir="NorthEast"></div>
    <div class="rz sw" data-dir="SouthWest"></div>
    <div class="rz se" data-dir="SouthEast"></div>
    <div class="ambient"></div>
    <div class="bar">
      <div class="left">
        <div class="brand-icon"><i></i><i></i><i></i><i></i><i></i></div>
        <span class="name">VK Музыка</span>
        <span class="beta">BETA</span>
        <span class="sub">${subtitleText}</span>
      </div>
      <div class="btns">
        <button id="a-min" title="Свернуть">—</button>
        <button id="a-max" title="Развернуть">□</button>
        <button id="a-cl" class="cl" title="Свернуть в трей">✕</button>
      </div>
    </div>
    <div class="loader-wrap" id="a-curtain">
      <div class="music-orb"><i></i><i></i><i></i><i></i><i></i></div>
      <div class="lw-title" id="a-lw-title">${showTransitLoader ? 'Загружаем вашу медиатеку VK Музыки' : 'Подготовка защищённого окна'}</div>
      <div class="lw-sub" id="a-lw-sub">${showTransitLoader ? 'Синхронизируем профиль и переходим к вашим плейлистам...' : 'Подождите секунду...'}</div>
      <div class="lw-err" id="a-lw-err">
        <div class="lw-err-txt" id="a-lw-err-txt"></div>
        <div class="lw-actions">
          <button type="button" class="lw-btn pri" id="a-go-music">Открыть Музыку</button>
          <button type="button" class="lw-btn" id="a-relogin">Войти заново</button>
          <button type="button" class="lw-btn" id="a-open-log">Открыть лог</button>
        </div>
      </div>
    </div>
  `;
  sr.appendChild(wrap);
  document.documentElement.appendChild(host);
  
  const authBar = sr.querySelector('.bar');
  if (authBar) {
    authBar.addEventListener('mousedown', (e) => {
      if (e.button !== 0 || e.target.closest('button, .btns')) return;
      if (e.detail === 2) ipcRenderer.send('window-control', 'maximize');
      else ipcRenderer.send('window-drag');
    });
  }
  sr.querySelectorAll('.rz').forEach((rz) => {
    rz.addEventListener('mousedown', (e) => {
      if (e.button === 0) ipcRenderer.send('window-resize', rz.dataset.dir);
    });
  });

  // Если vk.ru открыл гостевую оболочку с кнопкой «Войти» вместо карточки QR — автоматически переходим к форме QR под черной шторкой!
  const ensureDirectQrForm = () => {
    try {
      if (window.location.hostname.includes('id.vk.')) return true;
      const hasLoginForm = !!document.querySelector(
        '#index_login, .VkIdForm, svg[class*="QRCode"], [class*="QrCode"], [class*="promoBoxWithQr"], input[name="login"], input[type="tel"]'
      );
      if (hasLoginForm) return true;
      const loginBtns = Array.from(document.querySelectorAll('button, a[href*="id.vk."], a[href*="/login"]'));
      const guestLoginBtn = loginBtns.find((b) => /^войти$/i.test((b.textContent || '').trim()));
      if (guestLoginBtn) {
        guestLoginBtn.click();
        return false;
      }
    } catch (_) {}
    return true;
  };

  sr.getElementById('a-min').addEventListener('click', () => ipcRenderer.send('window-control', 'minimize'));
  sr.getElementById('a-max').addEventListener('click', () => ipcRenderer.send('window-control', 'maximize'));
  sr.getElementById('a-cl').addEventListener('click', () => ipcRenderer.send('window-control', 'hide-to-tray'));
  const aGoMusic = sr.getElementById('a-go-music');
  if (aGoMusic) aGoMusic.addEventListener('click', () => window.location.replace('https://vk.ru/audio'));
  const aRelogin = sr.getElementById('a-relogin');
  if (aRelogin) aRelogin.addEventListener('click', () => window.location.replace('https://vk.ru/login'));
  const aOpenLog = sr.getElementById('a-open-log');
  if (aOpenLog) aOpenLog.addEventListener('click', () => ipcRenderer.send('vkm:open-log-file'));

  if (showTransitLoader) {
    setTimeout(() => {
      const errEl = sr.getElementById('a-lw-err');
      const errTxt = sr.getElementById('a-lw-err-txt');
      const titleEl = sr.getElementById('a-lw-title');
      if (errEl && errTxt) {
        const reason = navigator.onLine === false
          ? 'Отсутствует подключение к интернету во время перехода в медиатеку.'
          : `Превышено время ожидания перенаправления с промежуточной страницы (${window.location.pathname || '/'}).`;
        vkmLog('ERROR', 'TRANSIT_TIMEOUT', `${reason} url=${window.location.href}`);
        if (titleEl) titleEl.textContent = 'Задержка перехода в медиатеку';
        errTxt.textContent = `Причина: ${reason}`;
        errEl.classList.add('vis');
      }
    }, 9500);
  } else {
    const aCurtain = sr.getElementById('a-curtain');
    const liftAuthCurtain = () => {
      if (aCurtain) aCurtain.classList.add('settled');
    };
    const checkAuthReady = () => {
      if (document.readyState !== 'loading' && arePageStylesheetsLoaded() && ensureDirectQrForm()) {
        setTimeout(liftAuthCurtain, 45);
      } else {
        setTimeout(liftAuthCurtain, 480);
      }
    };
    if (document.readyState !== 'loading') checkAuthReady();
    else window.addEventListener('DOMContentLoaded', checkAuthReady, { once: true });
    window.addEventListener('load', liftAuthCurtain, { once: true });
    window.addEventListener('beforeunload', () => {
      if (aCurtain) {
        aCurtain.style.transition = 'none';
        aCurtain.classList.remove('settled');
      }
    });
  }
}

const initialHref = window.location.href;
vkmLog('INFO', 'ROUTE_INIT', `Preload started on href=${initialHref}`);

if (isChallengeUrl(initialHref)) {
  webFrame.insertCSS(UNIFIED_CHALLENGE_DARK_CSS);
  try {
    window.close = () => ipcRenderer.send('vkm:challenge-done');
  } catch (_) {}
  runWhenRootReady(() => {
    // Если проверка открыта во встроенной карточке поверх плеера (ширина <= 500px), внешняя шапка уже есть у главного окна!
    if (!window.innerWidth || window.innerWidth > 500) {
      mountUnifiedStandaloneFrame('Подтверждение безопасности', false);
    }
  });
} else if (isStandaloneVkIdUrl(initialHref) || isVkSiteLoginPageUrl(initialHref)) {
  webFrame.insertCSS(UNIFIED_AUTH_DARK_CSS);
  runWhenRootReady(() => {
    mountUnifiedStandaloneFrame('Вход в аккаунт', false);
  });
} else if (!isMusicPageOrLocalTestUrl(initialHref)) {
  // Транзитные страницы после входа (/feed и др.) полностью закрыты черным экраном загрузки — сайт ВК не мелькает ни на 1 мс!
  webFrame.insertCSS(TRANSIT_SHIELD_CSS);
  runWhenRootReady(() => {
    mountUnifiedStandaloneFrame('Синхронизация входа', true);
  });
} else {
  if (assets.vkCleanCss) {
    webFrame.insertCSS(assets.vkCleanCss);
  }
  if (assets.hookJs) {
    webFrame.executeJavaScript(assets.hookJs).catch(() => {});
  }

  let shellController = null;
  let detectedUserId = '';
  let lastExtractedCoverUrl = '';
  let lastPalette = null;
  let fxActiveFlag = true;
  let userShuffleDesired = false;
  let playbackOriginSection = '';
  let sessionPlaybackStarted = false;
  let coldStartSeed = null;
  let lastAppliedTrackKey = '';
  let lastPersistedTrackKey = '';
  let currentTrackInfo = { audioId: '', title: '', artist: '', cover: '', duration: 0 };
  const sessionLikedOverrides = new Map();
  const shufflePlayedIndices = new Set();

  function retireColdStartSeed() {
    if (!sessionPlaybackStarted) {
      sessionPlaybackStarted = true;
      coldStartSeed = null;
    }
  }

  // Находит встроенную верхнюю панель плеера ВК ТОЛЬКО для нажатия штатных кнопок Shuffle и Лайк (НИКОГДА не используется для угадывания обложек!)
  function findVkInlinePlayerBar() {
    const sections = document.querySelectorAll('#spa_layout_content section');
    for (const sec of sections) {
      if (sec.querySelector('[role="tablist"], [data-testentitytag="audio"]')) continue;
      if (!sec.querySelector('svg[class*="repeat_"]')) continue;
      if (sec.querySelector('svg[class*="volume_"], svg[class*="mute_"], svg[class*="shuffle_"]')) {
        return sec;
      }
    }
    return null;
  }

  // Безопасно синхронизирует нативную кнопку «Перемешать» ВК и уведомляет медиа-хук, активна ли нативная очередь Shuffle ВК
  function syncVkInlineShuffleState(desired) {
    userShuffleDesired = !!desired;
    if (!userShuffleDesired) {
      shufflePlayedIndices.clear();
      window.dispatchEvent(
        new CustomEvent('__vkm_exec_cmd', { detail: { type: 'shuffle-sync-state', synced: false } })
      );
    }
    const bar = findVkInlinePlayerBar();
    if (!bar) {
      window.dispatchEvent(
        new CustomEvent('__vkm_exec_cmd', { detail: { type: 'shuffle-sync-state', synced: false } })
      );
      return false;
    }
    const shufSvg = bar.querySelector('svg[class*="shuffle_"]');
    const shufBtn = shufSvg && (shufSvg.closest('button') || shufSvg.closest('[role="button"]'));
    if (!shufBtn) {
      window.dispatchEvent(
        new CustomEvent('__vkm_exec_cmd', { detail: { type: 'shuffle-sync-state', synced: false } })
      );
      return false;
    }

    const hasTestAttr = shufBtn.hasAttribute('data-testactive');
    const hasAriaAttr = shufBtn.hasAttribute('aria-pressed');
    if (!hasTestAttr && !hasAriaAttr) {
      window.dispatchEvent(
        new CustomEvent('__vkm_exec_cmd', { detail: { type: 'shuffle-sync-state', synced: false } })
      );
      return false;
    }

    const isVkActive = hasTestAttr
      ? shufBtn.getAttribute('data-testactive') === 'true'
      : shufBtn.getAttribute('aria-pressed') === 'true';
    if (isVkActive !== userShuffleDesired) {
      shufBtn.click();
    }
    window.dispatchEvent(
      new CustomEvent('__vkm_exec_cmd', { detail: { type: 'shuffle-sync-state', synced: userShuffleDesired } })
    );
    return true;
  }

  const localPaletteCache = new Map();
  let samplerCanvas = null;
  let samplerCtx = null;
  let thumbCanvas = null;
  let thumbCtx = null;

  function rgbToHsvJs(r, g, b) {
    const rf = r / 255;
    const gf = g / 255;
    const bf = b / 255;
    const max = Math.max(rf, gf, bf);
    const min = Math.min(rf, gf, bf);
    const d = max - min;
    let h = 0;
    if (d >= 1e-5) {
      if (Math.abs(max - rf) < 1e-5) h = 60 * (((gf - bf) / d + 6) % 6);
      else if (Math.abs(max - gf) < 1e-5) h = 60 * ((bf - rf) / d + 2);
      else h = 60 * ((rf - gf) / d + 4);
    }
    const s = max < 1e-5 ? 0 : d / max;
    return [h, s, max];
  }

  function hsvToRgbJs(h, s, v) {
    const c = v * s;
    const hh = ((h % 360) + 360) % 360;
    const x = c * (1 - Math.abs(((hh / 60) % 2) - 1));
    const m = v - c;
    let r1 = 0, g1 = 0, b1 = 0;
    if (hh < 60) { r1 = c; g1 = x; }
    else if (hh < 120) { r1 = x; g1 = c; }
    else if (hh < 180) { g1 = c; b1 = x; }
    else if (hh < 240) { g1 = x; b1 = c; }
    else if (hh < 300) { r1 = x; b1 = c; }
    else { r1 = c; b1 = x; }
    return [
      Math.max(0, Math.min(255, Math.round((r1 + m) * 255))),
      Math.max(0, Math.min(255, Math.round((g1 + m) * 255))),
      Math.max(0, Math.min(255, Math.round((b1 + m) * 255)))
    ];
  }

  function liftNeutralToneJs(rgb) {
    const [h, s, v] = rgbToHsvJs(rgb[0], rgb[1], rgb[2]);
    return hsvToRgbJs(h, Math.max(0, Math.min(0.18, s)), Math.max(0.52, Math.min(0.82, v * 1.25)));
  }

  function liftPreservingHueJs(rgb) {
    const [h, s, v] = rgbToHsvJs(rgb[0], rgb[1], rgb[2]);
    const sOut = Math.max(Math.min(s, 0.18), Math.min(0.92, s * 1.16));
    const vOut = Math.max(0.68, Math.min(0.95, v * 1.26));
    return hsvToRgbJs(h, sOut, vOut);
  }

  function analogousShadeJs(rgb, hueDelta, satMul, valMul) {
    const [h, s, v] = rgbToHsvJs(rgb[0], rgb[1], rgb[2]);
    return hsvToRgbJs(
      (h + hueDelta + 360) % 360,
      Math.max(0.04, Math.min(0.94, s * satMul)),
      Math.max(0.48, Math.min(0.95, v * valMul))
    );
  }

  // Точный кластерный алгоритм (32x32, 24 корзины по Hue) с защитой от темного JPEG-шума (chroma >= 22, площадь >= 3.2%):
  // 0% случайных неоновых всплесков на темных обложках и 100% совпадение с визуальным цветом обложки!
  function computeVibrantPaletteFromRgba(rgba, side = 32) {
    const clusters = Array.from({ length: 24 }, () => ({ r: 0, g: 0, b: 0, w: 0, n: 0 }));
    const gray = { r: 0, g: 0, b: 0, w: 0, n: 0 };
    let visiblePx = 0;
    let chromaticPx = 0;
    const half = (side - 1) * 0.5;

    for (let y = 0; y < side; y++) {
      for (let x = 0; x < side; x++) {
        const idx = (y * side + x) * 4;
        if (rgba[idx + 3] < 128) continue;
        const r = rgba[idx];
        const g = rgba[idx + 1];
        const b = rgba[idx + 2];
        const maxC = Math.max(r, g, b);
        const minC = Math.min(r, g, b);
        const chroma = maxC - minC;
        if (maxC < 22) continue;

        const [h, s, v] = rgbToHsvJs(r, g, b);
        visiblePx++;
        const cx = Math.abs(x - half) / (side * 0.5);
        const cy = Math.abs(y - half) / (side * 0.5);
        const centerBias = 1.20 - 0.30 * Math.max(cx, cy);

        if (chroma >= 22 && s >= 0.14 && !(v > 0.95 && s < 0.20)) {
          chromaticPx++;
          const bin = Math.min(23, Math.floor(h / 15));
          const w = centerBias * (0.55 + 0.45 * Math.sqrt(s)) * (0.40 + 0.60 * v);
          clusters[bin].r += r * w;
          clusters[bin].g += g * w;
          clusters[bin].b += b * w;
          clusters[bin].w += w;
          clusters[bin].n += 1;
        } else {
          const w = centerBias * (0.35 + 0.65 * v);
          gray.r += r * w;
          gray.g += g * w;
          gray.b += b * w;
          gray.w += w;
          gray.n += 1;
        }
      }
    }

    if (visiblePx === 0) return [[92, 98, 118], [72, 78, 96], [112, 118, 138]];

    const neutralRgb =
      gray.w > 0
        ? liftNeutralToneJs([
            Math.round(gray.r / gray.w),
            Math.round(gray.g / gray.w),
            Math.round(gray.b / gray.w)
          ])
        : [152, 158, 174];

    if (chromaticPx < visiblePx * 0.07) {
      return [
        neutralRgb,
        analogousShadeJs(neutralRgb, -6, 0.95, 0.86),
        analogousShadeJs(neutralRgb, 6, 0.95, 1.08)
      ];
    }

    const binDist = (a, b) => {
      const d = Math.abs(a - b);
      return Math.min(d, 24 - d);
    };

    const minClusterPx = Math.max(12, Math.ceil(visiblePx * 0.032));
    const ranked = [];
    for (let i = 0; i < 24; i++) {
      const p = (i + 23) % 24;
      const nx = (i + 1) % 24;
      const windowPx = clusters[i].n + Math.floor(clusters[p].n / 2) + Math.floor(clusters[nx].n / 2);
      if (clusters[i].n < 4 || windowPx < minClusterPx) continue;
      const tw = clusters[i].w + clusters[p].w * 0.35 + clusters[nx].w * 0.35;
      if (tw <= 0.001) continue;
      const mr = Math.round((clusters[i].r + clusters[p].r * 0.35 + clusters[nx].r * 0.35) / tw);
      const mg = Math.round((clusters[i].g + clusters[p].g * 0.35 + clusters[nx].g * 0.35) / tw);
      const mb = Math.round((clusters[i].b + clusters[p].b * 0.35 + clusters[nx].b * 0.35) / tw);
      ranked.push({ bin: i, score: tw, px: windowPx, rgb: liftPreservingHueJs([mr, mg, mb]) });
    }

    ranked.sort((a, b) => b.score - a.score);
    if (ranked.length === 0) {
      return [
        neutralRgb,
        analogousShadeJs(neutralRgb, -6, 0.95, 0.86),
        analogousShadeJs(neutralRgb, 6, 0.95, 1.08)
      ];
    }

    const primary = ranked[0];
    const c1 = primary.rgb;
    const sec = ranked
      .slice(1)
      .find((c) => binDist(primary.bin, c.bin) >= 3 && c.score >= primary.score * 0.18 && c.px >= minClusterPx);
    const c2 = sec ? sec.rgb : gray.n > visiblePx * 0.55 ? neutralRgb : analogousShadeJs(c1, -7, 0.92, 0.85);
    const ter = ranked
      .slice(1)
      .find(
        (c) =>
          binDist(primary.bin, c.bin) >= 3 &&
          (!sec || binDist(sec.bin, c.bin) >= 3) &&
          c.score >= primary.score * 0.16 &&
          c.px >= minClusterPx
      );
    const c3 = ter ? ter.rgb : sec ? analogousShadeJs(sec.rgb, 6, 1.02, 0.94) : analogousShadeJs(c1, 7, 1.04, 1.06);
    return [c1, c2, c3];
  }

  function extractPaletteFromDecodedImg(imgEl) {
    try {
      if (!imgEl || !imgEl.naturalWidth) return null;
      if (!samplerCanvas) {
        samplerCanvas = document.createElement('canvas');
        samplerCanvas.width = 32;
        samplerCanvas.height = 32;
        samplerCtx = samplerCanvas.getContext('2d', { willReadFrequently: true });
      }
      samplerCtx.clearRect(0, 0, 32, 32);
      samplerCtx.drawImage(imgEl, 0, 0, 32, 32);
      const data = samplerCtx.getImageData(0, 0, 32, 32).data;
      return computeVibrantPaletteFromRgba(data, 32);
    } catch (_) {
      return null;
    }
  }

  function encodeImgThumbnailDataUrl(imgEl, size = 48, quality = 0.76) {
    try {
      if (!imgEl || !imgEl.complete || !imgEl.naturalWidth) return '';
      const src = imgEl.currentSrc || imgEl.src || '';
      if (src.startsWith('data:')) return src;
      if (!thumbCanvas) {
        thumbCanvas = document.createElement('canvas');
        thumbCtx = thumbCanvas.getContext('2d');
      }
      thumbCanvas.width = size;
      thumbCanvas.height = size;
      thumbCtx.clearRect(0, 0, size, size);
      thumbCtx.drawImage(imgEl, 0, 0, size, size);
      return thumbCanvas.toDataURL('image/jpeg', quality);
    } catch (_) {
      return '';
    }
  }

  function samplePaletteInBrowser(coverUrl) {
    return new Promise((resolve) => {
      try {
        const img = new Image();
        if (!coverUrl.startsWith('data:')) img.crossOrigin = 'anonymous';
        img.decoding = 'async';
        const timer = setTimeout(() => resolve(null), 3500);
        img.onload = () => {
          clearTimeout(timer);
          resolve(extractPaletteFromDecodedImg(img));
        };
        img.onerror = () => {
          clearTimeout(timer);
          resolve(null);
        };
        img.src = coverUrl;
      } catch (_) {
        resolve(null);
      }
    });
  }

  // Нормализует URL обложки CDN ВК (size=68x68 из строки и size=160x160 из MediaSession — это одна и та же обложка!)
  function canonicalCoverKey(url) {
    if (!url || typeof url !== 'string') return '';
    if (url.startsWith('data:')) return url.slice(0, 128);
    try {
      const u = new URL(url, window.location.origin);
      if (u.pathname && u.pathname.length > 4) return u.pathname;
    } catch (_) {}
    return url;
  }

  let paletteReqSeq = 0;
  function commitResolvedPalette(coverUrl, colors, persistToRust) {
    if (!Array.isArray(colors) || colors.length < 3) return;
    const cKey = canonicalCoverKey(coverUrl);
    if (cKey) {
      if (localPaletteCache.size > 240) localPaletteCache.clear();
      localPaletteCache.set(cKey, colors);
    }
    lastPalette = colors;
    if (shellController) shellController.setCoverPalette(colors);
    ipcRenderer.send('sync-media-main', { palette: colors });
    if (persistToRust && coverUrl && !coverUrl.startsWith('data:')) {
      ipcRenderer.send('cache-cover-palette', { url: coverUrl, palette: colors });
    }
    schedulePersistLastTrack();
  }

  function handleCoverElementLoaded(coverUrl, imgEl, corsEnabled) {
    const cKey = canonicalCoverKey(coverUrl);
    if (corsEnabled) {
      const thumb64 = encodeImgThumbnailDataUrl(imgEl, 64, 0.82);
      if (thumb64) currentTrackInfo.coverThumb = thumb64;
    }
    if (cKey && cKey === lastExtractedCoverUrl && localPaletteCache.has(cKey)) {
      schedulePersistLastTrack();
      return;
    }
    lastExtractedCoverUrl = cKey || coverUrl;
    const mySeq = ++paletteReqSeq;
    if (corsEnabled) {
      const direct = extractPaletteFromDecodedImg(imgEl);
      if (Array.isArray(direct) && direct.length >= 3) {
        commitResolvedPalette(coverUrl, direct, true);
        return;
      }
    }
    ipcRenderer
      .invoke('sample-cover-colors', coverUrl)
      .then((colors) => {
        if (mySeq === paletteReqSeq && Array.isArray(colors) && colors.length >= 3) {
          commitResolvedPalette(coverUrl, colors, false);
        }
      })
      .catch(() => {});
  }

  async function extractColorsFromCover(coverUrl) {
    const cKey = canonicalCoverKey(coverUrl);
    if (!coverUrl || !cKey || cKey === lastExtractedCoverUrl) return;
    lastExtractedCoverUrl = cKey;
    const mySeq = ++paletteReqSeq;

    if (localPaletteCache.has(cKey)) {
      commitResolvedPalette(coverUrl, localPaletteCache.get(cKey), false);
      return;
    }

    const fastColors = await samplePaletteInBrowser(coverUrl);
    if (mySeq === paletteReqSeq && Array.isArray(fastColors) && fastColors.length >= 3) {
      commitResolvedPalette(coverUrl, fastColors, !coverUrl.startsWith('data:'));
      return;
    }

    try {
      const colors = await ipcRenderer.invoke('sample-cover-colors', coverUrl);
      if (mySeq === paletteReqSeq && Array.isArray(colors) && colors.length >= 3) {
        commitResolvedPalette(coverUrl, colors, false);
      }
    } catch (_) {}
  }

  function extractCoverUrlFromNode(rootEl) {
    if (!rootEl) return '';
    const img = rootEl.querySelector('img');
    if (img && (img.currentSrc || img.src)) {
      return img.currentSrc || img.src;
    }
    const bgEl = rootEl.querySelector('[style*="background-image"]');
    if (bgEl && bgEl.style && bgEl.style.backgroundImage) {
      const m = bgEl.style.backgroundImage.match(/url\(["']?([^"')]+)["']?\)/i);
      if (m && m[1]) return m[1];
    }
    return '';
  }

  function getTrackKey(title, artist, audioId) {
    if (audioId) return `id:${audioId}`;
    return `ta:${(title || '').toLowerCase().trim()}|${(artist || '').toLowerCase().trim()}`;
  }

  function computeIsTrackLiked(title, artist, audioId) {
    const key = getTrackKey(title, artist, audioId);
    if (sessionLikedOverrides.has(key)) return sessionLikedOverrides.get(key);
    const taKey = `ta:${(title || '').toLowerCase().trim()}|${(artist || '').toLowerCase().trim()}`;
    if (sessionLikedOverrides.has(taKey)) return sessionLikedOverrides.get(taKey);
    if (audioId && detectedUserId && audioId.startsWith(`${detectedUserId}_`)) {
      return true;
    }
    return false;
  }

  function detectUserIdFromDom() {
    const urlMatch = window.location.pathname.match(/^\/audios(\d+)/);
    if (urlMatch && urlMatch[1] && urlMatch[1] !== '0') {
      detectedUserId = urlMatch[1];
    } else if (!detectedUserId && document.body) {
      const audLink = document.querySelector('a[href*="/audios"]');
      if (audLink) {
        const m = (audLink.getAttribute('href') || '').match(/\/audios(\d+)/);
        if (m && m[1] && m[1] !== '0') detectedUserId = m[1];
      }
    }
    if (detectedUserId) ipcRenderer.send('set-known-uid', detectedUserId);
    return detectedUserId;
  }

  function getActiveSection() {
    try {
      const u = new URL(window.location.href);
      if (u.searchParams.get('q')) return 'search';
      return u.searchParams.get('section') || 'general';
    } catch (_) {
      return 'general';
    }
  }

  function parseDurationText(txt) {
    if (!txt) return 0;
    const p = txt.trim().split(':').map((n) => parseInt(n, 10));
    if (p.some((n) => Number.isNaN(n))) return 0;
    return p.length === 3 ? p[0] * 3600 + p[1] * 60 + p[2] : p.length === 2 ? p[0] * 60 + p[1] : 0;
  }

  function parseAudioRowInfo(rowEl) {
    if (!rowEl) return null;
    const audioId = rowEl.getAttribute('data-audio-id') || '';
    const cover = extractCoverUrlFromNode(rowEl);
    const titleLink = rowEl.querySelector('a[href^="/audio"]');
    const artistLinks = rowEl.querySelectorAll('a[href*="/artist/"], a[href*="performer=1"]');

    let title = titleLink ? decodeEntities(titleLink.textContent.trim()) : '';
    let artist = artistLinks.length > 0
      ? decodeEntities(Array.from(artistLinks).map((a) => a.textContent.trim()).filter(Boolean).join(', '))
      : '';

    if (!title || !artist) {
      const leafTexts = Array.from(rowEl.querySelectorAll('span, div'))
        .filter((el) => el.children.length === 0 && el.textContent.trim().length > 0)
        .map((el) => decodeEntities(el.textContent.trim()));
      if (!title && leafTexts[0]) title = leafTexts[0];
      if (!artist && leafTexts[1] && !/^\d+:\d+$/.test(leafTexts[1])) artist = leafTexts[1];
    }

    let duration = 0;
    const spans = rowEl.querySelectorAll('span');
    for (let i = spans.length - 1; i >= 0; i--) {
      const t = spans[i].textContent.trim();
      if (/^\d{1,2}:\d{2}(:\d{2})?$/.test(t)) {
        duration = parseDurationText(t);
        break;
      }
    }
    return { audioId, title, artist, cover, duration };
  }

  function findMatchingAudioRow(rootNode) {
    const scope =
      rootNode ||
      document.getElementById('spa_layout_content') ||
      document.getElementById('spa_root') ||
      document;
    if (currentTrackInfo.audioId) {
      const exact = scope.querySelector(`[data-testentitytag="audio"][data-audio-id="${currentTrackInfo.audioId}"]`);
      if (exact && !exact.closest('#vkm-dom-mirror')) return exact;
    }

    const wantTitle = (currentTrackInfo.title || '').toLowerCase().trim();
    const wantArtist = (currentTrackInfo.artist || '').toLowerCase().trim();
    const rows = Array.from(scope.querySelectorAll('[data-testentitytag="audio"]')).filter(
      (r) => !r.closest('#vkm-dom-mirror')
    );
    if (!wantTitle) return rows[0] || null;

    return (
      rows.find((r) => {
        const info = parseAudioRowInfo(r);
        if (!info) return false;
        const tMatch = info.title.toLowerCase().trim() === wantTitle;
        const aMatch = !wantArtist || info.artist.toLowerCase().includes(wantArtist) || wantArtist.includes(info.artist.toLowerCase());
        return tMatch && aMatch;
      }) ||
      rows.find((r) => {
        const info = parseAudioRowInfo(r);
        return info && info.title.toLowerCase().trim() === wantTitle;
      }) ||
      null
    );
  }

  function triggerRowAddOrRemove(rowEl, doneCb) {
    const hoverTarget = rowEl.querySelector('[role="button"]') || rowEl;
    const rect = hoverTarget.getBoundingClientRect();
    const cx = rect.left + Math.max(10, rect.width * 0.5);
    const cy = rect.top + Math.max(8, rect.height * 0.5);

    hoverTarget.dispatchEvent(
      new PointerEvent('pointerover', { bubbles: true, cancelable: true, pointerType: 'mouse', clientX: cx, clientY: cy, relatedTarget: document.body })
    );
    hoverTarget.dispatchEvent(
      new MouseEvent('mouseover', { bubbles: true, cancelable: true, clientX: cx, clientY: cy, relatedTarget: document.body })
    );
    hoverTarget.dispatchEvent(
      new PointerEvent('pointermove', { bubbles: true, cancelable: true, pointerType: 'mouse', clientX: cx, clientY: cy })
    );

    setTimeout(() => {
      const addSvg = rowEl.querySelector('svg[class*="vkuiIcon--add_"]');
      const removeSvg = rowEl.querySelector('svg[class*="vkuiIcon--cancel_"], svg[class*="vkuiIcon--done_"], svg[class*="vkuiIcon--check_"]');

      if (addSvg) {
        const btn = addSvg.closest('button') || addSvg.closest('[role="button"]');
        if (btn) {
          btn.click();
          doneCb({ ok: true, liked: true });
          return;
        }
      }

      if (removeSvg) {
        const btn = removeSvg.closest('button') || removeSvg.closest('[role="button"]');
        if (btn) {
          btn.click();
          doneCb({ ok: true, liked: false });
          return;
        }
      }

      doneCb({ ok: false });
    }, 95);
  }

  function toggleLikeCurrentTrack() {
    const applyResult = (res) => {
      if (!res || !res.ok) {
        if (shellController) shellController.toast('Включите трек, чтобы добавить его в Мою музыку');
        return;
      }
      const k1 = getTrackKey(currentTrackInfo.title, currentTrackInfo.artist, currentTrackInfo.audioId);
      const k2 = `ta:${(currentTrackInfo.title || '').toLowerCase().trim()}|${(currentTrackInfo.artist || '').toLowerCase().trim()}`;
      sessionLikedOverrides.set(k1, res.liked);
      sessionLikedOverrides.set(k2, res.liked);
      if (shellController) {
        shellController.setLikedUI(res.liked);
        shellController.toast(res.liked ? '♥ Добавлено в Мою музыку' : 'Убрано из Моей музыки');
      }
      ipcRenderer.send('sync-media-main', { isLiked: res.liked });
    };

    // 1. ГЛАВНЫЙ БЕЗОПАСНЫЙ СПОСОБ (без фейковых PointerEvent-наведений и без открытия/закрытия попапов, которые триггерят антибот ВК!):
    // Кликаем напрямую уже смонтированную штатную кнопку + / ✓ в активной полосе плеера ВК!
    const inlineBar = findVkInlinePlayerBar();
    if (inlineBar) {
      const addSvg = inlineBar.querySelector('svg[class*="add_"]');
      if (addSvg) {
        const btn = addSvg.closest('button') || addSvg.closest('[role="button"]');
        if (btn) {
          btn.click();
          applyResult({ ok: true, liked: true });
          return;
        }
      }

      const doneSvg = inlineBar.querySelector(
        'svg[class*="done_"], svg[class*="check_"], svg[class*="cancel_"]'
      );
      if (doneSvg) {
        const btn = doneSvg.closest('button') || doneSvg.closest('[role="button"]');
        if (btn) {
          btn.click();
          applyResult({ ok: true, liked: false });
          return;
        }
      }
    }

    // 2. Мягкий резервный вариант, если верхняя полоса плеера еще не смонтирована
    const pageRow = findMatchingAudioRow(null);
    if (pageRow) {
      triggerRowAddOrRemove(pageRow, applyResult);
      return;
    }

    applyResult({ ok: false });
  }

  function spaNavigate(targetUrl) {
    const spaRoot = document.getElementById('spa_layout_content') || document.getElementById('spa_root');
    if (!spaRoot) {
      window.location.href = targetUrl;
      return;
    }

    try {
      const u = new URL(targetUrl, window.location.origin);
      const sec = u.searchParams.get('section');
      if (sec && !u.searchParams.get('q')) {
        const existingTab = spaRoot.querySelector(`a[role="tab"][href*="section=${sec}"]`);
        if (existingTab) {
          existingTab.click();
          return;
        }
      }
    } catch (_) {}

    const tempLink = document.createElement('a');
    tempLink.href = targetUrl;
    tempLink.setAttribute('data-allow-link-onclick-web', '1');
    tempLink.style.display = 'none';
    spaRoot.appendChild(tempLink);
    tempLink.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, view: window, button: 0 }));
    setTimeout(() => tempLink.remove(), 40);
  }

  function executeMusicSearch(query) {
    const cleanQuery = String(query || '').trim();
    if (!cleanQuery) return;

    const liveSpa = document.getElementById('spa_layout_content') || document;
    const searchInput = liveSpa.querySelector('input.vkuiSearch__nativeInput[type="search"]');
    if (searchInput && !searchInput.closest('#vkm-dom-mirror')) {
      const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value')?.set;
      if (setter) setter.call(searchInput, cleanQuery);
      else searchInput.value = cleanQuery;
      searchInput.dispatchEvent(new Event('input', { bubbles: true }));
      const findBtn = liveSpa.querySelector('.vkuiSearch__findButton');
      if (findBtn) {
        findBtn.click();
        return;
      }
    }

    const uid = detectUserIdFromDom();
    const base = uid ? `/audios${uid}` : '/audio';
    spaNavigate(`${base}?q=${encodeURIComponent(cleanQuery)}&section=general`);
  }

  function triggerVkMix() {
    const tryClickMixPlay = () => {
      const mixLabel = Array.from(document.querySelectorAll('#spa_layout_content span, #spa_layout_content div')).find(
        (el) => el.children.length === 0 && /Слушать VK Микс/i.test((el.textContent || '').trim())
      );

      if (mixLabel) {
        let box = mixLabel.parentElement;
        for (let depth = 0; depth < 4 && box; depth++) {
          const btns = Array.from(box.querySelectorAll('button'));
          const playBtn = btns.find((b) => {
            const aria = (b.getAttribute('aria-label') || '').toLowerCase();
            const txt = (b.textContent || '').trim().toLowerCase();
            if (aria.includes('загрузить') || aria.includes('создать') || aria.includes('перенос')) return false;
            if (txt.includes('настроить')) return false;
            const hasPlayOrPauseIcon = !!b.querySelector('svg[class*="play_"], svg[class*="pause_"]');
            return hasPlayOrPauseIcon || (!aria && !txt);
          });
          if (playBtn) {
            // Если VK Микс УЖЕ играет (кнопка показывает паузу) — НЕ ставим его на паузу повторным кликом!
            if (playBtn.querySelector('svg[class*="pause_"]')) {
              window.dispatchEvent(
                new CustomEvent('__vkm_exec_cmd', { detail: { type: 'enter-vk-mix', pausing: false } })
              );
              return true;
            }
            window.dispatchEvent(
              new CustomEvent('__vkm_exec_cmd', { detail: { type: 'enter-vk-mix', pausing: false } })
            );
            playBtn.click();
            return true;
          }
          box = box.parentElement;
        }
      }

      const heroPlaySvg = document.querySelector('#spa_layout_content svg[class*="vkuiIcon--play_28"]');
      if (heroPlaySvg) {
        const b = heroPlaySvg.closest('button');
        if (b && !(b.getAttribute('aria-label') || '').toLowerCase().includes('загрузить')) {
          window.dispatchEvent(
            new CustomEvent('__vkm_exec_cmd', { detail: { type: 'enter-vk-mix', pausing: false } })
          );
          b.click();
          return true;
        }
      }

      return false;
    };

    if (tryClickMixPlay()) return;
    const uid = detectUserIdFromDom();
    spaNavigate(uid ? `/audios${uid}?section=general` : '/audio');
    setTimeout(tryClickMixPlay, 650);
  }

  function clickNativeInlineSkipButton(direction) {
    const bar = findVkInlinePlayerBar();
    if (!bar) return false;
    const selector =
      direction === 'next'
        ? 'svg[class*="skip_next"], svg[class*="next_"], [aria-label*="Следующ" i], [data-testid*="next" i]'
        : 'svg[class*="skip_prev"], svg[class*="prev_"], [aria-label*="Предыдущ" i], [data-testid*="prev" i]';
    const hit = bar.querySelector(selector);
    const btn = hit && (hit.tagName === 'BUTTON' ? hit : hit.closest('button, [role="button"]'));
    if (btn && !btn.disabled && btn.getAttribute('aria-disabled') !== 'true') {
      btn.click();
      return true;
    }
    return false;
  }

  function performDomTrackFallback(action, hasNativeNext = false, isVkMix = false) {
    retireColdStartSeed();
    const curSec = getActiveSection();
    const inMixMode = isVkMix || playbackOriginSection === 'vk-mix';

    // 1. В первую очередь пробуем нажать штатную кнопку Следующий/Предыдущий в живой полосе плеера ВК (работает для VK Микс и плейлистов!)
    if (action === 'next' && clickNativeInlineSkipButton('next')) {
      return;
    }
    if (action === 'prev' && clickNativeInlineSkipButton('prev')) {
      return;
    }

    // 2. Если играет «Слушать VK Микс» — НИКОГДА не выпрыгиваем из волны в случайные треки на странице!
    if (inMixMode) {
      if (action === 'prev') {
        window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'seek', time: 0 } }));
      }
      return;
    }

    // 3. Если пользователь запустил музыку в одном разделе, а сейчас просто листает другой раздел — не сбиваем активную очередь ВК!
    if (
      playbackOriginSection &&
      curSec !== playbackOriginSection &&
      hasNativeNext &&
      (action === 'next-with-shuffle' || action === 'auto-shuffle-next' || action === 'next')
    ) {
      if (action !== 'auto-shuffle-next') {
        window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'vk-native-next' } }));
      }
      return;
    }

    const liveSpa = document.getElementById('spa_layout_content') || document;
    const rows = Array.from(liveSpa.querySelectorAll('[data-testentitytag="audio"]')).filter(
      (r) => !r.closest('#vkm-dom-mirror')
    );

    if (action === 'next-with-shuffle' || action === 'auto-shuffle-next') {
      if (rows.length < 2) {
        if (action === 'next-with-shuffle') {
          window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'vk-native-next' } }));
        }
        return;
      }
      action = 'shuffle';
    }

    if (rows.length === 0) {
      if (action === 'cold-play') triggerVkMix();
      return;
    }

    const idx = currentTrackInfo.audioId
      ? rows.findIndex((r) => r.getAttribute('data-audio-id') === currentTrackInfo.audioId)
      : rows.findIndex((r) => {
          const inf = parseAudioRowInfo(r);
          return inf && currentTrackInfo.title && inf.title.toLowerCase() === currentTrackInfo.title.toLowerCase();
        });

    let target = null;
    if (action === 'cold-play') target = idx >= 0 ? rows[idx] : rows[0];
    else if (action === 'next') target = idx >= 0 && idx + 1 < rows.length ? rows[idx + 1] : rows[0];
    else if (action === 'prev') target = idx > 0 ? rows[idx - 1] : rows[0];
    else if (action === 'shuffle') {
      if (idx >= 0) shufflePlayedIndices.add(idx);
      let candidates = rows.map((r, i) => ({ r, i })).filter((x) => !shufflePlayedIndices.has(x.i));
      if (candidates.length === 0) {
        shufflePlayedIndices.clear();
        if (idx >= 0) shufflePlayedIndices.add(idx);
        candidates = rows.map((r, i) => ({ r, i })).filter((x) => x.i !== idx);
      }
      const picked = candidates[Math.floor(Math.random() * candidates.length)] || { r: rows[0], i: 0 };
      shufflePlayedIndices.add(picked.i);
      target = picked.r;
    }

    if (target) {
      playbackOriginSection = curSec;
      const info = parseAudioRowInfo(target);
      if (info && info.title) {
        currentTrackInfo = info;
        window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'track-hint', hint: info } }));
      }
      (target.querySelector('[role="button"]') || target).click();
      if (userShuffleDesired) {
        setTimeout(() => syncVkInlineShuffleState(true), 420);
      }
    }
  }

  const bootSnapshots = Object.assign({}, (assets && assets.sectionSnapshots) || {});
  let cachedVkCssText = (assets && typeof assets.cachedVkCss === 'string' && assets.cachedVkCss) || '';
  let mirrorAdoptedSheet = null;
  const isOfflineShellPage =
    window.location.hostname === 'vkm.localhost' && window.location.pathname.startsWith('/offline-shell');
  let networkOnline = isOfflineShellPage
    ? false
    : assets && typeof assets.initialOnline === 'boolean'
    ? assets.initialOnline
    : navigator.onLine !== false;
  let pendingQueuedAction = (assets && assets.queuedAction) || null;
  let persistTrackTimer = null;
  let snapshotCaptureTimer = null;
  let pendingMirrorSec = null;
  let activeMirrorSection = '';
  let activeMirrorSnapshot = null;
  let hasCompletedInitialLiveReveal = false;
  let cssCacheSentInSession = false;

  function setQueuedActionAndPersist(act) {
    pendingQueuedAction = act || null;
    ipcRenderer.send('save-queued-action', pendingQueuedAction);
  }

  // Критерий вторичных кнопок/ссылок внутри строки трека, клик по которым НЕ запускает сам трек!
  const NON_PLAY_ROW_TARGET_SELECTOR =
    'a[href*="/artist"], a[href*="performer="], a[href*="/music/album"], a[href*="/music/playlist"], [aria-haspopup="true"], ' +
    'button:has(svg[class*="add_"]), button:has(svg[class*="done_"]), button:has(svg[class*="check_"]), ' +
    'button:has(svg[class*="cancel_"]), button:has(svg[class*="more_"]), button:has(svg[class*="share_"]), ' +
    'button:has(svg[class*="explicit"]), [role="button"]:has(svg[class*="add_"]), [role="button"]:has(svg[class*="done_"]), ' +
    '[role="button"]:has(svg[class*="more_"]), [aria-label*="Добавить" i], [aria-label*="Удалить" i], ' +
    '[aria-label*="Ещё" i], [aria-label*="Еще" i], [aria-label*="Поделиться" i]';

  function isNonPlayRowInteraction(target, rowEl) {
    if (!target || !target.closest) return false;
    const hit = target.closest(NON_PLAY_ROW_TARGET_SELECTOR);
    return !!(hit && rowEl.contains(hit));
  }

  function getRowDiffKey(rowEl) {
    if (!rowEl) return '';
    const aid = rowEl.getAttribute('data-audio-id') || '';
    if (aid) return aid;
    const inf = parseAudioRowInfo(rowEl);
    if (!inf || !inf.title) return '';
    return `ta:${inf.title.toLowerCase().trim()}|${(inf.artist || '').toLowerCase().trim()}`;
  }

  function getPlaylistCardContainer(linkEl) {
    if (!linkEl) return null;
    return linkEl.closest('div[class*="Item" i], div[class*="Card" i], li, article') || linkEl.parentElement || linkEl;
  }

  function getPlaylistDiffKey(linkEl) {
    if (!linkEl) return '';
    const rawHref = linkEl.getAttribute('href') || '';
    let pathKey = rawHref;
    try {
      const u = new URL(rawHref, window.location.origin);
      pathKey = u.pathname;
    } catch (_) {}
    const card = getPlaylistCardContainer(linkEl);
    const label = card ? (card.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 80) : '';
    return `${pathKey}|${label}`;
  }

  function schedulePersistLastTrack() {
    clearTimeout(persistTrackTimer);
    persistTrackTimer = setTimeout(() => {
      if (!sessionPlaybackStarted || !currentTrackInfo.title) return;
      const isLiked = computeIsTrackLiked(currentTrackInfo.title, currentTrackInfo.artist, currentTrackInfo.audioId);
      ipcRenderer.send('save-last-track', {
        audioId: currentTrackInfo.audioId || '',
        title: currentTrackInfo.title,
        artist: currentTrackInfo.artist || '',
        cover: currentTrackInfo.coverThumb || currentTrackInfo.cover || '',
        duration: Number(currentTrackInfo.duration) || 0,
        isLiked: !!isLiked,
        palette: Array.isArray(lastPalette) && lastPalette.length >= 3 ? lastPalette : null
      });
    }, 320);
  }

  function injectMirrorStylesCspSafe(cssText) {
    if (!cssText) return;
    try {
      if (typeof CSSStyleSheet !== 'undefined' && document.adoptedStyleSheets) {
        if (!mirrorAdoptedSheet) {
          mirrorAdoptedSheet = new CSSStyleSheet();
        }
        mirrorAdoptedSheet.replaceSync(cssText);
        if (!document.adoptedStyleSheets.includes(mirrorAdoptedSheet)) {
          document.adoptedStyleSheets = [...document.adoptedStyleSheets, mirrorAdoptedSheet];
        }
        return;
      }
    } catch (_) {}
    let styleEl = document.getElementById('vkm-mirror-css');
    if (!styleEl) {
      styleEl = document.createElement('style');
      styleEl.id = 'vkm-mirror-css';
      (document.head || document.documentElement).appendChild(styleEl);
    }
    if (styleEl.textContent !== cssText) {
      styleEl.textContent = cssText;
    }
  }

  function unmountDomMirrorStage() {
    const mir = document.getElementById('vkm-dom-mirror');
    if (mir) mir.remove();
    const mirCss = document.getElementById('vkm-mirror-css');
    if (mirCss) mirCss.remove();
    if (mirrorAdoptedSheet && document.adoptedStyleSheets) {
      try {
        document.adoptedStyleSheets = document.adoptedStyleSheets.filter((s) => s !== mirrorAdoptedSheet);
      } catch (_) {}
    }
  }

  /**
   * 100% пиксельно-идентичное DOM-зеркало раздела (#vkm-dom-mirror внутри <body>):
   * - Использует ТОТ ЖЕ САМЫЙ HTML + закэшированный Rust-движком полный VKUI CSS (0 отличий дизайна даже до ответа сети!)
   * - Используется ТОЛЬКО на холодном старте приложения (до гидрации ВК) или в офлайне (НИКОГДА не перекрывает живые вкладки!)
   */
  function mountDomMirrorStage(secKey) {
    const snap =
      bootSnapshots[secKey] ||
      bootSnapshots.general ||
      bootSnapshots.all ||
      Object.values(bootSnapshots)[0] ||
      null;
    if (!snap || typeof snap.domHtml !== 'string' || snap.domHtml.trim().length === 0) {
      if (isOfflineShellPage) {
        ipcRenderer
          .invoke('get-latest-mirror-bundle')
          .then((bundle) => {
            if (bundle && bundle.snapshots && Object.keys(bundle.snapshots).length > 0) {
              Object.assign(bootSnapshots, bundle.snapshots);
              if (bundle.cachedVkCss) cachedVkCssText = bundle.cachedVkCss;
              if (!contentRevealDone) {
                mountDomMirrorStage(secKey);
              }
            } else if (shellController) {
              const isNetErr = window.location.search.includes('error=network_failed');
              const cause = isNetErr
                ? 'Сбой сетевого соединения при обращении к vk.ru (ошибка сети / DNS / прокси), а локальный Турбо-кэш разделов ещё пуст.'
                : 'Отсутствует подключение к интернету, а сохранённых плейлистов в локальном Турбо-кэше пока нет.';
              vkmLog('WARN', 'OFFLINE_EMPTY', cause);
              shellController.showCurtainDiagnosticError('Нет соединения с ВКонтакте', cause);
            }
          })
          .catch(() => {});
      }
      return false;
    }

    if (!document.body) {
      pendingMirrorSec = secKey;
      return false;
    }
    pendingMirrorSec = null;

    const effectiveCss = cachedVkCssText || snap.inlineCss || '';
    if (effectiveCss) {
      injectMirrorStylesCspSafe(effectiveCss);
    }

    let mirror = document.getElementById('vkm-dom-mirror');
    if (!mirror) {
      mirror = document.createElement('div');
      mirror.id = 'vkm-dom-mirror';
      mirror.addEventListener('click', (e) => {
        const tabLink = e.target && e.target.closest ? e.target.closest('a[role="tab"][href*="section="]') : null;
        if (tabLink) {
          e.preventDefault();
          e.stopPropagation();
          try {
            const u = new URL(tabLink.getAttribute('href'), 'https://vk.ru');
            const nextSec = u.searchParams.get('section') || 'general';
            if (shellController) shellController.updateRoute(nextSec);
            if (bootSnapshots[nextSec]) {
              mountDomMirrorStage(nextSec);
            }
            if (networkOnline && !isOfflineShellPage) {
              const uid = detectUserIdFromDom();
              spaNavigate(`${uid ? '/audios' + uid : '/audio'}?section=${encodeURIComponent(nextSec)}`);
            }
          } catch (_) {}
          return;
        }

        const plLink =
          e.target && e.target.closest
            ? e.target.closest('a[href*="/music/playlist/"], a[href*="/music/album/"]')
            : null;
        if (plLink) {
          e.preventDefault();
          e.stopPropagation();
          const href = plLink.getAttribute('href') || '';
          if (!networkOnline || isOfflineShellPage) {
            if (shellController) {
              shellController.toast('Плейлист из кэша — для открытия альбома нужно подключение к сети');
            }
          } else if (href) {
            setQueuedActionAndPersist({ type: 'href', href });
          }
          return;
        }

        const row = e.target && e.target.closest ? e.target.closest('[data-testentitytag="audio"]') : null;
        if (row) {
          e.preventDefault();
          e.stopPropagation();
          if (isNonPlayRowInteraction(e.target, row)) return;
          const inf = parseAudioRowInfo(row);
          if (inf && inf.title) {
            retireColdStartSeed();
            const rImg = row.querySelector('img');
            const thumb = (rImg && (rImg.currentSrc || rImg.src)) || inf.cover || '';
            currentTrackInfo = {
              audioId: inf.audioId || '',
              title: inf.title,
              artist: inf.artist || '',
              cover: thumb,
              coverThumb: thumb.startsWith('data:') ? thumb : '',
              duration: Number(inf.duration) || 0
            };
            if (thumb) {
              extractColorsFromCover(thumb);
            } else if (shellController) {
              lastExtractedCoverUrl = '';
              lastPalette = NEUTRAL_DEFAULT_PALETTE;
              shellController.clearCover();
              shellController.setCoverPalette(NEUTRAL_DEFAULT_PALETTE);
            }
            const isLiked = computeIsTrackLiked(inf.title, inf.artist, inf.audioId);
            if (shellController) {
              shellController.updateMedia({
                title: inf.title,
                artist: inf.artist,
                cover: thumb,
                duration: currentTrackInfo.duration,
                currentTime: 0,
                isLiked,
                isPlaying: false
              });
            }
            setQueuedActionAndPersist({ type: 'track', track: inf });
            if (!networkOnline || isOfflineShellPage) {
              if (shellController) {
                shellController.setNetworkOnlineState(false, false);
                shellController.toast('Трек выбран из кэша — включится автоматически при появлении сети');
              }
            }
          }
          return;
        }

        const mixHit =
          e.target && e.target.closest ? e.target.closest('button, [role="button"]') : null;
        if (mixHit && /Слушать VK Микс/i.test((mirror.textContent || '').slice(0, 400))) {
          const secBox = mixHit.closest('section') || mixHit.parentElement;
          if (secBox && /Слушать VK Микс/i.test(secBox.textContent || '')) {
            e.preventDefault();
            e.stopPropagation();
            retireColdStartSeed();
            setQueuedActionAndPersist({ type: 'mix' });
            if (!networkOnline || isOfflineShellPage) {
              if (shellController) {
                shellController.setNetworkOnlineState(false, false);
                shellController.toast('Нет интернета — ожидаем подключение для запуска потока');
              }
            } else if (shellController) {
              shellController.toast('Запускаю персональную волну VK Микс...');
            }
          }
        }
      });
      document.body.appendChild(mirror);
    }

    mirror.innerHTML = snap.domHtml;
    activeMirrorSection = secKey;
    activeMirrorSnapshot = snap;

    contentRevealDone = false;
    document.documentElement.classList.remove('vkm-content-settled');
    if (shellController) {
      shellController.setCurtainSettled(true);
    }
    return true;
  }

  function executePendingQueuedActionOnLiveDom() {
    if (!pendingQueuedAction || isOfflineShellPage || !networkOnline) return;
    const act = pendingQueuedAction;
    setQueuedActionAndPersist(null);
    if (act.type === 'mix') {
      retireColdStartSeed();
      playbackOriginSection = getActiveSection();
      triggerVkMix();
    } else if (act.type === 'href' && act.href) {
      spaNavigate(act.href);
    } else if (act.type === 'track' && act.track) {
      retireColdStartSeed();
      playbackOriginSection = getActiveSection();
      const liveSpa = document.getElementById('spa_layout_content') || document;
      const wantId = act.track.audioId || '';
      const wantTitle = (act.track.title || '').toLowerCase().trim();
      const rows = Array.from(liveSpa.querySelectorAll('[data-testentitytag="audio"]')).filter(
        (r) => !r.closest('#vkm-dom-mirror')
      );
      const found =
        (wantId && rows.find((r) => r.getAttribute('data-audio-id') === wantId)) ||
        rows.find((r) => {
          const inf = parseAudioRowInfo(r);
          return inf && inf.title.toLowerCase().trim() === wantTitle;
        });
      if (found) {
        const info = parseAudioRowInfo(found);
        if (info && info.title) {
          currentTrackInfo = { ...info, coverThumb: currentTrackInfo.coverThumb || '' };
          window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'track-hint', hint: info } }));
        }
        (found.querySelector('[role="button"]') || found).click();
      }
    }
  }

  function cacheVkStylesheetsViaRust() {
    if (cssCacheSentInSession || isOfflineShellPage || window.location.hostname === 'vkm.localhost') return;
    try {
      const urls = Array.from(document.querySelectorAll('link[rel="stylesheet"][href]'))
        .map((lnk) => lnk.href)
        .filter((u) => typeof u === 'string' && u.startsWith('https://'));
      if (urls.length > 0) {
        cssCacheSentInSession = true;
        ipcRenderer.send('cache-vk-stylesheets', urls);
      }
    } catch (_) {}
  }

  function collectAccessibleVkStyles() {
    let out = '';
    try {
      for (const sheet of Array.from(document.styleSheets || [])) {
        if (sheet.ownerNode && sheet.ownerNode.id === 'vkm-mirror-css') continue;
        let rules;
        try {
          rules = sheet.cssRules;
        } catch (_) {
          continue;
        }
        if (!rules) continue;
        for (let i = 0; i < rules.length; i++) {
          out += rules[i].cssText + '\n';
          if (out.length > 260000) return out;
        }
      }
    } catch (_) {}
    return out;
  }

  function captureAndSaveDomMirror(delayMs = 720) {
    if (
      isOfflineShellPage ||
      window.location.protocol === 'file:' ||
      window.location.hostname === 'vkm.localhost'
    ) {
      return;
    }
    clearTimeout(snapshotCaptureTimer);
    snapshotCaptureTimer = setTimeout(() => {
      try {
        cacheVkStylesheetsViaRust();
        const spa = document.getElementById('spa_layout_content');
        if (!spa) return;
        const sec = getActiveSection();
        if (sec === 'search') return;

        const liveRows = Array.from(spa.querySelectorAll('[data-testentitytag="audio"]'));
        const livePlLinks = Array.from(
          spa.querySelectorAll('a[href*="/music/playlist/"], a[href*="/music/album/"]')
        );
        if (liveRows.length === 0 && livePlLinks.length === 0) return;

        const clone = spa.cloneNode(true);

        // Удаляем из клона скрытую верхнюю полосу плеера ВК, чтобы в зеркале был только чистый контент страницы
        for (const s of Array.from(clone.querySelectorAll('section'))) {
          if (s.querySelector('[role="tablist"], [data-testentitytag="audio"]')) continue;
          if (
            s.querySelector('svg[class*="repeat_"]') &&
            s.querySelector('svg[class*="volume_"], svg[class*="mute_"], svg[class*="shuffle_"]')
          ) {
            s.remove();
          }
        }

        // Убираем временные классы анимаций, чтобы при следующем запуске зеркало стояло монолитно с 0-й мс
        for (const animEl of Array.from(
          clone.querySelectorAll('.vkm-smart-added, .vkm-smart-row-enter, .vkm-smart-section-enter, .vkm-img-loading')
        )) {
          animEl.classList.remove(
            'vkm-smart-added',
            'vkm-smart-row-enter',
            'vkm-smart-section-enter',
            'vkm-img-loading'
          );
          animEl.style.animationDelay = '';
        }

        // Конвертируем обложки треков, баннеров и плейлистов в легкие встроенные JPEG dataURL (0 мс рендер без сети!)
        const liveImgs = Array.from(spa.querySelectorAll('img'));
        const cloneImgs = Array.from(clone.querySelectorAll('img'));
        const pairCount = Math.min(liveImgs.length, cloneImgs.length, 44);
        for (let i = 0; i < pairCount; i++) {
          const lImg = liveImgs[i];
          const cImg = cloneImgs[i];
          const inTrackRow = !!lImg.closest('[data-testentitytag="audio"]');
          const dataUrl = encodeImgThumbnailDataUrl(lImg, inTrackRow ? 48 : 136, 0.78);
          if (dataUrl) {
            cImg.setAttribute('src', dataUrl);
          } else if (lImg.currentSrc || lImg.src) {
            cImg.setAttribute('src', lImg.currentSrc || lImg.src);
          }
          cImg.removeAttribute('srcset');
          cImg.removeAttribute('loading');
        }

        const trackKeys = liveRows.map(getRowDiffKey).filter(Boolean);
        const seenPl = new Set();
        const playlistKeys = [];
        for (const a of livePlLinks) {
          const pk = getPlaylistDiffKey(a);
          if (pk && !seenPl.has(pk)) {
            seenPl.add(pk);
            playlistKeys.push(pk);
          }
        }

        const prevCss = (bootSnapshots[sec] && bootSnapshots[sec].inlineCss) || '';
        const inlineCss = collectAccessibleVkStyles() || prevCss;
        const domHtml = clone.innerHTML;
        if (!domHtml || domHtml.length < 40) return;

        const snap = {
          version: 3,
          domHtml,
          inlineCss,
          trackKeys,
          playlistKeys,
          capturedAt: Date.now()
        };
        bootSnapshots[sec] = snap;
        ipcRenderer.send('save-section-snapshot', { key: sec, snapshot: snap });
      } catch (_) {}
    }, delayMs);
  }

  function dispatchCommand(cmd) {
    if (!cmd || !cmd.type) return;
    switch (cmd.type) {
      case 'navigate-section': {
        const sec = cmd.section || 'general';
        if (!networkOnline || isOfflineShellPage) {
          if (!mountDomMirrorStage(sec) && shellController) {
            shellController.toast('Этот раздел ещё не сохранён в офлайн-кэше');
          }
          return;
        }
        if (!hasCompletedInitialLiveReveal && bootSnapshots[sec]) {
          mountDomMirrorStage(sec);
        }
        const uid = detectUserIdFromDom();
        spaNavigate(`${uid ? '/audios' + uid : '/audio'}?section=${encodeURIComponent(sec)}`);
        break;
      }
      case 'search':
        if (!networkOnline || isOfflineShellPage) {
          if (shellController) shellController.toast('Для поиска по каталогу требуется интернет');
          return;
        }
        executeMusicSearch(cmd.query);
        break;
      case 'play-vk-mix':
        if (!networkOnline || isOfflineShellPage) {
          setQueuedActionAndPersist({ type: 'mix' });
          if (shellController) shellController.setNetworkOnlineState(false, false);
          return;
        }
        retireColdStartSeed();
        playbackOriginSection = 'vk-mix';
        triggerVkMix();
        break;
      case 'toggle-like':
        toggleLikeCurrentTrack();
        break;
      case 'toggle-fx':
        if (shellController) shellController.toggleAllFxFromTray();
        break;
      default:
        if (cmd.type === 'next' || cmd.type === 'prev' || cmd.type === 'play' || cmd.type === 'toggle-play') {
          retireColdStartSeed();
        }
        window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: cmd }));
        break;
    }
  }

  let currentAuraIntensity = loadVisualSettings().auraIntensity || 68;

  const NEUTRAL_DEFAULT_PALETTE = [
    [110, 65, 255],
    [0, 175, 255],
    [168, 85, 247]
  ];

  window.addEventListener('message', (event) => {
    const msg = event.data;
    if (!msg || !msg.__vkm_hook) return;

    if (msg.type === 'media-update') {
      const d = msg.detail || {};
      if (d.vkUserId && !detectedUserId) {
        detectedUserId = d.vkUserId;
        ipcRenderer.send('set-known-uid', detectedUserId);
      }
      if (d.isVkMix) {
        playbackOriginSection = 'vk-mix';
      }

      if (d.sessionActive || d.isPlaying || d.isBuffering || d.title) {
        retireColdStartSeed();
      }

      // Пока пользователь ничего не включил в текущей сессии — бережно храним витринный coldStartSeed без вмешательства!
      if (!sessionPlaybackStarted && coldStartSeed) {
        if (shellController) {
          shellController.updateMedia({
            volume: d.volume ?? 0.8,
            muted: !!d.muted,
            playbackRate: d.playbackRate ?? 1.0,
            shuffle: !!d.shuffle,
            repeat: !!d.repeat
          });
        }
        return;
      }

      // Строго атомарные данные активного трека (обновляются при ЛЮБОМ переключении: кнопки, трей, SMTC, VK Микс, автопереход!)
      const hasIncomingTrack = !!d.title;
      const title = hasIncomingTrack ? decodeEntities(d.title) : currentTrackInfo.title || '';
      const artist = hasIncomingTrack ? decodeEntities(d.artist || '') : currentTrackInfo.artist || '';
      const audioId = hasIncomingTrack ? d.audioId || '' : currentTrackInfo.audioId || '';
      const cover = hasIncomingTrack ? d.cover || '' : currentTrackInfo.cover || '';

      const trackIdentityKey = title ? `${audioId}|${title.toLowerCase().trim()}|${artist.toLowerCase().trim()}` : '';
      const trackSwitched = !!(trackIdentityKey && trackIdentityKey !== lastAppliedTrackKey);
      if (trackIdentityKey) {
        lastAppliedTrackKey = trackIdentityKey;
      }

      if (title) {
        currentTrackInfo = {
          title,
          artist,
          cover,
          coverThumb: trackSwitched ? '' : currentTrackInfo.coverThumb || '',
          audioId,
          duration: d.duration || (trackSwitched ? 0 : currentTrackInfo.duration) || 0
        };
      }

      if (title && !cover) {
        lastExtractedCoverUrl = '';
        lastPalette = NEUTRAL_DEFAULT_PALETTE;
        if (shellController) {
          shellController.clearCover();
          shellController.setCoverPalette(NEUTRAL_DEFAULT_PALETTE);
        }
      } else if (cover) {
        extractColorsFromCover(cover);
      }

      const isLiked = title ? computeIsTrackLiked(title, artist, currentTrackInfo.audioId) : false;

      const merged = {
        title,
        artist,
        cover,
        isLiked,
        isBuffering: !!d.isBuffering,
        duration: d.duration || currentTrackInfo.duration || 0,
        currentTime: d.currentTime || 0,
        isPlaying: !!d.isPlaying,
        volume: d.volume ?? 0.8,
        muted: !!d.muted,
        playbackRate: d.playbackRate ?? 1.0,
        shuffle: !!d.shuffle,
        repeat: !!d.repeat
      };

      if (shellController) shellController.updateMedia(merged);
      ipcRenderer.send('sync-media-main', {
        title: merged.title,
        artist: merged.artist,
        cover: merged.cover,
        isPlaying: merged.isPlaying,
        isBuffering: merged.isBuffering,
        isLiked: merged.isLiked,
        volume: merged.volume,
        fxEnabled: fxActiveFlag,
        auraIntensity: currentAuraIntensity,
        palette: lastPalette
      });
      if (trackIdentityKey && trackIdentityKey !== lastPersistedTrackKey) {
        lastPersistedTrackKey = trackIdentityKey;
        schedulePersistLastTrack();
      }
    } else if (msg.type === 'hook-log') {
      const hd = msg.detail || {};
      vkmLog(hd.level || 'INFO', hd.stage || 'HOOK', hd.message || '');
    } else if (msg.type === 'media-error') {
      vkmLog('ERROR', 'MEDIA_STREAM', `Audio stream playback error code=${msg.detail && msg.detail.code}`);
      if (shellController) {
        shellController.toast('Не удалось загрузить аудиопоток — проверьте сеть или переключите трек');
      }
    } else if (msg.type === 'need-dom-fallback') {
      performDomTrackFallback(msg.detail?.action, !!msg.detail?.hasNativeNext, !!msg.detail?.isVkMix);
    } else if (msg.type === 'sync-vk-inline-shuffle') {
      syncVkInlineShuffleState(!!msg.detail?.enabled);
    } else if (msg.type === 'spa-route') {
      detectUserIdFromDom();
      if (shellController) shellController.updateRoute(getActiveSection());
      if (contentRevealDone) captureAndSaveDomMirror(850);
    }
  });

  ipcRenderer.on('vkm:network-status', (_e, st) => {
    if (!st) return;
    const wasOffline = !networkOnline;
    networkOnline = !!st.online;
    if (shellController) {
      shellController.setNetworkOnlineState(networkOnline, wasOffline && networkOnline);
    }
    if (!networkOnline && !hasCompletedInitialLiveReveal) {
      mountDomMirrorStage(getActiveSection());
    } else if (networkOnline && !isOfflineShellPage && !contentRevealDone) {
      scheduleSafeContentReveal();
    }
  });

  ipcRenderer.on('vkm:after-update', (_e, payload) => {
    if (shellController) {
      const ver = (payload && payload.version) || assets.appVersion || '';
      shellController.toast(`✓ Приложение успешно обновлено до v${ver}!`);
    }
  });

  window.addEventListener('offline', () => {
    ipcRenderer.send('vkm:probe-network');
  });

  window.addEventListener('online', () => {
    ipcRenderer.send('vkm:probe-network');
  });

  ipcRenderer.on('vkm:challenge-completed', () => {
    if (shellController) {
      shellController.toast('Проверка успешно пройдена!');
    }
  });

  ipcRenderer.on('vkm:update-state', (_e, u) => {
    if (shellController) {
      shellController.handleUpdateState(u);
    }
  });

  ipcRenderer.on('vkm:challenge-modal', (_e, payload) => {
    if (shellController) {
      shellController.setChallengeModalOpen(!!(payload && payload.open));
    }
  });

  ipcRenderer.on('vkm:command', (_e, cmd) => dispatchCommand(cmd));
  ipcRenderer.on('vkm:mini-mode', (_e, mini) => {
    if (shellController) shellController.setMiniMode(mini);
  });
  ipcRenderer.on('vkm:visibility', (_e, { hidden }) => {
    if (shellController) shellController.setBackgroundHidden(!!hidden);
    window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'visibility', hidden: !!hidden } }));
  });
  ipcRenderer.on('vkm:request-sync', () => {
    window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'request-sync' } }));
    if (!sessionPlaybackStarted && coldStartSeed) {
      ipcRenderer.send('sync-media-main', {
        title: coldStartSeed.title || 'VK Музыка',
        artist: coldStartSeed.artist || 'Готов к воспроизведению',
        cover: coldStartSeed.cover || '',
        isPlaying: false,
        isBuffering: false,
        isLiked: !!coldStartSeed.isLiked,
        fxEnabled: fxActiveFlag,
        auraIntensity: currentAuraIntensity,
        palette: lastPalette
      });
    }
  });

  window.addEventListener(
    'click',
    (e) => {
      const t = e.target;
      if (!t || !t.closest || t.closest('#vkm-dom-mirror') || t.closest('#vkm-neon-shell')) return;

      const row = t.closest('[data-testentitytag="audio"]');
      if (!row) {
        // Проверяем клик по центральной кнопке «Слушать VK Микс» или кнопке плейлиста/альбома на странице ВК
        const btn = t.closest('button, [role="button"]');
        if (btn && btn.closest('#spa_layout_content') && !btn.closest('[role="tablist"]')) {
          const aria = (btn.getAttribute('aria-label') || '').toLowerCase();
          const txt = (btn.textContent || '').trim().toLowerCase();
          if (
            !txt.includes('настроить') &&
            !aria.includes('загрузить') &&
            !aria.includes('перенос') &&
            !aria.includes('создать')
          ) {
            let box = btn.parentElement;
            let isMixHeroClick = false;
            for (let depth = 0; depth < 4 && box; depth++) {
              if (box.querySelector && box.querySelector('[data-testentitytag="audio"], [role="tablist"]')) break;
              if (/Слушать VK Микс/i.test(box.textContent || '')) {
                isMixHeroClick = true;
                break;
              }
              box = box.parentElement;
            }
            if (isMixHeroClick) {
              const wasAlreadyPlayingMix = !!btn.querySelector('svg[class*="pause_"]');
              retireColdStartSeed();
              playbackOriginSection = 'vk-mix';
              window.dispatchEvent(
                new CustomEvent('__vkm_exec_cmd', {
                  detail: { type: 'enter-vk-mix', pausing: wasAlreadyPlayingMix }
                })
              );
            } else if (
              btn.querySelector('svg[class*="play_"]') ||
              aria.includes('слушать') ||
              aria.includes('воспроизв')
            ) {
              playbackOriginSection = getActiveSection();
              window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'exit-vk-mix' } }));
            }
          }
        }
        return;
      }

      if (isNonPlayRowInteraction(t, row)) return;

      const info = parseAudioRowInfo(row);
      if (info && info.title) {
        retireColdStartSeed();
        playbackOriginSection = getActiveSection();
        const rowImg = row.querySelector('img');
        const coverThumb = encodeImgThumbnailDataUrl(rowImg, 64, 0.82);
        currentTrackInfo = { ...info, coverThumb };
        const trackIdentityKey = `${info.audioId || ''}|${info.title.toLowerCase().trim()}|${(info.artist || '').toLowerCase().trim()}`;
        lastAppliedTrackKey = trackIdentityKey;
        lastPersistedTrackKey = trackIdentityKey;

        if (!info.cover && shellController) {
          lastExtractedCoverUrl = '';
          lastPalette = NEUTRAL_DEFAULT_PALETTE;
          shellController.clearCover();
          shellController.setCoverPalette(NEUTRAL_DEFAULT_PALETTE);
        } else if (info.cover) {
          extractColorsFromCover(info.cover);
        }
        const isLiked = computeIsTrackLiked(info.title, info.artist, info.audioId);
        window.dispatchEvent(new CustomEvent('__vkm_exec_cmd', { detail: { type: 'track-hint', hint: info } }));
        if (shellController) {
          shellController.updateMedia({ ...info, isLiked, isBuffering: true, currentTime: 0, isPlaying: true });
        }
        ipcRenderer.send('sync-media-main', {
          title: info.title,
          artist: info.artist,
          cover: info.cover,
          isPlaying: true,
          isBuffering: true,
          isLiked,
          auraIntensity: currentAuraIntensity,
          palette: lastPalette
        });
        schedulePersistLastTrack();
        if (userShuffleDesired) {
          setTimeout(() => syncVkInlineShuffleState(true), 450);
          setTimeout(() => syncVkInlineShuffleState(true), 1200);
        }
      }
    },
    true
  );

  // Плавное проявление обложек контента, которого еще нет в кэше (capture-фаза, без скрытия bridged-миниатюр!)
  const clearImgLoadingClass = (e) => {
    const t = e && e.target;
    if (t && t.tagName === 'IMG' && t.classList && t.classList.contains('vkm-img-loading')) {
      t.classList.remove('vkm-img-loading');
    }
  };
  window.addEventListener('load', clearImgLoadingClass, true);
  window.addEventListener('error', clearImgLoadingClass, true);

  let warmupScheduled = false;
  function eagerWarmupVkImages() {
    if (warmupScheduled) return;
    warmupScheduled = true;
    setTimeout(() => {
      warmupScheduled = false;
      try {
        const imgs = document.querySelectorAll('#spa_layout_content img');
        for (const img of imgs) {
          if (img.loading === 'lazy') img.loading = 'eager';
          if (img.decoding !== 'async') img.decoding = 'async';
          if (
            hasCompletedInitialLiveReveal &&
            !img.__vkmFadeTracked &&
            !img.complete &&
            !(img.style && img.style.backgroundImage)
          ) {
            img.__vkmFadeTracked = true;
            img.classList.add('vkm-img-loading');
            if (img.complete) {
              img.classList.remove('vkm-img-loading');
            } else {
              setTimeout(() => img.classList.remove('vkm-img-loading'), 1500);
            }
          }
        }
      } catch (_) {}
    }, 90);
  }

  function bridgeAndDiffLiveDomAgainstMirror(spa) {
    if (!spa) return;
    const mirror = document.getElementById('vkm-dom-mirror');
    const cachedThumbByRowKey = new Map();
    if (mirror) {
      for (const mRow of Array.from(mirror.querySelectorAll('[data-testentitytag="audio"]'))) {
        const k = getRowDiffKey(mRow);
        const mImg = mRow.querySelector('img');
        const src = mImg && (mImg.getAttribute('src') || '');
        if (k && src && src.startsWith('data:')) {
          cachedThumbByRowKey.set(k, src);
        }
      }
    }

    const curSec = getActiveSection();
    const snap =
      (activeMirrorSection === curSec && activeMirrorSnapshot) || bootSnapshots[curSec] || null;
    const prevTracks =
      snap && Array.isArray(snap.trackKeys) && snap.trackKeys.length > 0 ? new Set(snap.trackKeys) : null;
    const prevPlaylists =
      snap && Array.isArray(snap.playlistKeys) && snap.playlistKeys.length > 0 ? new Set(snap.playlistKeys) : null;

    for (const secEl of Array.from(spa.querySelectorAll('section.vkuiInternalGroup'))) {
      secEl.__vkmSeen = true;
    }

    let addedIdx = 0;
    const liveRows = Array.from(spa.querySelectorAll('[data-testentitytag="audio"]'));
    for (const row of liveRows) {
      row.__vkmSeen = true;
      const key = getRowDiffKey(row);
      const lImg = row.querySelector('img');
      if (lImg && (!lImg.complete || !lImg.naturalWidth) && key && cachedThumbByRowKey.has(key)) {
        lImg.style.backgroundImage = `url("${cachedThumbByRowKey.get(key)}")`;
        lImg.style.backgroundSize = 'cover';
        lImg.addEventListener(
          'load',
          () => {
            lImg.style.backgroundImage = '';
          },
          { once: true }
        );
      }
      if (prevTracks && key && !prevTracks.has(key)) {
        row.classList.add('vkm-smart-added');
        row.style.animationDelay = `${Math.min(addedIdx * 32, 256)}ms`;
        addedIdx++;
      }
    }

    let plAddedIdx = 0;
    const seenPlCards = new Set();
    const livePlLinks = Array.from(spa.querySelectorAll('a[href*="/music/playlist/"], a[href*="/music/album/"]'));
    for (const a of livePlLinks) {
      const card = getPlaylistCardContainer(a);
      if (!card || seenPlCards.has(card)) continue;
      seenPlCards.add(card);
      card.__vkmSeen = true;
      const pk = getPlaylistDiffKey(a);
      if (prevPlaylists && pk && !prevPlaylists.has(pk)) {
        card.classList.add('vkm-smart-added');
        card.style.animationDelay = `${Math.min(plAddedIdx * 40, 240)}ms`;
        plAddedIdx++;
      }
    }
  }

  let contentRevealDone = false;
  function revealSettledMusicContent() {
    if (isOfflineShellPage || !networkOnline) return;
    if (contentRevealDone) return;
    contentRevealDone = true;
    hasCompletedInitialLiveReveal = true;

    const savedScrollY = window.scrollY || 0;
    const spa = document.getElementById('spa_layout_content');
    bridgeAndDiffLiveDomAgainstMirror(spa);
    unmountDomMirrorStage();

    document.documentElement.classList.add('vkm-content-settled');
    if (shellController) shellController.setCurtainSettled(true);
    if (savedScrollY > 0) {
      window.scrollTo(0, savedScrollY);
    }

    eagerWarmupVkImages();
    executePendingQueuedActionOnLiveDom();
    cacheVkStylesheetsViaRust();
    captureAndSaveDomMirror(650);
    setTimeout(() => captureAndSaveDomMirror(300), 2400);
  }

  function areVisibleLiveImagesReady(spa) {
    if (!spa) return false;
    const imgs = Array.from(spa.querySelectorAll('img')).slice(0, 14);
    for (const img of imgs) {
      if (img.loading === 'lazy') img.loading = 'eager';
      if (!img.complete) return false;
      if (!img.__vkmDecodePromise && typeof img.decode === 'function') {
        img.__vkmDecodeReady = false;
        img.__vkmDecodePromise = img
          .decode()
          .catch(() => {})
          .finally(() => {
            img.__vkmDecodeReady = true;
          });
      }
      if (img.__vkmDecodePromise && !img.__vkmDecodeReady) return false;
    }
    return true;
  }

  function isLiveVkMusicUiReady(spa) {
    if (!spa) return false;
    if (
      spa.querySelector(
        '[data-testentitytag="audio"], [role="tablist"], a[href*="/music/playlist/"], a[href*="/music/album/"], a[href*="/artist/"], input.vkuiSearch__nativeInput'
      )
    ) {
      return true;
    }
    return spa.children.length > 0 && (spa.textContent || '').trim().length > 48;
  }

  function diagnoseLivePageFailure(spa) {
    if (!navigator.onLine || !networkOnline) {
      return 'Отсутствует подключение к интернету во время загрузки раздела VK Музыки.';
    }
    const bodyTxt = (document.body && document.body.innerText ? document.body.innerText : '').trim();
    if (/429|too many requests|слишком много запросов/i.test(bodyTxt)) {
      return 'Сервер ВКонтакте временно ограничил частоту запросов (HTTP 429 Too Many Requests).';
    }
    if (/500|502|503|504|bad gateway|service unavailable|временно недоступен/i.test(bodyTxt)) {
      return 'Серверы ВКонтакте временно вернули ошибку шлюза (HTTP 5xx).';
    }
    if (!spa) {
      return `Контейнер медиатеки (#spa_layout_content) не был создан на странице ${window.location.pathname} (возможна блокировка скриптов CDN ВК или сбой прокси/VPN).`;
    }
    return 'Интерфейс ВКонтакте не завершил отрисовку списка треков за отведённое время (таймаут загрузки скриптов ВК).';
  }

  function scheduleSafeContentReveal() {
    if (isOfflineShellPage) {
      mountDomMirrorStage(getActiveSection());
      return;
    }
    if (window.location.protocol === 'file:' || window.location.hostname === 'vkm.localhost') {
      setTimeout(revealSettledMusicContent, 40);
      return;
    }

    const hasCachedStage = !!(bootSnapshots[getActiveSection()] && bootSnapshots[getActiveSection()].domHtml);
    if (!hasCachedStage && shellController) {
      shellController.showCurtainLoaderState(
        'Загружаем медиатеку VK Музыки',
        'Подключаемся к серверам и синхронизируем ваши треки и плейлисты...'
      );
    }

    const startedAt = performance.now();
    const maxWait = hasCachedStage ? 6500 : 9000;

    const pollSettled = () => {
      if (contentRevealDone) return;
      if (!networkOnline) {
        if (!hasCachedStage && shellController) {
          shellController.showCurtainDiagnosticError(
            'Потеряно соединение с интернетом',
            'Сеть недоступна во время загрузки медиатеки. Проверьте подключение и нажмите «Повторить попытку».'
          );
        }
        return;
      }
      if (checkGuestOnMusicPage()) return;

      const elapsed = performance.now() - startedAt;
      const spa = document.getElementById('spa_layout_content');
      const liveUiReady = isLiveVkMusicUiReady(spa);
      const imgsReady = !hasCachedStage || areVisibleLiveImagesReady(spa) || elapsed >= 2200;

      if (document.readyState !== 'loading' && arePageStylesheetsLoaded() && liveUiReady && imgsReady) {
        vkmLog('INFO', 'CONTENT_REVEAL', `Live music UI revealed cleanly in ${Math.round(elapsed)}ms (cachedStage=${hasCachedStage})`);
        requestAnimationFrame(revealSettledMusicContent);
        return;
      }

      if (elapsed >= maxWait) {
        if (liveUiReady) {
          vkmLog('WARN', 'CONTENT_REVEAL', `Revealing live UI after stylesheet/image timeout (${Math.round(elapsed)}ms)`);
          requestAnimationFrame(revealSettledMusicContent);
        } else {
          const reason = diagnoseLivePageFailure(spa);
          vkmLog('ERROR', 'CONTENT_REVEAL', `Prevented blank/gray screen (${Math.round(elapsed)}ms): ${reason}`);
          if (hasCachedStage && document.getElementById('vkm-dom-mirror')) {
            if (shellController) {
              shellController.toast(`Не удалось обновить страницу ВК: ${reason}`);
            }
          } else if (shellController) {
            shellController.showCurtainDiagnosticError('Не удалось загрузить страницу медиатеки', reason);
          }
        }
        return;
      }

      setTimeout(pollSettled, 50);
    };
    pollSettled();
  }

  function ensureBodyMirrorObserver() {
    if (document.body) {
      if (pendingMirrorSec && !contentRevealDone) {
        mountDomMirrorStage(pendingMirrorSec);
      }
      return;
    }
    const obs = new MutationObserver(() => {
      if (document.body) {
        obs.disconnect();
        if (pendingMirrorSec && !contentRevealDone) {
          mountDomMirrorStage(pendingMirrorSec);
        }
      }
    });
    obs.observe(document.documentElement, { childList: true });
  }

  function mountMusicShellImmediately() {
    if (!document.documentElement) return;
    document.documentElement.classList.add('vkm-app-mode');

    let ambientCanvas = document.getElementById('vkm-ambient-bg');
    if (!ambientCanvas) {
      ambientCanvas = document.createElement('canvas');
      ambientCanvas.id = 'vkm-ambient-bg';
      document.documentElement.appendChild(ambientCanvas);
    }

    if (!document.getElementById('vkm-neon-shell')) {
      const host = document.createElement('div');
      host.id = 'vkm-neon-shell';
      const sr = host.attachShadow({ mode: 'open' });
      document.documentElement.appendChild(host);

      shellController = mountCleanShell(sr, ambientCanvas, assets.shellCss || '', {
        appVersion: assets.appVersion || '2.0.5-beta',
        isWin10: !!assets.isWin10,
        onCoverElementLoaded: handleCoverElementLoaded,
        retryConnection: () => ipcRenderer.send('vkm:probe-network'),
        openLogFile: () => ipcRenderer.send('vkm:open-log-file'),
        cmd: (c) => dispatchCommand(c),
        win: (action) => ipcRenderer.send('window-control', action),
        history: (act) => ipcRenderer.send('nav-history-action', act),
        shortcut: () => ipcRenderer.invoke('create-desktop-shortcut'),
        logout: () => ipcRenderer.invoke('logout-vk'),
        checkUpdates: () => ipcRenderer.send('vkm:check-updates'),
        installUpdate: () => ipcRenderer.send('vkm:install-update'),
        closeChallenge: () => ipcRenderer.send('vkm:close-challenge-modal'),
        getCacheStats: () => ipcRenderer.invoke('vkm:get-cache-stats'),
        clearCache: () => {
          Object.keys(bootSnapshots).forEach((k) => delete bootSnapshots[k]);
          localPaletteCache.clear();
          cachedVkCssText = '';
          activeMirrorSnapshot = null;
          return ipcRenderer.invoke('vkm:clear-cache');
        },
        syncFxState: (enabled, auraIntensity) => {
          fxActiveFlag = enabled;
          if (typeof auraIntensity === 'number') {
            currentAuraIntensity = auraIntensity;
          }
          ipcRenderer.send('sync-media-main', {
            fxEnabled: enabled,
            auraIntensity: currentAuraIntensity
          });
        }
      });
      window.__vkmDebugPalette = () => (shellController ? shellController.getPaletteSnapshot() : null);
      window.__vkmShellRef = shellController;

      // 1. Изолированная витрина последнего трека (coldStartSeed): НЕ попадает в currentTrackInfo и мгновенно уходит при первом воспроизведении!
      if (assets && assets.lastTrack && assets.lastTrack.title) {
        const lt = assets.lastTrack;
        coldStartSeed = lt;
        if (Array.isArray(lt.palette) && lt.palette.length >= 3) {
          lastPalette = lt.palette;
          shellController.setCoverPalette(lt.palette);
        }
        shellController.updateMedia({
          title: lt.title,
          artist: lt.artist || '',
          cover: lt.cover || '',
          duration: Number(lt.duration) || 0,
          isLiked: !!lt.isLiked,
          volume: typeof assets.initialVolume === 'number' ? assets.initialVolume : 0.8,
          isPlaying: false
        });
      }

      // 2. Мгновенный показ 1:1 DOM-зеркала сохраненного раздела с закэшированным VKUI CSS (0 смены дизайна!)
      const initSec = getActiveSection();
      shellController.updateRoute(initSec);
      mountDomMirrorStage(initSec);
      ensureBodyMirrorObserver();

      // 3. Мгновенный показ анимированного баннера офлайна, если при запуске нет интернета
      if (!networkOnline) {
        shellController.setNetworkOnlineState(false, false);
      }
    }
  }

  runWhenRootReady(mountMusicShellImmediately);

  function checkGuestOnMusicPage() {
    if (window.location.protocol === 'file:' || window.location.hostname === 'vkm.localhost') return false;
    const explicitZero = window.vk && typeof window.vk.id !== 'undefined' && Number(window.vk.id) === 0;
    const hasGuestAuthDom =
      (!window.vk || !Number(window.vk.id)) &&
      !!document.querySelector('#index_login, a[href*="id.vk."], button[class*="SignIn" i]');
    if (explicitZero || hasGuestAuthDom) {
      unmountDomMirrorStage();
      const sh = document.getElementById('vkm-neon-shell');
      if (sh) sh.remove();
      const amb = document.getElementById('vkm-ambient-bg');
      if (amb) amb.remove();
      ipcRenderer.send('guest-detected');
      window.location.replace('https://vk.ru/login');
      return true;
    }
    return false;
  }

  window.addEventListener('DOMContentLoaded', () => {
    if (checkGuestOnMusicPage()) return;
    mountMusicShellImmediately();
    if (pendingMirrorSec && !contentRevealDone) {
      mountDomMirrorStage(pendingMirrorSec);
    }
    detectUserIdFromDom();
    if (shellController) shellController.updateRoute(getActiveSection());
    scheduleSafeContentReveal();

    const spaNode = document.getElementById('spa_root') || document.body;
    if (spaNode) {
      let lastObservedSec = getActiveSection();
      const imgObs = new MutationObserver(() => {
        eagerWarmupVkImages();
        if (!contentRevealDone) return;
        const curSec = getActiveSection();
        const sectionSwitched = curSec !== lastObservedSec;
        lastObservedSec = curSec;

        const spa = document.getElementById('spa_layout_content');
        if (spa) {
          let secAnimIdx = 0;
          for (const secEl of Array.from(spa.querySelectorAll('section.vkuiInternalGroup'))) {
            if (!secEl.__vkmSeen) {
              secEl.__vkmSeen = true;
              if (secAnimIdx < 6) {
                secEl.classList.add('vkm-smart-section-enter');
                secEl.style.animationDelay = `${secAnimIdx * 24}ms`;
                secAnimIdx++;
              }
            }
          }
          let batchAnimIdx = 0;
          for (const row of Array.from(spa.querySelectorAll('[data-testentitytag="audio"]'))) {
            if (!row.__vkmSeen) {
              row.__vkmSeen = true;
              if (!sectionSwitched && batchAnimIdx < 16) {
                row.classList.add('vkm-smart-row-enter');
                row.style.animationDelay = `${batchAnimIdx * 16}ms`;
                batchAnimIdx++;
              }
            }
          }
        }
        captureAndSaveDomMirror(850);
      });
      imgObs.observe(spaNode, { childList: true, subtree: true });
    }
  });

  window.addEventListener('load', () => {
    cacheVkStylesheetsViaRust();
    const spa = document.getElementById('spa_layout_content');
    if (!contentRevealDone && isLiveVkMusicUiReady(spa)) {
      const hasMirror = !!(bootSnapshots[getActiveSection()] && bootSnapshots[getActiveSection()].domHtml);
      if (!hasMirror) {
        revealSettledMusicContent();
      }
    }
  });

  window.addEventListener('beforeunload', () => {
    contentRevealDone = false;
    hasCompletedInitialLiveReveal = false;
    document.documentElement.classList.remove('vkm-content-settled');
    if (shellController) {
      if (!mountDomMirrorStage(getActiveSection())) {
        shellController.setCurtainSettled(false);
      }
    }
  });

  window.addEventListener('popstate', () => {
    if (shellController) shellController.updateRoute(getActiveSection());
    if (contentRevealDone) captureAndSaveDomMirror(850);
  });
}

}
