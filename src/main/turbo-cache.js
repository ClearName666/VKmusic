/**
 * Многоуровневая система турбо-кэширования VK Музыки (TurboCache):
 *  1) Форсирует долгосрочное локальное SSD-кэширование обложек, баннеров, аватаров, JS/CSS-бандлов ВК
 *     и аудио-сегментов (.ts / .mp3 / .m4a) через перехват HTTP-заголовков Cache-Control (мгновенная отдача с диска за 0 мс!)
 *  2) Хранит персистентный кэш цветовых палитр обложек на диске (palettes.json), исключая повторный разбор картинок
 *  3) Считает точный объем всего кэша на диске (МБ / ГБ) и позволяет очистить его в 1 клик без выхода из аккаунта ВК!
 */
const fs = require('fs');
const path = require('path');

const IMAGE_AND_STATIC_HOST_PATTERNS = [
  '.userapi.com',
  '.vkuserphoto.ru',
  '.vk-cdn.net',
  '.mycdn.me',
  '.vk-portal.net',
  'st1-',
  'st2-',
  'st3-',
  'st4-',
  'st5-',
  'st6-',
  'st7-',
  'st8-',
  'vk.ru',
  'vk.com'
];

const AUDIO_MEDIA_HOST_PATTERNS = [
  '.vkuseraudio.net',
  '.vkuserlive.net',
  '.userapi.com'
];

function isImmutableStaticOrImage(urlStr, contentType) {
  const lower = urlStr.toLowerCase();
  const ct = (contentType || '').toLowerCase();

  if (
    ct.startsWith('image/') ||
    ct.includes('font/') ||
    ct.includes('javascript') ||
    ct.includes('text/css')
  ) {
    // Не кэшируем капчу и динамические проверочные картинки
    if (lower.includes('captcha') || lower.includes('challenge') || lower.includes('not_robot')) {
      return false;
    }
    return IMAGE_AND_STATIC_HOST_PATTERNS.some((h) => lower.includes(h));
  }

  if (/\.(jpg|jpeg|png|webp|avif|gif|svg|woff2|woff|ttf)(\?|$)/i.test(lower)) {
    if (lower.includes('captcha')) return false;
    return true;
  }

  return false;
}

function isCacheableAudioChunk(urlStr, contentType) {
  const lower = urlStr.toLowerCase();
  const ct = (contentType || '').toLowerCase();

  // Манифесты .m3u8 с временными подписями не замораживаем навсегда, а сами аудио-сегменты (.ts, .mp3, .m4a, .aac) кэшируем на диск!
  if (lower.includes('.m3u8')) return false;

  if (
    ct.startsWith('audio/') ||
    ct === 'video/mp2t' ||
    /\.(mp3|m4a|aac|ogg|opus|ts)(\?|$)/i.test(lower)
  ) {
    return AUDIO_MEDIA_HOST_PATTERNS.some((h) => lower.includes(h));
  }

  return false;
}

function getDirectorySizeBytes(dirPath) {
  if (!dirPath || !fs.existsSync(dirPath)) return 0;
  let total = 0;
  try {
    const entries = fs.readdirSync(dirPath, { withFileTypes: true });
    for (const entry of entries) {
      const full = path.join(dirPath, entry.name);
      try {
        if (entry.isDirectory()) {
          total += getDirectorySizeBytes(full);
        } else if (entry.isFile()) {
          total += fs.statSync(full).size;
        }
      } catch (_) {}
    }
  } catch (_) {}
  return total;
}

function formatBytesRu(bytes) {
  const b = Math.max(0, Number(bytes) || 0);
  if (b < 1024 * 100) return '0.0 МБ';
  const mb = b / (1024 * 1024);
  if (mb < 1024) return `${mb.toFixed(1)} МБ`;
  return `${(mb / 1024).toFixed(2)} ГБ`;
}

class TurboCache {
  constructor({ portableDataDir, sessionDir, getSession }) {
    this.portableDataDir = portableDataDir;
    this.sessionDir = sessionDir;
    this.getSession = getSession;
    this.turboDir = path.join(portableDataDir, 'turbo-cache');
    this.paletteFile = path.join(this.turboDir, 'palettes.json');
    this.sectionSnapFile = path.join(this.turboDir, 'section-snapshots.json');

    fs.mkdirSync(this.turboDir, { recursive: true });
    this.palettes = this._loadJsonSafe(this.paletteFile, {});
    this.sectionSnapshots = this._loadJsonSafe(this.sectionSnapFile, {});
    this._saveTimer = null;
  }

  _loadJsonSafe(filePath, fallback) {
    try {
      if (fs.existsSync(filePath)) {
        return JSON.parse(fs.readFileSync(filePath, 'utf8')) || fallback;
      }
    } catch (_) {}
    return fallback;
  }

  _scheduleSavePalettes() {
    clearTimeout(this._saveTimer);
    this._saveTimer = setTimeout(() => {
      try {
        fs.mkdirSync(this.turboDir, { recursive: true });
        fs.writeFileSync(this.paletteFile, JSON.stringify(this.palettes), 'utf8');
      } catch (_) {}
    }, 1200);
  }

  getPalette(coverUrl) {
    if (!coverUrl) return null;
    return this.palettes[coverUrl] || null;
  }

