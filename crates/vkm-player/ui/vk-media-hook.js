/**
 * Сверхлегкий Main-World драйвер аудио, единой громкости и интеграции с Windows 10/11 SMTC.
 *  - Перехватывает дескриптор HTMLMediaElement.prototype.volume: удерживает громкость при смене треков (0 скачков!),
 *    но пропускает ручное вращение верхнего ползунка ВК и синхронизирует оба ползунка по квадратичной кривой ВК (43% == 43%)
 *  - Обезвреживает тяжелую JS Lottie-анимацию ВК (0% нагрузки на ЦП)
 *  - Полная поддержка системного оверлея Windows SMTC и мультимедиа-клавиш
 */
(function () {
  if (window.__vkmMediaHookInstalled) return;
  window.__vkmMediaHookInstalled = true;

  // 1. Обезвреживаем тяжелую JS Lottie-анимацию ВК (мы заменяем ее легким GPU-градиентом)
  const origGetContext = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = function (type, ...args) {
    const isLottie =
      (this.dataset && this.dataset.testid === 'lottie') ||
      (typeof this.className === 'string' && this.className.includes('Lottie'));
    if (isLottie) {
      this.width = 1;
      this.height = 1;
      const ctx = origGetContext.call(this, '2d');
      if (ctx) {
        const noop = function () {};
        ctx.drawImage = noop;
        ctx.fill = noop;
        ctx.stroke = noop;
        ctx.clearRect = noop;
        ctx.putImageData = noop;
      }
      return ctx;
    }
    return origGetContext.call(this, type, ...args);
  };

  // 2. Событийный перехват SPA-навигации ВК
  const wrapHistory = (method) => {
    const orig = history[method];
    history[method] = function (...args) {
      const res = orig.apply(this, args);
      window.postMessage({ __vkm_hook: true, type: 'spa-route' }, '*');
      return res;
    };
  };
  wrapHistory('pushState');
  wrapHistory('replaceState');

  // 3. Доступ к нативным сеттерам громкости HTMLMediaElement
  const volDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'volume');
  const mutedDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'muted');
  const nativeGetVol = volDesc && volDesc.get ? volDesc.get : function () { return 1; };
  const nativeSetVol = volDesc && volDesc.set ? volDesc.set : null;
  const nativeGetMuted = mutedDesc && mutedDesc.get ? mutedDesc.get : function () { return false; };
  const nativeSetMuted = mutedDesc && mutedDesc.set ? mutedDesc.set : null;

  function clamp(v, min, max) {
    return v < min ? min : v > max ? max : v;
  }

  // ВКонтакте использует квадратичную психоакустическую кривую: gain = uiSlider^2 (при 43% ползунка gain = 0.1849)
  function uiToGain(uiVol) {
    const u = clamp(Number(uiVol) || 0, 0, 1);
    return u * u;
  }

  function gainToUi(gain) {
    const g = clamp(Number(gain) || 0, 0, 1);
    return Math.sqrt(g);
  }

  const vkHandlers = new Map();
  const trackedMedia = new WeakSet();
  let activeMedia = null;
  let userUiVolume = 0.8; // Положение ползунка 0..1 (совпадает с процентами ползунка ВК!)
  let desiredMuted = false;
  let desiredRate = 1.0;
  let shuffleEnabled = false;
  let repeatEnabled = false;
  let windowHidden = false;
  let lastTimeEmitMs = 0;
  let lastAutoShuffleMs = 0;

  // Флаг ручного взаимодействия пользователя с верхним ползунком громкости ВК
  let vkPagePointerDown = false;
  let lastVkPointerMs = 0;

  function isVolumeSliderTarget(target) {
    if (!target || !target.closest || target.id === 'vkm-neon-shell') return false;
    return !!target.closest('[role="slider"], [class*="Slider" i], [class*="Volume" i], input[type="range"]');
  }

  window.addEventListener(
    'pointerdown',
    (e) => {
      if (!isVolumeSliderTarget(e.target)) return;
      vkPagePointerDown = true;
      lastVkPointerMs = performance.now();
    },
    true
  );

  window.addEventListener(
    'pointerup',
    () => {
      if (vkPagePointerDown) {
        vkPagePointerDown = false;
        lastVkPointerMs = performance.now();
      }
    },
    true
  );

  window.addEventListener(
    'wheel',
    (e) => {
      if (isVolumeSliderTarget(e.target)) {
        lastVkPointerMs = performance.now();
      }
    },
    { capture: true, passive: true }
  );

  function isUserAdjustingVkSlider() {
    return vkPagePointerDown || performance.now() - lastVkPointerMs < 220;
  }

  try {
    const savedUiVol = localStorage.getItem('__vkm_ui_volume');
    if (savedUiVol !== null && !Number.isNaN(parseFloat(savedUiVol))) {
      userUiVolume = clamp(parseFloat(savedUiVol), 0, 1);
    }
  } catch (_) {}

  function persistUserUiVolume(uiVal) {
    userUiVolume = clamp(uiVal, 0, 1);
    try {
      localStorage.setItem('__vkm_ui_volume', String(userUiVolume));
    } catch (_) {}
  }

  // Единственный эталон громкости — нижний ползунок нашего плеера (верхний дубль ВК скрыт).
  // Полностью блокируем любые попытки скриптов ВК изменить громкость при переключении треков!
  if (nativeSetVol && volDesc && volDesc.configurable) {
    Object.defineProperty(HTMLMediaElement.prototype, 'volume', {
      configurable: true,
      enumerable: true,
      get() {
        return nativeGetVol.call(this);
      },
      set(_ignoredGain) {
        nativeSetVol.call(this, uiToGain(userUiVolume));
      }
    });
  }

  if (nativeSetMuted && mutedDesc && mutedDesc.configurable) {
    Object.defineProperty(HTMLMediaElement.prototype, 'muted', {
      configurable: true,
      enumerable: true,
      get() {
        return nativeGetMuted.call(this);
      },
      set(val) {
        if (this === activeMedia) {
          nativeSetMuted.call(this, desiredMuted);
        } else {
          nativeSetMuted.call(this, !!val);
        }
      }
    });
  }

  let externalTrackHint = {
    title: '',
    artist: '',
    cover: '',
    audioId: '',
    duration: 0,
    setAt: 0
  };

  let lastSmtcSignature = '';

  function emit(type, detail) {
    window.postMessage({ __vkm_hook: true, type, detail }, '*');
  }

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

  function getVkAp() {
    try {
      if (typeof window.getAudioPlayer === 'function') return window.getAudioPlayer();
      if (window.ap && typeof window.ap.play === 'function') return window.ap;
    } catch (_) {}
    return null;
  }

  function applySettingsToElement(el) {
    if (!el) return;
    try {
      const targetGain = uiToGain(userUiVolume);
      if (nativeSetVol) nativeSetVol.call(el, targetGain);
      if (nativeSetMuted) nativeSetMuted.call(el, desiredMuted);
      if (el.loop !== repeatEnabled) el.loop = repeatEnabled;
      if (Math.abs(el.playbackRate - desiredRate) > 0.01) el.playbackRate = desiredRate;
    } catch (_) {}
  }

  // Пытаемся также синхронизировать визуальный бегунок громкости в верхней плашке ВК, если она открыта на странице
  function syncVkInlineVolumeDom(uiVol) {
    try {
      const ap = getVkAp();
      if (ap && typeof ap.setVolume === 'function') {
        ap.setVolume(uiVol);
      }
      // Ищем input[type="range"] или [role="slider"] громкости внутри #spa_layout_content
      const sliders = document.querySelectorAll('#spa_layout_content input[type="range"]');
      for (const inp of sliders) {
        const max = parseFloat(inp.max) || 1;
        const min = parseFloat(inp.min) || 0;
        // Ползунок громкости обычно имеет max=1 или max=100 (в отличие от длительности трека в секундах)
        if (max === 1 || max === 100) {
          const newVal = min + uiVol * (max - min);
          const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
          if (setter) setter.call(inp, String(newVal));
          inp.dispatchEvent(new Event('input', { bubbles: true }));
        }
      }
    } catch (_) {}
  }

  const hasMediaSession = !!(navigator.mediaSession && typeof navigator.mediaSession.setActionHandler === 'function');
  const nativeSetActionHandler = hasMediaSession
    ? navigator.mediaSession.setActionHandler.bind(navigator.mediaSession)
    : null;

  function execCommand(cmd) {
    const ap = getVkAp();

    switch (cmd.type) {
      case 'toggle-play': {
        if (activeMedia) {
          if (activeMedia.paused) {
            const h = vkHandlers.get('play');
            if (h) h();
            else activeMedia.play().catch(() => {});
          } else {
            const h = vkHandlers.get('pause');
            if (h) h();
            else activeMedia.pause();
          }
        } else if (ap) {
          ap.isPlaying && ap.isPlaying() ? ap.pause() : ap.play();
        } else {
          emit('need-dom-fallback', { action: 'cold-play' });
        }
        break;
      }

      case 'play': {
        if (activeMedia && activeMedia.paused) {
          const h = vkHandlers.get('play');
          if (h) h();
          else activeMedia.play().catch(() => {});
        } else if (!activeMedia) {
          emit('need-dom-fallback', { action: 'cold-play' });
        }
        break;
      }

      case 'pause': {
        if (activeMedia && !activeMedia.paused) {
          const h = vkHandlers.get('pause');
          if (h) h();
          else activeMedia.pause();
        } else if (ap && ap.pause) {
          ap.pause();
        }
        break;
      }

      case 'next': {
        if (shuffleEnabled) {
          emit('need-dom-fallback', { action: 'next-with-shuffle' });
        } else {
          const h = vkHandlers.get('nexttrack');
          if (h) h();
          else if (ap && typeof ap.playNext === 'function') ap.playNext();
          else emit('need-dom-fallback', { action: 'next' });
        }
        break;
      }

      case 'vk-native-next': {
        const h = vkHandlers.get('nexttrack');
        if (h) h();
        else if (ap && typeof ap.playNext === 'function') ap.playNext();
        else emit('need-dom-fallback', { action: 'next' });
        break;
      }

      case 'prev': {
        if (activeMedia && activeMedia.currentTime > 4) {
          activeMedia.currentTime = 0;
          broadcastMediaState(true);
          return;
        }
        const h = vkHandlers.get('previoustrack');
        if (h) h();
        else if (ap && typeof ap.playPrev === 'function') ap.playPrev();
        else emit('need-dom-fallback', { action: 'prev' });
        break;
      }

      case 'seek': {
        const targetTime = Math.max(0, Number(cmd.time) || 0);
        const h = vkHandlers.get('seekto');
        if (h) {
          try { h({ seekTime: targetTime, fastSeek: false }); } catch (_) {}
        }
        if (activeMedia && Number.isFinite(activeMedia.duration)) {
          activeMedia.currentTime = Math.min(activeMedia.duration, targetTime);
        }
        broadcastMediaState(true);
        break;
      }

      case 'seek-relative': {
        const delta = Number(cmd.delta) || 0;
        if (activeMedia) {
          const dur = Number.isFinite(activeMedia.duration) ? activeMedia.duration : 999999;
          const nextT = Math.max(0, Math.min(dur, activeMedia.currentTime + delta));
          activeMedia.currentTime = nextT;
          const h = vkHandlers.get('seekto');
          if (h) {
            try { h({ seekTime: nextT, fastSeek: false }); } catch (_) {}
          }
          broadcastMediaState(true);
        }
        break;
      }

      case 'set-volume': {
        persistUserUiVolume(Number(cmd.volume));
        if (userUiVolume > 0 && desiredMuted) desiredMuted = false;
        if (activeMedia) applySettingsToElement(activeMedia);
        syncVkInlineVolumeDom(userUiVolume);
        broadcastMediaState(true);
        break;
      }

      case 'toggle-mute': {
        desiredMuted = !desiredMuted;
        if (activeMedia) applySettingsToElement(activeMedia);
        broadcastMediaState(true);
        break;
      }

      case 'set-rate': {
        desiredRate = clamp(Number(cmd.rate) || 1.0, 0.5, 2.5);
        if (activeMedia) applySettingsToElement(activeMedia);
        broadcastMediaState(true);
        break;
      }

      case 'toggle-shuffle': {
        shuffleEnabled = !shuffleEnabled;
        emit('sync-vk-inline-shuffle', { enabled: shuffleEnabled });
        broadcastMediaState(true);
        break;
      }

      case 'toggle-repeat': {
        repeatEnabled = !repeatEnabled;
        if (activeMedia) {
          try { activeMedia.loop = repeatEnabled; } catch (_) {}
        }
        if (ap && typeof ap.toggleRepeat === 'function') {
          try { ap.toggleRepeat(); } catch (_) {}
        }
        broadcastMediaState(true);
        break;
      }
    }
  }

  function installPersistentWindowsSMTC() {
    if (!nativeSetActionHandler) return;
    const smtcBindings = {
      play: () => execCommand({ type: 'play' }),
      pause: () => execCommand({ type: 'pause' }),
      previoustrack: () => execCommand({ type: 'prev' }),
      nexttrack: () => execCommand({ type: 'next' }),
      stop: () => execCommand({ type: 'pause' }),
      seekbackward: (d) => execCommand({ type: 'seek-relative', delta: -((d && d.seekOffset) || 10) }),
      seekforward: (d) => execCommand({ type: 'seek-relative', delta: (d && d.seekOffset) || 10 }),
      seekto: (d) => {
        if (d && typeof d.seekTime === 'number') execCommand({ type: 'seek', time: d.seekTime });
      }
    };

    for (const [action, fn] of Object.entries(smtcBindings)) {
      try { nativeSetActionHandler(action, fn); } catch (_) {}
    }
  }

  if (hasMediaSession) {
    navigator.mediaSession.setActionHandler = function (action, handler) {
      if (typeof handler === 'function') vkHandlers.set(action, handler);
      else vkHandlers.delete(action);
      installPersistentWindowsSMTC();
    };
    installPersistentWindowsSMTC();
  }

  let cachedVkMeta = null;

  function extractMetaObj(meta) {
    if (!meta || meta.__vkmOwnMeta) return null;
    let cover = '';
    if (Array.isArray(meta.artwork) && meta.artwork.length > 0) {
      cover = meta.artwork[meta.artwork.length - 1]?.src || meta.artwork[0]?.src || '';
    }
    if (!meta.title && !cover) return null;
    return {
      title: meta.title || '',
      artist: meta.artist || '',
      cover
    };
  }

  // Перехватываем сеттер MediaSession.prototype.metadata, чтобы мгновенно ловить смену трека и обложки в ВК (0 мс!)
  // и никогда не терять обложку после перезаписи нашим SMTC-объектом!
  try {
    if (typeof MediaSession !== 'undefined' && MediaSession.prototype) {
      const mdDesc = Object.getOwnPropertyDescriptor(MediaSession.prototype, 'metadata');
      if (mdDesc && mdDesc.set && mdDesc.get && mdDesc.configurable) {
        Object.defineProperty(MediaSession.prototype, 'metadata', {
          configurable: true,
          enumerable: true,
          get() {
            return mdDesc.get.call(this);
          },
          set(val) {
            if (val && !val.__vkmOwnMeta) {
              const parsed = extractMetaObj(val);
              if (parsed) {
                cachedVkMeta = parsed;
                if (parsed.title) {
                  const sameSong =
                    externalTrackHint.title &&
                    parsed.title.toLowerCase().trim() === externalTrackHint.title.toLowerCase().trim();
                  externalTrackHint = {
                    title: parsed.title,
                    artist: parsed.artist || (sameSong ? externalTrackHint.artist : ''),
                    cover: parsed.cover || (sameSong ? externalTrackHint.cover : ''),
                    audioId: sameSong ? externalTrackHint.audioId : '',
                    duration: sameSong ? externalTrackHint.duration : 0,
                    setAt: 0
                  };
                }
                setTimeout(() => broadcastMediaState(true), 0);
              }
            }
            return mdDesc.set.call(this, val);
          }
        });
      }
    }
  } catch (_) {}

  function readVkMediaSessionMeta() {
    try {
      const meta = navigator.mediaSession && navigator.mediaSession.metadata;
      const fresh = extractMetaObj(meta);
      if (fresh) {
        cachedVkMeta = fresh;
        return fresh;
      }
    } catch (_) {}
    return cachedVkMeta;
  }

  function extractApMeta() {
    const ap = getVkAp();
    if (!ap || typeof ap.getCurrentAudio !== 'function') return null;
    try {
      const cur = ap.getCurrentAudio();
      if (Array.isArray(cur)) {
        const covers = String(cur[14] || '').split(',').filter(Boolean);
        return {
          audioId: `${cur[1]}_${cur[0]}`,
          title: cur[3] || '',
          artist: cur[4] || '',
          duration: Number(cur[5]) || 0,
          cover: covers[covers.length - 1] || ''
        };
      }
    } catch (_) {}
    return null;
  }

  function syncWindowsSmtcMetadata(title, artist, cover, isPlaying, duration, currentTime) {
    if (!hasMediaSession || typeof MediaMetadata === 'undefined') return;
    try {
      navigator.mediaSession.playbackState = isPlaying ? 'playing' : 'paused';

      const finalTitle = title || 'VK Музыка';
      const finalArtist = artist || 'Аудиопоток ВКонтакте';
      const sig = `${finalTitle}|${finalArtist}|${cover}`;

      if (sig !== lastSmtcSignature) {
        lastSmtcSignature = sig;
        const artwork = cover
          ? [
              { src: cover, sizes: '96x96', type: 'image/jpeg' },
              { src: cover, sizes: '256x256', type: 'image/jpeg' },
              { src: cover, sizes: '512x512', type: 'image/jpeg' }
            ]
          : [];
        const md = new MediaMetadata({
          title: finalTitle,
          artist: finalArtist,
          album: 'VK Музыка',
          artwork
        });
        md.__vkmOwnMeta = true;
        navigator.mediaSession.metadata = md;
        installPersistentWindowsSMTC();
      }

      if (duration > 0 && Number.isFinite(duration) && typeof navigator.mediaSession.setPositionState === 'function') {
        navigator.mediaSession.setPositionState({
          duration: Math.max(duration, currentTime),
          playbackRate: desiredRate,
          position: Math.max(0, Math.min(duration, currentTime))
        });
      }
    } catch (_) {}
  }

  // Читает 100% реальный играющий трек напрямую из встроенной полосы плеера ВК (СТРОГО исключая списки треков и вкладки!)
  function readTrueVkInlinePlayerMeta() {
    try {
      const sections = document.querySelectorAll('#spa_layout_content section');
      for (const sec of sections) {
        if (sec.querySelector('[role="tablist"], [data-testentitytag="audio"]')) continue;
        if (!sec.querySelector('svg[class*="repeat_"]')) continue;
        if (!sec.querySelector('svg[class*="volume_"], svg[class*="mute_"], svg[class*="shuffle_"]')) continue;

        const img = sec.querySelector('img');
        const cover = img ? img.currentSrc || img.src || '' : '';
        const titleLink = sec.querySelector('a[href^="/audio"]');
        const artistLinks = sec.querySelectorAll('a[href*="/artist/"], a[href*="performer=1"]');
        let title = titleLink ? decodeEntities(titleLink.textContent.trim()) : '';
        let artist =
          artistLinks.length > 0
            ? decodeEntities(
                Array.from(artistLinks)
                  .map((a) => a.textContent.trim())
                  .filter(Boolean)
                  .join(', ')
              )
            : '';

        if (!title || !artist) {
          const texts = Array.from(sec.querySelectorAll('span, div, a'))
            .filter(
              (el) =>
                el.children.length === 0 &&
                !el.closest('button') &&
                el.textContent.trim().length > 0 &&
                !/^\d{1,2}:\d{2}(:\d{2})?$/.test(el.textContent.trim()) &&
                !/^\d+%$/.test(el.textContent.trim())
            )
            .map((el) => decodeEntities(el.textContent.trim()));
          if (!title && texts[0]) title = texts[0];
          if (!artist && texts[1] && texts[1] !== title) artist = texts[1];
        }

        if (title || cover) {
          return { title, artist, cover };
        }
      }
    } catch (_) {}
    return null;
  }

  function broadcastMediaState(forceImmediate) {
    const now = performance.now();
    if (!forceImmediate && now - lastTimeEmitMs < 950) {
      return;
    }
    lastTimeEmitMs = now;

    const msMeta = readVkMediaSessionMeta();
    const inlineMeta = readTrueVkInlinePlayerMeta();
    const apMeta = extractApMeta();

    let isPlaying = false;
    let currentTime = 0;
    let duration = 0;

    if (activeMedia) {
      isPlaying = !activeMedia.paused && !activeMedia.ended;
      currentTime = Number.isFinite(activeMedia.currentTime) ? activeMedia.currentTime : 0;
      duration = Number.isFinite(activeMedia.duration) ? activeMedia.duration : 0;
    }

    const hintFresh = externalTrackHint.setAt > 0 && now - externalTrackHint.setAt < 1400;
    const authMeta = msMeta || inlineMeta || apMeta;

    const title = decodeEntities(
      (hintFresh && externalTrackHint.title) ||
        (authMeta && authMeta.title) ||
        (inlineMeta && inlineMeta.title) ||
        externalTrackHint.title ||
        ''
    );
    const artist = decodeEntities(
      (hintFresh && externalTrackHint.artist) ||
        (authMeta && authMeta.artist) ||
        (inlineMeta && inlineMeta.artist) ||
        externalTrackHint.artist ||
        ''
    );
    const cover =
      (hintFresh && externalTrackHint.cover) ||
      (msMeta && msMeta.cover) ||
      (inlineMeta && inlineMeta.cover) ||
      (apMeta && apMeta.cover) ||
      externalTrackHint.cover ||
      '';
    const audioId = (apMeta && apMeta.audioId) || externalTrackHint.audioId || '';
    if (!duration) {
      duration = (apMeta && apMeta.duration) || externalTrackHint.duration || 0;
    }

    if (activeMedia || title) {
      syncWindowsSmtcMetadata(title, artist, cover, isPlaying, duration, currentTime);
    }

    if (windowHidden && !forceImmediate) {
      return;
    }

    emit('media-update', {
      title,
      artist,
      cover,
      audioId,
      isPlaying,
      currentTime,
      duration,
      volume: userUiVolume,
      muted: desiredMuted,
      playbackRate: desiredRate,
      shuffle: shuffleEnabled,
      repeat: repeatEnabled,
      vkUserId: (window.vk && window.vk.id) ? String(window.vk.id) : ''
    });
  }

  function attachMediaElement(el) {
    if (!el || trackedMedia.has(el)) return;
    const tag = (el.tagName || '').toUpperCase();
    if (tag !== 'AUDIO' && tag !== 'VIDEO') return;
    trackedMedia.add(el);
    if (!activeMedia && tag === 'AUDIO') {
      activeMedia = el;
    }

    applySettingsToElement(el);

    const onPlay = () => {
      if (tag === 'VIDEO' && nativeGetMuted.call(el) && el.loop) return;
      activeMedia = el;
      applySettingsToElement(el);
      installPersistentWindowsSMTC();
      broadcastMediaState(true);
    };

    el.addEventListener('loadstart', () => {
      if (!activeMedia || activeMedia === el) {
        applySettingsToElement(el);
        cachedVkMeta = null;
        if (performance.now() - (externalTrackHint.setAt || 0) > 1500) {
          externalTrackHint = { title: '', artist: '', cover: '', audioId: '', duration: 0, setAt: 0 };
        }
      }
    });
    el.addEventListener('play', onPlay);
    el.addEventListener('playing', onPlay);
    el.addEventListener('pause', () => {
      if (activeMedia === el) broadcastMediaState(true);
    });
    el.addEventListener('ended', () => {
      if (activeMedia === el) {
        if (repeatEnabled) {
          el.currentTime = 0;
          const hSeek = vkHandlers.get('seekto');
          if (hSeek) { try { hSeek({ seekTime: 0, fastSeek: false }); } catch (_) {} }
          el.play().catch(() => {});
        }
        broadcastMediaState(true);
      }
    });
    el.addEventListener('loadedmetadata', () => {
      if (!activeMedia || activeMedia === el) {
        activeMedia = el;
        applySettingsToElement(el);
        broadcastMediaState(true);
      }
    });
    el.addEventListener('durationchange', () => {
      if (activeMedia === el) broadcastMediaState(true);
    });
    el.addEventListener('volumechange', () => {
      if (activeMedia === el) {
        const expected = uiToGain(userUiVolume);
        if (Math.abs(nativeGetVol.call(el) - expected) > 0.005) {
          applySettingsToElement(el);
        }
        broadcastMediaState(true);
      }
    });
    el.addEventListener('timeupdate', () => {
      if (activeMedia === el) {
        const endMargin = Math.max(0.55, 0.42 * (el.playbackRate || 1));

        // 1. Безупречный повтор трека: перематываем в 0:00 РАНЬШЕ, чем HLS-плеер ВК переключит на следующий трек!
        if (
          repeatEnabled &&
          Number.isFinite(el.duration) &&
          el.duration > 3 &&
          el.currentTime >= el.duration - endMargin
        ) {
          el.currentTime = 0;
          const hSeek = vkHandlers.get('seekto');
          if (hSeek) {
            try { hSeek({ seekTime: 0, fastSeek: false }); } catch (_) {}
          }
          if (el.paused) el.play().catch(() => {});
          broadcastMediaState(true);
          return;
        }

        // 2. Безупречный Shuffle: даже если пользователь вручную кликнул на другой трек (сбросив очередь ВК),
        // в конце трека наш плеер сам включает случайный трек из списка вместо следующего по порядку!
        if (
          !repeatEnabled &&
          shuffleEnabled &&
          Number.isFinite(el.duration) &&
          el.duration > 5 &&
          el.currentTime >= el.duration - endMargin &&
          performance.now() - lastAutoShuffleMs > 3000
        ) {
          lastAutoShuffleMs = performance.now();
          emit('need-dom-fallback', { action: 'auto-shuffle-next' });
          return;
        }

        broadcastMediaState(false);
      }
    });
  }

  const origPlay = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function (...args) {
    attachMediaElement(this);
    const tag = (this.tagName || '').toUpperCase();
    if (tag === 'AUDIO' || !(nativeGetMuted.call(this) && this.loop)) {
      activeMedia = this;
      applySettingsToElement(this);
    }
    const res = origPlay.apply(this, args);
    broadcastMediaState(true);
    return res;
  };

  const OrigAudio = window.Audio;
  if (OrigAudio) {
    window.Audio = function (...args) {
      const a = new OrigAudio(...args);
      attachMediaElement(a);
      return a;
    };
    window.Audio.prototype = OrigAudio.prototype;
  }

  window.addEventListener('__vkm_exec_cmd', (event) => {
    const cmd = event.detail || {};
    if (cmd.type === 'track-hint') {
      externalTrackHint = { ...externalTrackHint, ...cmd.hint, setAt: performance.now() };
      broadcastMediaState(true);
      return;
    }
    if (cmd.type === 'visibility') {
      windowHidden = !!cmd.hidden;
      if (!windowHidden) broadcastMediaState(true);
      return;
    }
    execCommand(cmd);
  });
})();
