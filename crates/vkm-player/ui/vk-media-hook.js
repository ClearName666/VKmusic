/**
 * Сверхлегкий Main-World драйвер аудио, единой громкости, синхронизации треков/VK Микс и Windows 10/11 SMTC.
 *  - Событийная многоисточниковая машина метаданных с монотонной защитой (MediaSession + MediaMetadata in-place + VK Inline Bar + AP + DOM)
 *  - Полная поддержка «Слушать VK Микс», переключения из трея, мини-плеера и системного плеера Windows SMTC
 *  - Точное отслеживание буферизации/загрузки потока и удержание квадратичной громкости ВК (0 скачков!)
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

  const vkHandlers = new Map();
  const trackedMedia = new WeakSet();
  const knownMediaSet = new Set();
  let activeMedia = null;
  let userUiVolume = 0.8;
  let desiredMuted = false;
  let desiredRate = 1.0;
  let shuffleEnabled = false;
  let nativeVkShuffleSynced = false;
  let repeatEnabled = false;
  let windowHidden = false;
  let isVkMixActive = false;
  let playbackSessionStarted = false;

  let lastTimeEmitMs = 0;
  let lastAutoShuffleMs = 0;
  let lastManualSeekAt = 0;
  let lastKnownDuration = 0;
  let optimisticSeekTime = -1;
  let optimisticSeekUntil = 0;
  let seekVerifySeq = 0;
  let lastLoggedWinnerSig = '';
  let lastPrevRewindAt = 0;
  let lastTrayEmitSig = '';
  let inSmtcSync = false;

  // Точное отслеживание загрузки / буферизации аудиопотока
  let bufferingSince = 0;
  let bufferingImmediate = false;
  let lastPlayIntentAt = 0;
  let lastProgressMediaTime = -1;
  let bufferingGraceTimer = null;
  let bufferingPauseCheckTimer = null;
  let bufferingExpireTimer = null;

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

  // Полностью блокируем любые попытки скриптов ВК изменить громкость при переключении треков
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

  // Многоисточниковые записи метаданных с монотонной временной отметкой updatedAt (performance.now())
  let minValidCandidateAt = 0;
  let pendingClickHint = {
    title: '',
    artist: '',
    cover: '',
    audioId: '',
    duration: 0,
    clickedAt: 0,
    updatedAt: 0
  };
  let vkAuthoritativeMeta = null;
  let inlineBarMeta = null;
  let lastInlineSig = '';
  let suppressedInlineTitle = '';
  let apMetaState = null;
  let lastApSig = '';
  let activeRowMeta = null;
  let lastActiveRowSig = '';

  function emit(type, detail) {
    window.postMessage({ __vkm_hook: true, type, detail }, '*');
  }

  function hookLog(level, stage, message) {
    emit('hook-log', { level, stage, message: String(message || '') });
  }

  function getEffectiveDuration(el) {
    if (el && Number.isFinite(el.duration) && el.duration > 0) {
      return el.duration;
    }
    if (el && el.seekable && el.seekable.length > 0) {
      try {
        const end = el.seekable.end(el.seekable.length - 1);
        if (Number.isFinite(end) && end > 0) return end;
      } catch (_) {}
    }
    if (apMetaState && Number(apMetaState.duration) > 0) {
      return Number(apMetaState.duration);
    }
    if (lastKnownDuration > 0) {
      return lastKnownDuration;
    }
    try {
      const spa = document.getElementById('spa_layout_content');
      if (spa) {
        const sliders = spa.querySelectorAll('[role="slider"][aria-valuemax]');
        for (const sl of sliders) {
          if (sl.closest('[class*="volume" i]')) continue;
          const maxV = Number(sl.getAttribute('aria-valuemax'));
          if (Number.isFinite(maxV) && maxV > 1 && maxV !== 100 && maxV !== 1) {
            return maxV;
          }
        }
      }
    } catch (_) {}
    return 0;
  }

  function isTimeInsideBufferedRange(el, sec) {
    if (!el || !el.buffered) return false;
    try {
      for (let i = 0; i < el.buffered.length; i++) {
        const s = el.buffered.start(i);
        const e = el.buffered.end(i);
        if (sec >= s - 0.5 && sec <= e + 0.5) return true;
      }
    } catch (_) {}
    return false;
  }

  function reconcileActiveMedia(shouldBroadcast) {
    try {
      const domAudios = document.querySelectorAll('audio');
      for (const a of domAudios) {
        attachMediaElement(a);
      }
      if (knownMediaSet.size > 24) {
        for (const el of Array.from(knownMediaSet)) {
          if (!el.isConnected && el.paused && el !== activeMedia) {
            knownMediaSet.delete(el);
          }
        }
      }
      const curPlaying = activeMedia && !activeMedia.paused && !activeMedia.ended;
      if (!curPlaying) {
        for (const el of knownMediaSet) {
          const tag = (el.tagName || '').toUpperCase();
          if (tag === 'VIDEO' && nativeGetMuted.call(el) && el.loop) continue;
          if (!el.paused && !el.ended) {
            if (activeMedia !== el) {
              activeMedia = el;
              playbackSessionStarted = true;
              applySettingsToElement(el);
              hookLog('INFO', 'AUDIO_RECONCILE', `Promoted playing <${tag.toLowerCase()}> t=${(el.currentTime || 0).toFixed(1)}s`);
            }
            break;
          }
        }
      }
      if (!activeMedia && domAudios.length > 0) {
        activeMedia = domAudios[domAudios.length - 1];
      }
    } catch (_) {}
    if (shouldBroadcast) {
      lastTrayEmitSig = '';
      broadcastMediaState(true);
    }
  }

  /**
   * Безопасная одноканальная перемотка без двойного вызова SourceBuffer (исправляет зависание HLS/MSE и поломку очереди ВК!).
   */
  function performSafeSeek(rawTargetSec, reason) {
    reconcileActiveMedia(false);
    const dur = getEffectiveDuration(activeMedia);
    const raw = Math.max(0, Number(rawTargetSec) || 0);
    const safeTime = dur > 1.0 ? clamp(raw, 0, Math.max(0, dur - 0.35)) : raw;

    lastManualSeekAt = performance.now();
    optimisticSeekTime = safeTime;
    optimisticSeekUntil = lastManualSeekAt + 1400;
    const seq = ++seekVerifySeq;

    const hSeek = vkHandlers.get('seekto');
    if (typeof hSeek === 'function') {
      try {
        hSeek({ seekTime: safeTime, fastSeek: false });
        hookLog('INFO', 'SEEK', `method=vkHandlers.seekto reason=${reason} target=${safeTime.toFixed(2)}s dur=${dur.toFixed(2)}s`);
      } catch (err) {
        hookLog('ERROR', 'SEEK', `vkHandlers.seekto threw (${reason}): ${err && err.message ? err.message : err}`);
        if (activeMedia) {
          try { activeMedia.currentTime = safeTime; } catch (_) {}
        }
      }
      // Мягкая подстраховка через 260 мс ТОЛЬКО для прогрессивных (не blob: MSE) потоков или уже буферизованного отрезка
      setTimeout(() => {
        if (seq !== seekVerifySeq || !activeMedia) return;
        const cur = Number.isFinite(activeMedia.currentTime) ? activeMedia.currentTime : 0;
        if (Math.abs(cur - safeTime) > 3.5) {
          const src = String(activeMedia.currentSrc || activeMedia.src || '');
          const isMseBlob = src.startsWith('blob:');
          if (!isMseBlob || isTimeInsideBufferedRange(activeMedia, safeTime)) {
            try {
              activeMedia.currentTime = safeTime;
              hookLog('WARN', 'SEEK', `Applied safe fallback currentTime=${safeTime.toFixed(2)}s (was ${cur.toFixed(2)}s)`);
            } catch (_) {}
          }
        }
      }, 260);
      return safeTime;
    }

    const ap = getVkAp();
    if (ap && typeof ap.seekCurrentAudio === 'function') {
      try {
        ap.seekCurrentAudio(safeTime);
        hookLog('INFO', 'SEEK', `method=ap.seekCurrentAudio reason=${reason} target=${safeTime.toFixed(2)}s`);
        return safeTime;
      } catch (_) {}
    }

    if (activeMedia) {
      try {
        activeMedia.currentTime = safeTime;
        optimisticSeekUntil = 0;
        hookLog('INFO', 'SEEK', `method=audio.currentTime reason=${reason} target=${safeTime.toFixed(2)}s dur=${dur.toFixed(2)}s`);
      } catch (err) {
        hookLog('ERROR', 'SEEK', `audio.currentTime failed (${reason}): ${err && err.message ? err.message : err}`);
      }
    } else {
      hookLog('WARN', 'SEEK', `No activeMedia found during seek (${reason}) target=${safeTime.toFixed(2)}s`);
    }
    return safeTime;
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

  function normStr(s) {
    return decodeEntities(s || '')
      .toLowerCase()
      .replace(/\s+/g, ' ')
      .trim();
  }

  function isPrefixBoundaryMatch(a, b) {
    if (!a || !b) return false;
    if (a === b) return true;
    const shorter = a.length < b.length ? a : b;
    const longer = a.length < b.length ? b : a;
    if (shorter.length < 2 || !longer.startsWith(shorter)) return false;
    const nextCh = longer.charAt(shorter.length);
    return /[\s(\-[—–•/,:;!]/.test(nextCh);
  }

  function areCandidatesSameTrack(winner, cand) {
    if (!winner || !cand) return false;
    if (winner.audioId && cand.audioId) {
      return winner.audioId === cand.audioId;
    }
    const wTitle = normStr(winner.title);
    const cTitle = normStr(cand.title);
    if (!wTitle || !cTitle || !isPrefixBoundaryMatch(wTitle, cTitle)) return false;
    const wArt = normStr(winner.artist);
    const cArt = normStr(cand.artist);
    if (wArt && cArt) {
      return wArt === cArt || wArt.includes(cArt) || cArt.includes(wArt);
    }
    return true;
  }

  function clearPendingClickHint() {
    if (pendingClickHint.updatedAt > minValidCandidateAt) {
      minValidCandidateAt = pendingClickHint.updatedAt;
    }
    pendingClickHint = {
      title: '',
      artist: '',
      cover: '',
      audioId: '',
      duration: 0,
      clickedAt: 0,
      updatedAt: 0
    };
  }

  function hasRecentPlayIntent() {
    if (activeMedia && !activeMedia.paused && !activeMedia.ended) return true;
    return lastPlayIntentAt > 0 && performance.now() - lastPlayIntentAt < 4200;
  }

  function computeIsBufferingNow() {
    if (bufferingSince <= 0) return false;
    const elapsed = performance.now() - bufferingSince;
    if (elapsed > 12000) {
      bufferingSince = 0;
      bufferingImmediate = false;
      return false;
    }
    if (bufferingImmediate) return true;
    return elapsed >= 240;
  }

  function clearBufferingState() {
    const wasActive = bufferingSince > 0;
    bufferingSince = 0;
    bufferingImmediate = false;
    clearTimeout(bufferingGraceTimer);
    clearTimeout(bufferingPauseCheckTimer);
    clearTimeout(bufferingExpireTimer);
    if (wasActive) {
      broadcastMediaState(true);
    }
  }

  function markBufferingStart(immediate) {
    const now = performance.now();
    if (bufferingSince <= 0) {
      bufferingSince = now;
    }
    if (immediate) {
      bufferingImmediate = true;
      lastPlayIntentAt = now;
    }
    clearTimeout(bufferingGraceTimer);
    clearTimeout(bufferingPauseCheckTimer);
    clearTimeout(bufferingExpireTimer);

    if (!bufferingImmediate) {
      bufferingGraceTimer = setTimeout(() => {
        if (bufferingSince > 0) broadcastMediaState(true);
      }, 250);
    }
    bufferingPauseCheckTimer = setTimeout(() => {
      if (
        bufferingSince > 0 &&
        activeMedia &&
        activeMedia.paused &&
        activeMedia.readyState >= 2 &&
        performance.now() - lastPlayIntentAt > 620
      ) {
        clearBufferingState();
      }
    }, 680);
    bufferingExpireTimer = setTimeout(() => {
      if (bufferingSince > 0) {
        bufferingSince = 0;
        bufferingImmediate = false;
        broadcastMediaState(true);
      }
    }, 12100);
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

  function syncVkInlineVolumeDom(uiVol) {
    try {
      const ap = getVkAp();
      if (ap && typeof ap.setVolume === 'function') {
        ap.setVolume(uiVol);
      }
      const sliders = document.querySelectorAll('#spa_layout_content input[type="range"]');
      for (const inp of sliders) {
        const max = parseFloat(inp.max) || 1;
        const min = parseFloat(inp.min) || 0;
        if (max === 1 || max === 100) {
          const newVal = min + uiVol * (max - min);
          const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
          if (setter) setter.call(inp, String(newVal));
          inp.dispatchEvent(new Event('input', { bubbles: true }));
        }
      }
    } catch (_) {}
  }

  function detectVkMixHeroPlayingState() {
    try {
      const spa = document.getElementById('spa_layout_content');
      if (!spa) return null;
      const labels = spa.querySelectorAll('span, div');
      for (const el of labels) {
        if (el.children.length === 0 && /Слушать VK Микс/i.test((el.textContent || '').trim())) {
          let box = el.parentElement;
          for (let d = 0; d < 4 && box; d++) {
            if (box.querySelector('svg[class*="pause_"]')) return true;
            if (box.querySelector('svg[class*="play_"]')) return false;
            box = box.parentElement;
          }
          break;
        }
      }
    } catch (_) {}
    return null;
  }

  const hasMediaSession = !!(navigator.mediaSession && typeof navigator.mediaSession.setActionHandler === 'function');
  const nativeSetActionHandler = hasMediaSession
    ? navigator.mediaSession.setActionHandler.bind(navigator.mediaSession)
    : null;

  function execCommand(cmd) {
    const ap = getVkAp();

    switch (cmd.type) {
      case 'toggle-play': {
        playbackSessionStarted = true;
        if (activeMedia) {
          if (activeMedia.paused) {
            markBufferingStart(true);
            const h = vkHandlers.get('play');
            if (h) h();
            else activeMedia.play().catch(() => {});
          } else {
            lastPlayIntentAt = 0;
            clearBufferingState();
            const h = vkHandlers.get('pause');
            if (h) h();
            else activeMedia.pause();
          }
        } else if (ap) {
          if (ap.isPlaying && ap.isPlaying()) {
            lastPlayIntentAt = 0;
            clearBufferingState();
            ap.pause();
          } else {
            markBufferingStart(true);
            ap.play();
          }
        } else {
          markBufferingStart(true);
          emit('need-dom-fallback', { action: 'cold-play' });
        }
        broadcastMediaState(true);
        break;
      }

      case 'play': {
        playbackSessionStarted = true;
        markBufferingStart(true);
        if (activeMedia && activeMedia.paused) {
          const h = vkHandlers.get('play');
          if (h) h();
          else activeMedia.play().catch(() => {});
        } else if (!activeMedia) {
          emit('need-dom-fallback', { action: 'cold-play' });
        }
        broadcastMediaState(true);
        break;
      }

      case 'pause': {
        lastPlayIntentAt = 0;
        clearBufferingState();
        if (activeMedia && !activeMedia.paused) {
          const h = vkHandlers.get('pause');
          if (h) h();
          else activeMedia.pause();
        } else if (ap && ap.pause) {
          ap.pause();
        }
        broadcastMediaState(true);
        break;
      }

      case 'enter-vk-mix': {
        playbackSessionStarted = true;
        isVkMixActive = true;
        clearPendingClickHint();
        if (cmd.pausing) {
          lastPlayIntentAt = 0;
          clearBufferingState();
        } else {
          markBufferingStart(true);
        }
        broadcastMediaState(true);
        break;
      }

      case 'exit-vk-mix': {
        isVkMixActive = false;
        break;
      }

      case 'next': {
        playbackSessionStarted = true;
        clearPendingClickHint();
        markBufferingStart(true);
        const mixHeroState = detectVkMixHeroPlayingState();
        if (mixHeroState === true) isVkMixActive = true;

        if (!isVkMixActive && shuffleEnabled && !nativeVkShuffleSynced) {
          emit('need-dom-fallback', {
            action: 'next-with-shuffle',
            hasNativeNext: vkHandlers.has('nexttrack'),
            isVkMix: false
          });
        } else {
          const h = vkHandlers.get('nexttrack');
          if (h) h();
          else if (ap && typeof ap.playNext === 'function') ap.playNext();
          else emit('need-dom-fallback', { action: 'next', hasNativeNext: false, isVkMix: isVkMixActive });
        }
        broadcastMediaState(true);
        break;
      }

      case 'vk-native-next': {
        playbackSessionStarted = true;
        clearPendingClickHint();
        markBufferingStart(true);
        const h = vkHandlers.get('nexttrack');
        if (h) h();
        else if (ap && typeof ap.playNext === 'function') ap.playNext();
        else emit('need-dom-fallback', { action: 'next', hasNativeNext: false, isVkMix: isVkMixActive });
        broadcastMediaState(true);
        break;
      }

      case 'prev': {
        playbackSessionStarted = true;
        const now = performance.now();
        const doublePressPrev = now - lastPrevRewindAt < 1800;
        if (activeMedia && activeMedia.currentTime > 4 && !doublePressPrev) {
          lastPrevRewindAt = now;
          performSafeSeek(0, 'prev-rewind');
          broadcastMediaState(true);
          return;
        }
        lastPrevRewindAt = 0;
        optimisticSeekUntil = 0;
        clearPendingClickHint();
        markBufferingStart(true);
        const h = vkHandlers.get('previoustrack');
        if (h) h();
        else if (ap && typeof ap.playPrev === 'function') ap.playPrev();
        else emit('need-dom-fallback', { action: 'prev', isVkMix: isVkMixActive });
        broadcastMediaState(true);
        break;
      }

      case 'seek': {
        const targetTime = Math.max(0, Number(cmd.time) || 0);
        performSafeSeek(targetTime, 'timeline-scrub');
        broadcastMediaState(true);
        break;
      }

      case 'seek-relative': {
        const delta = Number(cmd.delta) || 0;
        reconcileActiveMedia(false);
        const baseNow =
          optimisticSeekUntil > performance.now() && optimisticSeekTime >= 0
            ? optimisticSeekTime
            : activeMedia && Number.isFinite(activeMedia.currentTime)
            ? activeMedia.currentTime
            : 0;
        performSafeSeek(baseNow + delta, `relative(${delta})`);
        broadcastMediaState(true);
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
        if (!shuffleEnabled) nativeVkShuffleSynced = false;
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

      case 'request-sync': {
        reconcileActiveMedia(true);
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

  function sanitizeArtworkUrl(rawSrc) {
    if (!rawSrc || typeof rawSrc !== 'string') return '';
    const trimmed = rawSrc.trim();
    if (!trimmed) return '';
    if (trimmed.startsWith('data:')) return trimmed;
    try {
      const u = new URL(trimmed, window.location.href);
      if (u.origin === window.location.origin && u.pathname === window.location.pathname) {
        return '';
      }
      if (u.protocol === 'https:' || u.protocol === 'http:') return u.href;
    } catch (_) {}
    return '';
  }

  function extractMetaObj(meta) {
    if (!meta || meta.__vkmFallbackMeta) return null;
    let cover = '';
    if (Array.isArray(meta.artwork) && meta.artwork.length > 0) {
      for (let i = meta.artwork.length - 1; i >= 0; i--) {
        const clean = sanitizeArtworkUrl(meta.artwork[i] && meta.artwork[i].src);
        if (clean) {
          cover = clean;
          break;
        }
      }
    }
    if (meta.__vkmFallbackCover && cover === meta.__vkmFallbackCover) {
      cover = '';
    }
    const title = (meta.title || '').trim();
    let artist = (meta.artist || '').trim();
    if (meta.__vkmFallbackArtist && artist === meta.__vkmFallbackArtist) {
      artist = '';
    }
    if (!title && !cover) return null;
    return { title, artist, cover };
  }

  function commitAuthoritativeVkMeta(parsed) {
    if (!parsed || (!parsed.title && !parsed.cover)) return;
    playbackSessionStarted = true;
    const now = performance.now();
    const sameClicked =
      pendingClickHint.title &&
      parsed.title &&
      isPrefixBoundaryMatch(normStr(parsed.title), normStr(pendingClickHint.title));
    vkAuthoritativeMeta = {
      title: parsed.title,
      artist: parsed.artist || (sameClicked ? pendingClickHint.artist : ''),
      cover: parsed.cover || (sameClicked ? pendingClickHint.cover : ''),
      audioId: sameClicked ? pendingClickHint.audioId : '',
      duration: sameClicked ? pendingClickHint.duration : 0,
      updatedAt: now
    };
    if (inlineBarMeta && normStr(inlineBarMeta.title) !== normStr(parsed.title)) {
      suppressedInlineTitle = inlineBarMeta.title;
      lastInlineSig = '';
    }
  }

  // Перехват как полной замены MediaSession.prototype.metadata, так и мутаций полей MediaMetadata.prototype на месте!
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
            const res = mdDesc.set.call(this, val);
            if (!inSmtcSync && val && !val.__vkmFallbackMeta) {
              const parsed = extractMetaObj(val);
              if (parsed) {
                commitAuthoritativeVkMeta(parsed);
                setTimeout(() => broadcastMediaState(true), 0);
              }
            }
            return res;
          }
        });
      }
    }

    if (typeof MediaMetadata !== 'undefined' && MediaMetadata.prototype) {
      let pendingMutatedInstance = null;
      let microtaskScheduled = false;
      for (const prop of ['title', 'artist', 'album', 'artwork']) {
        const pDesc = Object.getOwnPropertyDescriptor(MediaMetadata.prototype, prop);
        if (pDesc && pDesc.set && pDesc.get && pDesc.configurable) {
          Object.defineProperty(MediaMetadata.prototype, prop, {
            configurable: true,
            enumerable: pDesc.enumerable,
            get: pDesc.get,
            set(val) {
              const r = pDesc.set.call(this, val);
              if (!inSmtcSync) {
                this.__vkmFallbackMeta = false;
                if (prop === 'artwork') this.__vkmFallbackCover = '';
                if (prop === 'artist') this.__vkmFallbackArtist = '';
                pendingMutatedInstance = this;
                if (!microtaskScheduled) {
                  microtaskScheduled = true;
                  const flush = () => {
                    microtaskScheduled = false;
                    const target = pendingMutatedInstance;
                    pendingMutatedInstance = null;
                    if (target) {
                      const parsed = extractMetaObj(target);
                      if (parsed && parsed.title) {
                        commitAuthoritativeVkMeta(parsed);
                        broadcastMediaState(true);
                      }
                    }
                  };
                  if (typeof queueMicrotask === 'function') queueMicrotask(flush);
                  else Promise.resolve().then(flush);
                }
              }
              return r;
            }
          });
        }
      }
    }
  } catch (_) {}

  function readVkMediaSessionMeta() {
    try {
      const meta = navigator.mediaSession && navigator.mediaSession.metadata;
      const fresh = extractMetaObj(meta);
      if (fresh && fresh.title) {
        if (
          !vkAuthoritativeMeta ||
          vkAuthoritativeMeta.title !== fresh.title ||
          vkAuthoritativeMeta.artist !== fresh.artist ||
          vkAuthoritativeMeta.cover !== fresh.cover
        ) {
          commitAuthoritativeVkMeta(fresh);
        }
      }
    } catch (_) {}
    return vkAuthoritativeMeta;
  }

  // Безопасное чтение живой верхней полосы плеера ВК (работает и для обычных очередей, и для «Слушать VK Микс»!)
  function readRawVkInlinePlayerMeta() {
    try {
      const spa = document.getElementById('spa_layout_content');
      if (!spa) return null;
      const candidates = Array.from(
        spa.querySelectorAll('section, :scope > div > div:first-child')
      );
      for (const sec of candidates) {
        if (sec.closest('#vkm-dom-mirror')) continue;
        if (sec.querySelector('[role="tablist"], [data-testentitytag="audio"]')) continue;
        if (!sec.querySelector('svg[class*="repeat_"]')) continue;
        if (!sec.querySelector('svg[class*="volume_"], svg[class*="mute_"], svg[class*="shuffle_"]')) continue;

        const barIsPlaying = !!sec.querySelector('svg[class*="pause_"]');
        let cover = '';
        const img = sec.querySelector('img');
        if (img && (img.currentSrc || img.src)) {
          cover = sanitizeArtworkUrl(img.currentSrc || img.src);
        } else {
          const bgEl = sec.querySelector('[style*="background-image"]');
          if (bgEl && bgEl.style && bgEl.style.backgroundImage) {
            const m = bgEl.style.backgroundImage.match(/url\(["']?([^"')]+)["']?\)/i);
            if (m && m[1]) cover = sanitizeArtworkUrl(m[1]);
          }
        }

        const titleLink = sec.querySelector('a[href^="/audio"]');
        let audioId = '';
        if (titleLink) {
          const hm = (titleLink.getAttribute('href') || '').match(/\/audio(-?\d+_\d+)/);
          if (hm && hm[1]) audioId = hm[1];
        }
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
          const leafTexts = Array.from(sec.querySelectorAll('span, div, a'))
            .filter((el) => {
              if (el.children.length > 0) return false;
              if (el.closest('button, [role="button"], [role="slider"], svg, style, script')) return false;
              const t = (el.textContent || '').trim();
              if (!t) return false;
              if (/^[+-−–]?\d{1,2}:\d{2}(:\d{2})?$/.test(t)) return false;
              if (/^\d+%$/.test(t)) return false;
              if (/^\d+(\.\d+)?x$/i.test(t)) return false;
              return true;
            })
            .map((el) => decodeEntities(el.textContent.trim()));
          if (!title && leafTexts[0]) title = leafTexts[0];
          if (!artist && leafTexts[1] && leafTexts[1] !== title) artist = leafTexts[1];
        }

        if (title) {
          return { title, artist, cover, audioId, barIsPlaying };
        }
      }
    } catch (_) {}
    return null;
  }

  function pollInlineBarMeta() {
    const raw = readRawVkInlinePlayerMeta();
    if (!raw || !raw.title) return false;
    if (raw.barIsPlaying) {
      playbackSessionStarted = true;
    }
    const sig = `${raw.title}|${raw.artist}|${raw.cover}|${raw.audioId}`;
    if (!playbackSessionStarted) {
      lastInlineSig = sig;
      suppressedInlineTitle = raw.title;
      return false;
    }
    if (suppressedInlineTitle && normStr(raw.title) === normStr(suppressedInlineTitle) && !raw.barIsPlaying) {
      return false;
    }
    if (sig !== lastInlineSig) {
      lastInlineSig = sig;
      suppressedInlineTitle = '';
      inlineBarMeta = {
        title: raw.title,
        artist: raw.artist,
        cover: raw.cover,
        audioId: raw.audioId,
        duration: 0,
        updatedAt: performance.now()
      };
      return true;
    }
    return false;
  }

  function pollActiveDomRowMeta() {
    if (isVkMixActive || !playbackSessionStarted) return false;
    try {
      const spa = document.getElementById('spa_layout_content');
      if (!spa) return false;
      const rows = spa.querySelectorAll('[data-testentitytag="audio"]');
      for (const row of rows) {
        if (row.closest('#vkm-dom-mirror')) continue;
        if (!row.querySelector('svg[class*="pause_"]')) continue;
        const audioId = row.getAttribute('data-audio-id') || '';
        const titleLink = row.querySelector('a[href^="/audio"]');
        const artistLinks = row.querySelectorAll('a[href*="/artist/"], a[href*="performer=1"]');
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
        if (!title) {
          const firstSpan = Array.from(row.querySelectorAll('span, div')).find(
            (el) => el.children.length === 0 && el.textContent.trim().length > 0 && !/^\d+:\d+$/.test(el.textContent.trim())
          );
          if (firstSpan) title = decodeEntities(firstSpan.textContent.trim());
        }
        let cover = '';
        const rImg = row.querySelector('img');
        if (rImg && (rImg.currentSrc || rImg.src)) {
          cover = sanitizeArtworkUrl(rImg.currentSrc || rImg.src);
        }
        if (!title) continue;
        const sig = `${audioId}|${title}|${artist}|${cover}`;
        if (sig !== lastActiveRowSig) {
          lastActiveRowSig = sig;
          // Не перебиваем свежий клик пользователя старой еще не погасшей иконкой паузы предыдущего трека
          if (
            pendingClickHint.updatedAt > 0 &&
            performance.now() - pendingClickHint.updatedAt < 2500 &&
            !areCandidatesSameTrack(pendingClickHint, { audioId, title, artist })
          ) {
            return false;
          }
          activeRowMeta = {
            title,
            artist,
            cover,
            audioId,
            duration: 0,
            updatedAt: performance.now()
          };
          return true;
        }
        break;
      }
    } catch (_) {}
    return false;
  }

  function extractApMeta() {
    const ap = getVkAp();
    if (!ap || typeof ap.getCurrentAudio !== 'function') return apMetaState;
    try {
      const cur = ap.getCurrentAudio();
      let parsed = null;
      if (Array.isArray(cur) && (cur[3] || cur[0])) {
        const covers = String(cur[14] || '')
          .split(',')
          .map((s) => sanitizeArtworkUrl(s))
          .filter(Boolean);
        parsed = {
          audioId: `${cur[1]}_${cur[0]}`,
          title: decodeEntities(String(cur[3] || '')),
          artist: decodeEntities(String(cur[4] || '')),
          duration: Number(cur[5]) || 0,
          cover: covers[covers.length - 1] || ''
        };
      } else if (cur && typeof cur === 'object' && cur.title) {
        const rawCov =
          (cur.album && cur.album.thumb && (cur.album.thumb.photo_600 || cur.album.thumb.photo_300)) ||
          cur.thumb ||
          cur.coverUrl ||
          '';
        parsed = {
          audioId: cur.owner_id && cur.id ? `${cur.owner_id}_${cur.id}` : String(cur.audio_id || ''),
          title: decodeEntities(String(cur.title || '')),
          artist: decodeEntities(String(cur.artist || '')),
          duration: Number(cur.duration) || 0,
          cover: sanitizeArtworkUrl(rawCov)
        };
      }
      if (parsed && parsed.title) {
        const sig = `${parsed.audioId}|${parsed.title}|${parsed.artist}|${parsed.cover}`;
        if (sig !== lastApSig) {
          lastApSig = sig;
          playbackSessionStarted = true;
          apMetaState = { ...parsed, updatedAt: performance.now() };
        }
      }
    } catch (_) {}
    return apMetaState;
  }

  function syncWindowsSmtcMetadata(_title, _artist, _cover, isPlaying, duration, currentTime) {
    // Нативный Rust-модуль smtc.rs в VK Music.exe управляет карточкой Windows SMTC напрямую через HWND и AUMID (0 пропаданий и «VK Музыка» вместо «Неизвестное приложение»!).
    // Здесь мы НЕ перезаписываем navigator.mediaSession.metadata, чтобы оригинальный объект MediaMetadata ВК оставался нетронутым.
    if (!hasMediaSession) return;
    try {
      navigator.mediaSession.playbackState = isPlaying ? 'playing' : 'paused';
      if (duration > 0 && Number.isFinite(duration) && typeof navigator.mediaSession.setPositionState === 'function') {
        navigator.mediaSession.setPositionState({
          duration: Math.max(duration, currentTime),
          playbackRate: desiredRate,
          position: Math.max(0, Math.min(duration, currentTime))
        });
      }
    } catch (_) {}
  }

  function broadcastMediaState(forceImmediate) {
    const now = performance.now();

    pollInlineBarMeta();
    pollActiveDomRowMeta();
    const msMeta = readVkMediaSessionMeta();
    const apMeta = extractApMeta();

    const mixHeroPlaying = detectVkMixHeroPlayingState();
    if (mixHeroPlaying === true) {
      isVkMixActive = true;
    } else if (mixHeroPlaying === false && activeMedia && !activeMedia.paused && isVkMixActive) {
      // Если кнопка VK Микс показывает ▶, а аудио играет из обычного списка/плейлиста
      if (activeRowMeta && activeRowMeta.updatedAt > 0) {
        isVkMixActive = false;
      }
    }

    let isPlaying = false;
    let currentTime = 0;
    let duration = 0;

    if (activeMedia) {
      isPlaying = !activeMedia.paused && !activeMedia.ended;
      const rawCur = Number.isFinite(activeMedia.currentTime) ? activeMedia.currentTime : 0;
      if (optimisticSeekUntil > now && optimisticSeekTime >= 0) {
        if (Math.abs(rawCur - optimisticSeekTime) < 1.8) {
          optimisticSeekUntil = 0;
          currentTime = rawCur;
        } else {
          currentTime = optimisticSeekTime;
        }
      } else {
        currentTime = rawCur;
      }
      duration = getEffectiveDuration(activeMedia);
    }

    const candidates = [
      pendingClickHint,
      msMeta,
      inlineBarMeta,
      apMeta,
      isVkMixActive ? null : activeRowMeta
    ].filter((c) => c && c.title && c.updatedAt > 0 && c.updatedAt >= minValidCandidateAt);

    let winner = null;
    for (const c of candidates) {
      if (!winner || c.updatedAt > winner.updatedAt) {
        winner = c;
      }
    }

    if (winner && winner !== inlineBarMeta && inlineBarMeta && normStr(inlineBarMeta.title) !== normStr(winner.title)) {
      suppressedInlineTitle = inlineBarMeta.title;
      lastInlineSig = '';
    }

    let title = winner ? decodeEntities(winner.title || '') : '';
    let artist = winner ? decodeEntities(winner.artist || '') : '';
    let cover = winner ? winner.cover || '' : '';
    let audioId = winner ? winner.audioId || '' : '';
    let fallbackDur = winner ? Number(winner.duration) || 0 : 0;

    // Обогащаем недостающие поля СТРОГО только из кандидатов ТОГО ЖЕ трека (свежее 6 секунд для обложки)
    if (winner) {
      for (const c of candidates) {
        if (c === winner || !areCandidatesSameTrack(winner, c)) continue;
        if (!artist && c.artist) artist = decodeEntities(c.artist);
        if (!audioId && c.audioId) audioId = c.audioId;
        if (!fallbackDur && c.duration) fallbackDur = Number(c.duration) || 0;
        if (!cover && c.cover && Math.abs(winner.updatedAt - c.updatedAt) <= 6000) {
          cover = c.cover;
        }
      }
    }

    if (!duration && fallbackDur > 0) {
      duration = fallbackDur;
    }
    if (duration > 0) {
      lastKnownDuration = duration;
    }
    if (title) {
      const winSig = `${audioId}|${title}|${artist}`;
      if (winSig !== lastLoggedWinnerSig) {
        if (lastLoggedWinnerSig) {
          optimisticSeekUntil = 0;
        }
        lastLoggedWinnerSig = winSig;
        hookLog('INFO', 'TRACK', `Track resolved: "${artist} — ${title}" (id=${audioId || '-'}, mix=${isVkMixActive}, dur=${Math.round(duration)}s)`);
      }
    }

    const isBuffering = computeIsBufferingNow();
    const sessionActive =
      playbackSessionStarted ||
      isPlaying ||
      isBuffering ||
      (!!activeMedia && activeMedia.currentTime > 0) ||
      !!winner;

    if (activeMedia || title) {
      syncWindowsSmtcMetadata(title, artist, cover, isPlaying, duration, currentTime);
    }

    const traySig = `${title}|${artist}|${cover}|${isPlaying ? 1 : 0}|${isBuffering ? 1 : 0}|${Math.round(userUiVolume * 100)}|${desiredMuted ? 1 : 0}`;
    const trayStateChanged = traySig !== lastTrayEmitSig;

    if (!forceImmediate && !trayStateChanged && now - lastTimeEmitMs < 420) {
      return;
    }
    if (windowHidden && !forceImmediate && !trayStateChanged) {
      return;
    }

    lastTimeEmitMs = now;
    lastTrayEmitSig = traySig;

    emit('media-update', {
      title,
      artist,
      cover,
      audioId,
      sessionActive,
      isPlaying,
      isBuffering,
      isVkMix: isVkMixActive,
      currentTime,
      duration,
      volume: userUiVolume,
      muted: desiredMuted,
      playbackRate: desiredRate,
      shuffle: shuffleEnabled,
      repeat: repeatEnabled,
      vkUserId: window.vk && window.vk.id ? String(window.vk.id) : ''
    });
  }

  // Наблюдатель DOM верхней полосы плеера ВК (использует setTimeout вместо rAF, чтобы 100% работать в трее и при свернутом окне!)
  let domObserverAttached = false;
  let domPollTimer = null;
  function attachInlinePlayerDomObserver() {
    if (domObserverAttached || !document.body) return;
    domObserverAttached = true;
    pollInlineBarMeta();

    const obs = new MutationObserver((mutations) => {
      let relevant = false;
      for (let i = 0; i < mutations.length; i++) {
        const m = mutations[i];
        const t = m.target;
        if (t && t.nodeType === 1) {
          if (t.id === 'vkm-neon-shell' || t.id === 'vkm-dom-mirror' || t.id === 'vkm-ambient-bg') continue;
          if (t.closest && (t.closest('#vkm-dom-mirror') || t.closest('#vkm-neon-shell'))) continue;
          if (m.type === 'attributes' && m.attributeName === 'style') {
            if (!t.style || !t.style.backgroundImage) continue;
          }
        }
        relevant = true;
        break;
      }
      if (!relevant || domPollTimer) return;
      domPollTimer = setTimeout(() => {
        domPollTimer = null;
        const inlineChanged = pollInlineBarMeta();
        const rowChanged = pollActiveDomRowMeta();
        if (inlineChanged || rowChanged) {
          broadcastMediaState(true);
        }
      }, 32);
    });

    obs.observe(document.body, {
      childList: true,
      characterData: true,
      attributes: true,
      attributeFilter: ['src', 'srcset', 'style'],
      subtree: true
    });
  }

  if (document.readyState !== 'loading' && document.body) {
    attachInlinePlayerDomObserver();
  } else {
    window.addEventListener('DOMContentLoaded', attachInlinePlayerDomObserver, { once: true });
  }

  function attachMediaElement(el) {
    if (!el || trackedMedia.has(el)) return;
    const tag = (el.tagName || '').toUpperCase();
    if (tag !== 'AUDIO' && tag !== 'VIDEO') return;
    trackedMedia.add(el);
    knownMediaSet.add(el);
    if (!activeMedia && tag === 'AUDIO') {
      activeMedia = el;
    }

    applySettingsToElement(el);

    const onPlay = () => {
      if (tag === 'VIDEO' && nativeGetMuted.call(el) && el.loop) return;
      playbackSessionStarted = true;
      activeMedia = el;
      applySettingsToElement(el);
      installPersistentWindowsSMTC();
      if (el.readyState < 3) {
        markBufferingStart(false);
      }
      broadcastMediaState(true);
    };

    const onPlayingReady = () => {
      if (tag === 'VIDEO' && nativeGetMuted.call(el) && el.loop) return;
      playbackSessionStarted = true;
      activeMedia = el;
      lastProgressMediaTime = Number.isFinite(el.currentTime) ? el.currentTime : 0;
      clearBufferingState();
      applySettingsToElement(el);
      installPersistentWindowsSMTC();
      broadcastMediaState(true);
    };

    el.addEventListener('loadstart', () => {
      if (!activeMedia || activeMedia === el) {
        applySettingsToElement(el);
        // Если прошло >2.5 сек с последнего ручного клика по строке — это переключение на НОВЫЙ поток!
        if (pendingClickHint.clickedAt > 0 && performance.now() - pendingClickHint.clickedAt > 2500) {
          clearPendingClickHint();
        }
        if (hasRecentPlayIntent()) {
          markBufferingStart(false);
          broadcastMediaState(true);
        }
      }
    });

    el.addEventListener('waiting', () => {
      if (activeMedia === el && (!el.paused || hasRecentPlayIntent())) {
        markBufferingStart(false);
        broadcastMediaState(true);
      }
    });

    el.addEventListener('seeking', () => {
      if (activeMedia === el && (!el.paused || hasRecentPlayIntent())) {
        markBufferingStart(false);
      }
    });

    el.addEventListener('seeked', () => {
      if (activeMedia === el) {
        optimisticSeekUntil = 0;
        if (el.paused || el.readyState >= 3) {
          clearBufferingState();
        }
        broadcastMediaState(true);
      }
    });

    el.addEventListener('stalled', () => {
      if (activeMedia === el && !el.paused && el.readyState < 3) {
        markBufferingStart(false);
        broadcastMediaState(true);
      }
    });

    el.addEventListener('canplay', () => {
      if (activeMedia === el && (el.paused || el.readyState >= 3)) {
        clearBufferingState();
      }
    });

    el.addEventListener('canplaythrough', () => {
      if (activeMedia === el) {
        clearBufferingState();
      }
    });

    el.addEventListener('error', () => {
      if (activeMedia === el) {
        clearBufferingState();
        const code = el.error ? el.error.code : 0;
        const msg = el.error && el.error.message ? el.error.message : '';
        hookLog('ERROR', 'AUDIO_ERROR', `MediaElement error code=${code} msg="${msg}" src=${el.currentSrc || ''}`);
        if (code !== 1 && hasRecentPlayIntent() && el.currentSrc) {
          emit('media-error', { code });
        }
        broadcastMediaState(true);
      }
    });

    el.addEventListener('play', onPlay);
    el.addEventListener('playing', onPlayingReady);

    el.addEventListener('pause', () => {
      if (activeMedia === el) {
        if (performance.now() - lastPlayIntentAt > 620) {
          clearBufferingState();
        }
        broadcastMediaState(true);
      }
    });

    el.addEventListener('ended', () => {
      if (activeMedia === el) {
        if (repeatEnabled) {
          performSafeSeek(0, 'repeat-ended');
          el.play().catch(() => {});
        } else {
          // Сбрасываем старый клик только если авто-шаффл не кликнул следующий трек за ~0.5 сек до конца!
          if (pendingClickHint.clickedAt === 0 || performance.now() - pendingClickHint.clickedAt > 2000) {
            clearPendingClickHint();
          }
          markBufferingStart(false);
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
      if (!el.paused && !el.ended && activeMedia !== el) {
        const tagUp = (el.tagName || '').toUpperCase();
        if (tagUp === 'AUDIO' || !(nativeGetMuted.call(el) && el.loop)) {
          activeMedia = el;
          playbackSessionStarted = true;
          applySettingsToElement(el);
        }
      }
      if (activeMedia === el) {
        if (!el.paused && Number.isFinite(el.currentTime)) {
          if (lastProgressMediaTime >= 0 && Math.abs(el.currentTime - lastProgressMediaTime) > 0.04) {
            if (bufferingSince > 0) clearBufferingState();
          }
          lastProgressMediaTime = el.currentTime;
        }

        const effDur = getEffectiveDuration(el);
        const endMargin = Math.max(0.55, 0.42 * (el.playbackRate || 1));

        if (
          repeatEnabled &&
          effDur > 3 &&
          el.currentTime >= effDur - endMargin &&
          performance.now() - lastManualSeekAt > 1200
        ) {
          performSafeSeek(0, 'repeat-near-end');
          if (el.paused) el.play().catch(() => {});
          broadcastMediaState(true);
          return;
        }

        if (
          !repeatEnabled &&
          !isVkMixActive &&
          shuffleEnabled &&
          !nativeVkShuffleSynced &&
          effDur > 5 &&
          el.currentTime >= effDur - endMargin &&
          performance.now() - lastManualSeekAt > 1800 &&
          performance.now() - lastAutoShuffleMs > 3000
        ) {
          lastAutoShuffleMs = performance.now();
          emit('need-dom-fallback', {
            action: 'auto-shuffle-next',
            hasNativeNext: vkHandlers.has('nexttrack'),
            isVkMix: false
          });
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
      playbackSessionStarted = true;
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

  // Перехватываем создание <audio>/<video> через React/DOM (document.createElement) и глобальные capture-события,
  // чтобы даже после многих часов работы в фоне трея новый <audio>-элемент ВК мгновенно становился activeMedia!
  const origCreateElement = Document.prototype.createElement;
  if (origCreateElement) {
    Document.prototype.createElement = function (tagName, options) {
      const el = origCreateElement.call(this, tagName, options);
      if (typeof tagName === 'string') {
        const lower = tagName.toLowerCase();
        if (lower === 'audio' || lower === 'video') {
          attachMediaElement(el);
        }
      }
      return el;
    };
  }

  for (const evName of ['play', 'playing', 'timeupdate', 'loadedmetadata', 'durationchange', 'seeked']) {
    window.addEventListener(
      evName,
      (ev) => {
        const t = ev && ev.target;
        if (t && typeof HTMLMediaElement !== 'undefined' && t instanceof HTMLMediaElement) {
          attachMediaElement(t);
          if ((evName === 'playing' || (evName === 'timeupdate' && !t.paused)) && activeMedia !== t) {
            const tag = (t.tagName || '').toUpperCase();
            if (tag === 'AUDIO' || !(nativeGetMuted.call(t) && t.loop)) {
              activeMedia = t;
              playbackSessionStarted = true;
              applySettingsToElement(t);
              broadcastMediaState(evName === 'playing');
            }
          }
        }
      },
      true
    );
  }

  // Легкий видимый пульс (1 раз в секунду ТОЛЬКО когда окно открыто), гарантирующий живой таймлайн после возврата из долгого сна в трее
  setInterval(() => {
    if (windowHidden) return;
    reconcileActiveMedia(false);
    if (activeMedia && !activeMedia.paused && !activeMedia.ended) {
      broadcastMediaState(false);
    }
  }, 1000);

  window.addEventListener('__vkm_exec_cmd', (event) => {
    const cmd = event.detail || {};
    if (cmd.type === 'track-hint') {
      const h = cmd.hint || {};
      const now = performance.now();
      playbackSessionStarted = true;
      isVkMixActive = false;
      optimisticSeekUntil = 0;
      pendingClickHint = {
        title: h.title || '',
        artist: h.artist || '',
        cover: sanitizeArtworkUrl(h.cover || ''),
        audioId: h.audioId || '',
        duration: Number(h.duration) || 0,
        clickedAt: now,
        updatedAt: now
      };
      markBufferingStart(true);
      broadcastMediaState(true);
      return;
    }
    if (cmd.type === 'shuffle-sync-state') {
      nativeVkShuffleSynced = !!cmd.synced;
      return;
    }
    if (cmd.type === 'visibility') {
      windowHidden = !!cmd.hidden;
      if (!windowHidden) {
        hookLog('INFO', 'TRAY_WAKE', 'Media hook resumed from background tray mode');
        reconcileActiveMedia(true);
      }
      return;
    }
    execCommand(cmd);
  });
})();