  setPalette(coverUrl, colors) {
    if (!coverUrl || !Array.isArray(colors)) return;
    const keys = Object.keys(this.palettes);
    if (keys.length > 800) {
      for (let i = 0; i < 200; i++) delete this.palettes[keys[i]];
    }
    this.palettes[coverUrl] = colors;
    this._scheduleSavePalettes();
  }

  getSectionSnapshot(sectionKey) {
    return this.sectionSnapshots[sectionKey] || null;
  }

  setSectionSnapshot(sectionKey, data) {
    if (!sectionKey || !data) return;
    this.sectionSnapshots[sectionKey] = {
      updatedAt: Date.now(),
      data
    };
    try {
      fs.mkdirSync(this.turboDir, { recursive: true });
      fs.writeFileSync(this.sectionSnapFile, JSON.stringify(this.sectionSnapshots), 'utf8');
    } catch (_) {}
  }

  /**
   * Активирует перехват HTTP-ответов для агрессивного SSD-кэширования обложек, баннеров, скриптов и аудио-треков ВК.
   */
  installNetworkAccelerator() {
    const ses = this.getSession();
    if (!ses || !ses.webRequest) return;

    try {
      ses.webRequest.onHeadersReceived(
        {
          urls: [
            '*://*.userapi.com/*',
            '*://*.vkuserphoto.ru/*',
            '*://*.vkuseraudio.net/*',
            '*://*.vkuserlive.net/*',
            '*://*.vk-cdn.net/*',
            '*://*.mycdn.me/*',
            '*://*.vk-portal.net/*',
            '*://*.vk.com/*',
            '*://*.vk.ru/*'
          ]
        },
        (details, callback) => {
          if (details.statusCode !== 200 && details.statusCode !== 206) {
            callback({ cancel: false });
            return;
          }

          const headers = { ...(details.responseHeaders || {}) };
          let contentType = '';
          for (const k of Object.keys(headers)) {
            if (k.toLowerCase() === 'content-type') {
              contentType = Array.isArray(headers[k]) ? headers[k][0] : String(headers[k]);
              break;
            }
          }

          const cacheStatic = isImmutableStaticOrImage(details.url, contentType);
          const cacheAudio = !cacheStatic && isCacheableAudioChunk(details.url, contentType);

          if (cacheStatic || cacheAudio) {
            for (const k of Object.keys(headers)) {
              const lk = k.toLowerCase();
              if (lk === 'cache-control' || lk === 'pragma' || lk === 'expires') {
                delete headers[k];
              }
            }
            // 30 дней для картинок/баннеров/скриптов и 7 дней для аудио-дорожек (0 мс чтение с SSD без сетевых задержек!)
            headers['Cache-Control'] = [
              cacheStatic
                ? 'public, max-age=2592000, immutable'
                : 'public, max-age=604800, immutable'
            ];
            callback({ cancel: false, responseHeaders: headers });
            return;
          }

          callback({ cancel: false });
        }
      );
    } catch (_) {}
  }

  /**
   * Возвращает суммарный размер всех кэшей (обложки, баннеры, треки, код-кэш Chromium), не затрагивая Cookies/сессию.
   */
  getCacheStats() {
    const cacheDirs = [
      path.join(this.sessionDir, 'Cache'),
      path.join(this.sessionDir, 'Code Cache'),
      path.join(this.sessionDir, 'GPUCache'),
      path.join(this.sessionDir, 'DawnCache'),
      path.join(this.sessionDir, 'DawnWebGPUCache'),
      path.join(this.portableDataDir, 'Cache'),
      path.join(this.portableDataDir, 'Code Cache'),
      path.join(this.portableDataDir, 'GPUCache'),
      this.turboDir
    ];

    const seen = new Set();
    let totalBytes = 0;
    for (const d of cacheDirs) {
      const norm = path.resolve(d).toLowerCase();
      if (seen.has(norm)) continue;
      seen.add(norm);
      totalBytes += getDirectorySizeBytes(d);
    }

    return {
      bytes: totalBytes,
      formatted: formatBytesRu(totalBytes)
    };
  }

  /**
   * Полностью очищает кэш треков, картинок и баннеров БЕЗ удаления кук и входа в аккаунт ВКонтакте!
   */
  async clearAllCaches() {
    clearTimeout(this._saveTimer);
    this.palettes = {};
    this.sectionSnapshots = {};

    const ses = this.getSession();
    if (ses) {
      try { await ses.clearCache(); } catch (_) {}
      try { await ses.clearCodeCaches({}); } catch (_) {}
    }

    const removableDirs = [
      path.join(this.sessionDir, 'Cache'),
      path.join(this.sessionDir, 'Code Cache'),
      path.join(this.sessionDir, 'GPUCache'),
      path.join(this.sessionDir, 'DawnCache'),
      path.join(this.portableDataDir, 'Cache'),
      path.join(this.portableDataDir, 'Code Cache'),
      path.join(this.portableDataDir, 'GPUCache'),
      this.turboDir
    ];

    for (const d of removableDirs) {
      try {
        if (fs.existsSync(d)) {
          fs.rmSync(d, { recursive: true, force: true });
        }
      } catch (_) {}
    }

    fs.mkdirSync(this.turboDir, { recursive: true });
    const after = this.getCacheStats();
    return {
      ok: true,
      bytes: after.bytes,
      formatted: after.formatted
    };
  }
}

module.exports = { TurboCache, formatBytesRu };
