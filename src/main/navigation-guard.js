/**
 * Модуль строгой изоляции навигации.
 * Не пускает неавторизованного пользователя на «гостевую стандартную музыку» (/audio без входа),
 * сразу направляя на страницу входа, а после входа открывает личную музыку пользователя.
 */

const AUTH_EXACT_HOSTS = new Set([
  'id.vk.ru',
  'id.vk.com',
  'login.vk.ru',
  'login.vk.com',
  'oauth.vk.ru',
  'oauth.vk.com',
  'qr.vk.ru',
  'qr.vk.com',
  'connect.vk.ru',
  'connect.vk.com',
  'passkey.vk.ru',
  'passkey.vk.com',
  'auth.vk.ru',
  'auth.vk.com',
  'sso.vk.ru',
  'sso.vk.com'
]);

const VK_SOCIAL_HOSTS = new Set([
  'vk.ru',
  'www.vk.ru',
  'm.vk.ru',
  'vk.com',
  'www.vk.com',
  'm.vk.com'
]);

const ALLOWED_MUSIC_PREFIXES = [
  '/audio',
  '/music',
  '/artist/',
  '/artist?',
  '/podcast',
  '/al_audio.php'
];

const ALWAYS_ALLOWED_AUTH_PREFIXES = [
  '/login',
  '/al_login.php',
  '/restore',
  '/join',
  '/auth',
  '/authn',
  '/deact',
  '/challenge'
];

const BLOCKED_SOCIAL_PREFIXES = [
  '/feed',
  '/al_feed.php',
  '/im',
  '/convo',
  '/mail',
  '/friends',
  '/groups',
  '/clips',
  '/video',
  '/games',
  '/app',
  '/services',
  '/market',
  '/ads',
  '/away.php',
  '/blog',
  '/dev',
  '/bugs',
  '/fave',
  '/bookmarks',
  '/settings',
  '/edit',
  '/wall',
  '/photo',
  '/albums',
  '/votes',
  '/payments'
];

function isAuthHost(host) {
  return (
    AUTH_EXACT_HOSTS.has(host) ||
    host.endsWith('.id.vk.ru') ||
    host.endsWith('.id.vk.com') ||
    host.endsWith('.login.vk.ru') ||
    host.endsWith('.login.vk.com') ||
    host.endsWith('.mail.ru') ||
    host.endsWith('.ok.ru') ||
    host.endsWith('.gosuslugi.ru')
  );
}

function isChallengePath(pathname) {
  const p = (pathname || '').toLowerCase();
  return (
    p.startsWith('/challenge') ||
    p.startsWith('/captcha') ||
    p.includes('not_robot') ||
    p.includes('captcha') ||
    p.includes('security_check')
  );
}

function isChallengeUrl(rawUrl) {
  if (!rawUrl || typeof rawUrl !== 'string') return false;
  try {
    const u = new URL(rawUrl);
    const host = u.hostname.toLowerCase();
    const path = (u.pathname || '').toLowerCase();
    const search = (u.search || '').toLowerCase();
    return (
      isChallengePath(path) ||
      host.includes('captcha') ||
      search.includes('not_robot') ||
      search.includes('captcha') ||
      search.includes('act=security')
    );
  } catch (_) {
    return false;
  }
}

class NavigationGuard {
  constructor(initialUserId = null) {
    this.knownUserId = initialUserId && /^\d+$/.test(String(initialUserId)) ? String(initialUserId) : null;
    this.lastRootRedirectAt = 0;
  }

  setKnownUserId(uid) {
    if (uid && /^\d+$/.test(String(uid)) && String(uid) !== '0') {
      this.knownUserId = String(uid);
      return true;
    }
    return false;
  }

  getStartupUrl(isAuthenticated) {
    if (!isAuthenticated) {
      return 'https://vk.ru/login';
    }
    return this.getMusicHomeUrl();
  }

  getMusicHomeUrl() {
    if (this.knownUserId) {
      return `https://vk.ru/audios${this.knownUserId}?section=general`;
    }
    return 'https://vk.ru/audio';
  }

  extractUserIdFromUrl(rawUrl) {
    try {
      const u = new URL(rawUrl);
      const match = u.pathname.match(/^\/audios(\d+)/);
      if (match && match[1] && match[1] !== '0') {
        this.knownUserId = match[1];
        return match[1];
      }
    } catch (_) {}
    return null;
  }

  evaluateUrl(rawUrl, isAuthenticated, options = {}) {
    const inMusicSession = !!(options && options.inMusicSession);

    if (!rawUrl || rawUrl === 'about:blank') {
      return { action: 'allow', mode: isAuthenticated ? 'music' : 'auth' };
    }

    let parsed;
    try {
      parsed = new URL(rawUrl);
    } catch (_) {
      return { action: 'block' };
    }

    if (parsed.protocol !== 'https:' && parsed.protocol !== 'http:') {
      return { action: 'block' };
    }

    const host = parsed.hostname.toLowerCase();
    const pathname = parsed.pathname || '/';
    const lowerPath = pathname.toLowerCase();

    // Всплывающее окно проверки «Вы не робот» открываем ТОЛЬКО тогда, когда пользователь УЖЕ находится в музыкальном плеере (inMusicSession === true)!
    // Во время первичного входа в аккаунт (inMusicSession === false) проверка спокойно открывается прямо внутри главного окна (без двойных окон!).
    if (isChallengeUrl(rawUrl)) {
      if (inMusicSession) {
        return { action: 'challenge-popup', target: rawUrl };
      }
      return { action: 'allow', mode: 'challenge' };
    }

    if (isAuthHost(host)) {
      // Если пользователь УЖЕ слушает музыку в аккаунте и не нажимал «Сменить аккаунт»,
      // любые внезапные проверки безопасности на id.vk.ru открываем во всплывающем окне, не закрывая плеер!
      if (inMusicSession && this.knownUserId) {
        return { action: 'challenge-popup', target: rawUrl };
      }
      return { action: 'allow', mode: 'auth' };
    }

    if (!VK_SOCIAL_HOSTS.has(host)) {
      if (
        host.endsWith('.vk.ru') ||
        host.endsWith('.vk.com') ||
        host.endsWith('.userapi.com') ||
        host.endsWith('.vk-portal.net')
      ) {
        return { action: 'allow', mode: isAuthenticated ? 'music' : 'auth' };
      }
      return { action: 'block' };
    }

    this.extractUserIdFromUrl(rawUrl);

    if (
      ALWAYS_ALLOWED_AUTH_PREFIXES.some(
        (p) => lowerPath === p || lowerPath.startsWith(p + '/') || lowerPath.startsWith(p + '?')
      )
    ) {
      if (inMusicSession && this.knownUserId) {
        return { action: 'challenge-popup', target: rawUrl };
      }
      return { action: 'allow', mode: 'auth' };
    }

    // Отправляем на /login ТОЛЬКО если пользователь еще ни разу не входил (нет ни кук, ни сохраненного userId)
    if (!isAuthenticated && !this.knownUserId && ALLOWED_MUSIC_PREFIXES.some((prefix) => lowerPath.startsWith(prefix))) {
      return { action: 'redirect-login', target: 'https://vk.ru/login' };
    }

    if (ALLOWED_MUSIC_PREFIXES.some((prefix) => lowerPath.startsWith(prefix))) {
      return { action: 'allow', mode: 'music' };
    }

    if (lowerPath === '/' || lowerPath === '/index.php') {
      if (!isAuthenticated) {
        return { action: 'allow', mode: 'auth' };
      }
      const now = Date.now();
      if (now - this.lastRootRedirectAt < 4000) {
        return { action: 'allow', mode: 'auth' };
      }
      this.lastRootRedirectAt = now;
      return { action: 'redirect-music', target: this.getMusicHomeUrl() };
    }

    if (BLOCKED_SOCIAL_PREFIXES.some((prefix) => lowerPath === prefix || lowerPath.startsWith(prefix))) {
      if (!isAuthenticated) {
        return { action: 'redirect-login', target: 'https://vk.ru/login' };
      }
      return { action: 'redirect-music', target: this.getMusicHomeUrl() };
    }

    if (isAuthenticated) {
      return { action: 'redirect-music', target: this.getMusicHomeUrl() };
    }

    return { action: 'allow', mode: 'auth' };
  }
}

module.exports = {
  NavigationGuard,
  isAuthHost,
  isChallengePath,
  isChallengeUrl,
  VK_SOCIAL_HOSTS,
  ALLOWED_MUSIC_PREFIXES
};
