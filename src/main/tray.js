/**
 * Стильное кастомное меню системного трея Windows (вместо сырого системного меню Windows с эмодзи).
 * Открывается по ПКМ как легкая безрамочная карточка с обложкой трека, кнопками плеера, громкостью и настройками,
 * и полностью уничтожается (destroy -> 0 МБ ОЗУ, 0 процессов) сразу после закрытия меню!
 */
const { Tray, BrowserWindow, screen, nativeImage } = require('electron');
const path = require('path');

function buildTrayPopupHtml() {
  return `<!DOCTYPE html>
<html lang="ru">
<head>
<meta charset="UTF-8">
<style>
  * { box-sizing: border-box; margin: 0; padding: 0; user-select: none; }
  html, body {
    width: 100%; height: 100%; overflow: hidden;
    background: #0a0a0f; color: #f4f4f6;
    font-family: 'Segoe UI Variable Display', 'Segoe UI', system-ui, sans-serif;
  }
  .card {
    width: 100%; height: 100%;
    border: 1px solid rgba(255, 255, 255, 0.13);
    border-radius: 12px;
    padding: 13px 13px 16px 13px;
    display: flex; flex-direction: column; justify-content: space-between; gap: 9px;
    position: relative; overflow: hidden;
    background: #0a0a0f;
  }
  .glow {
    position: absolute; inset: 0; pointer-events: none; opacity: 0.24;
    background: radial-gradient(circle at 20% 15%, var(--g1, #6e41ff) 0%, transparent 65%),
                radial-gradient(circle at 85% 30%, var(--g2, #ff3291) 0%, transparent 65%);
  }
  .card > *:not(.glow) { position: relative; z-index: 1; }
  .track {
    display: flex; align-items: center; gap: 10px;
    background: rgba(255, 255, 255, 0.045);
    border: 1px solid rgba(255, 255, 255, 0.07);
    border-radius: 10px; padding: 8px 10px;
  }
  .cov {
    width: 42px; height: 42px; border-radius: 8px;
    background: #16161f; overflow: hidden; flex-shrink: 0;
    display: flex; align-items: center; justify-content: center;
  }
  .cov img { width: 100%; height: 100%; object-fit: cover; }
  .cov svg { width: 20px; height: 20px; fill: #6e6e7a; }
  .meta { min-width: 0; flex: 1; }
  .tit { font-size: 13px; font-weight: 600; color: #fff; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .art { font-size: 11.5px; color: #8e8e9c; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; margin-top: 1px; }

  .controls {
    display: flex; align-items: center; justify-content: center; gap: 10px; padding: 2px 0;
  }
  .cbtn {
    width: 34px; height: 34px; border: none; border-radius: 9px;
    background: rgba(255, 255, 255, 0.05); color: #d4d4de;
    display: flex; align-items: center; justify-content: center; cursor: pointer;
  }
  .cbtn:hover { background: rgba(255, 255, 255, 0.12); color: #fff; }
  .cbtn svg { width: 17px; height: 17px; fill: currentColor; }
  .play {
    width: 40px; height: 40px; border-radius: 50%;
    background: #ffffff; color: #000000; border: none;
    display: flex; align-items: center; justify-content: center; cursor: pointer;
  }
  .play:hover { background: #e4e4eb; }
  .play svg { width: 19px; height: 19px; fill: currentColor; }

  .vol-row {
    display: flex; align-items: center; gap: 8px;
    padding: 4px 6px; background: rgba(255, 255, 255, 0.03); border-radius: 8px;
  }
  .vol-row svg { width: 15px; height: 15px; fill: #8e8e9c; flex-shrink: 0; }
  .vol-row input {
    flex: 1; -webkit-appearance: none; appearance: none; height: 4px;
    background: rgba(255, 255, 255, 0.18); border-radius: 99px; outline: none; cursor: pointer;
  }
  .vol-row input::-webkit-slider-thumb {
    -webkit-appearance: none; width: 12px; height: 12px; border-radius: 50%; background: #fff;
  }
  .vpct { font-size: 11px; color: #9898a6; min-width: 30px; text-align: right; font-variant-numeric: tabular-nums; }

  .sep { height: 1px; background: rgba(255, 255, 255, 0.08); margin: 1px 0; }
  .list { display: flex; flex-direction: column; gap: 2px; }
  .item {
    width: 100%; height: 33px; padding: 0 10px;
    border: none; border-radius: 8px; background: transparent;
    color: #d4d4de; font-size: 12.5px; font-weight: 500;
    display: flex; align-items: center; justify-content: space-between; cursor: pointer;
  }
  .item-l { display: flex; align-items: center; gap: 9px; }
  .item svg { width: 15px; height: 15px; fill: #8e8e9c; }
  .item:hover { background: rgba(255, 255, 255, 0.08); color: #fff; }
  .item:hover svg { fill: #fff; }
  .pill { font-size: 10px; padding: 1px 6px; border-radius: 99px; background: rgba(255,255,255,0.12); color: #d4d4de; }
  .item.quit { color: #fda4af; }
  .item.quit svg { fill: #fb7185; }
  .item.quit:hover { background: rgba(225, 29, 72, 0.18); color: #fff; }
  .hidden { display: none !important; }
</style>
</head>
<body>
<div class="card">
  <div class="glow" id="glow"></div>
  <div class="track">
    <div class="cov">
      <img id="cov" class="hidden" alt="">
      <svg id="ph" viewBox="0 0 24 24"><path d="M12 3v10.55A4 4 0 1 0 14 17V7h4V3h-6z"/></svg>
    </div>
    <div class="meta">
      <div class="tit" id="tit">VK Музыка</div>
      <div class="art" id="art">Готов к воспроизведению</div>
    </div>
  </div>

  <div class="controls">
    <button class="cbtn" id="b-prev" title="Предыдущий"><svg viewBox="0 0 24 24"><path d="M6 6h2v12H6zm3.5 6 8.5 6V6z"/></svg></button>
    <button class="play" id="b-play" title="Воспроизвести / Пауза">
      <svg id="i-pl" viewBox="0 0 24 24"><path d="M8 5v14l11-7z"/></svg>
      <svg id="i-pa" class="hidden" viewBox="0 0 24 24"><path d="M6 19h4V5H6v14zm8-14v14h4V5h-4z"/></svg>
    </button>
    <button class="cbtn" id="b-next" title="Следующий"><svg viewBox="0 0 24 24"><path d="m6 18 8.5-6L6 6v12zM16 6v12h2V6h-2z"/></svg></button>
    <button class="cbtn" id="b-like" title="В Мою музыку">
      <svg viewBox="0 0 24 24"><path d="M12 21.35l-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z"/></svg>
    </button>
  </div>

  <div class="vol-row">
    <svg viewBox="0 0 24 24"><path d="M3 9v6h4l5 5V4L7 9H3zm13.5 3A4.5 4.5 0 0 0 14 7.97v8.05c1.48-.73 2.5-2.25 2.5-4.02z"/></svg>
    <input type="range" id="vol" min="0" max="100" value="80">
    <span class="vpct" id="vpct">80%</span>
  </div>

  <div class="sep"></div>

  <div class="list">
    <button class="item" id="m-win">
      <span class="item-l"><svg viewBox="0 0 24 24"><path d="M19 4H5a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V6a2 2 0 0 0-2-2zm0 14H5V8h14v10z"/></svg><span id="m-win-t">Открыть окно плеера</span></span>
    </button>
    <button class="item" id="m-mini">
      <span class="item-l"><svg viewBox="0 0 24 24"><path d="M19 11h-8v6h8v-6zm4 8V4.98C23 3.88 22.1 3 21 3H3c-1.1 0-2 .88-2 1.98V19c0 1.1.9 2 2 2h18c1.1 0 2-.9 2-2zm-2 .02H3V4.97h18v14.05z"/></svg><span>Мини-плеер поверх окон</span></span>
      <span class="pill" id="p-mini">Выкл</span>
    </button>
    <button class="item" id="m-fx">
      <span class="item-l"><svg viewBox="0 0 24 24"><path d="M12 3a9 9 0 1 0 9 9c0-.46-.04-.92-.1-1.36a5.389 5.389 0 0 1-4.4 2.26 5.403 5.403 0 0 1-3.14-9.8c-.44-.06-.9-.1-1.36-.1z"/></svg><span>Анимации и градиенты</span></span>
      <span class="pill" id="p-fx">Вкл</span>
    </button>
    <div class="sep"></div>
    <button class="item quit" id="m-quit">
      <span class="item-l"><svg viewBox="0 0 24 24"><path d="M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"/></svg><span>Выйти из VK Музыки</span></span>
    </button>
  </div>
</div>
<script>
  const $ = (id) => document.getElementById(id);
  function render(s) {
    if (!s) return;
    $('tit').textContent = s.title || 'VK Музыка';
    $('art').textContent = s.artist || 'Готов к воспроизведению';
    if (s.cover && $('cov').dataset.url !== s.cover) {
      $('cov').dataset.url = s.cover;
      const pre = new Image();
      const targetCover = s.cover;
      pre.onload = () => {
        if ($('cov').dataset.url === targetCover) {
          $('cov').src = targetCover;
          $('cov').classList.remove('hidden');
          $('ph').classList.add('hidden');
        }
      };
      pre.src = targetCover;
    }
    $('i-pl').classList.toggle('hidden', !!s.isPlaying);
    $('i-pa').classList.toggle('hidden', !s.isPlaying);
    $('b-like').style.color = s.isLiked ? '#f43f5e' : '#d4d4de';
    if (typeof s.volume === 'number') {
      const pct = Math.round(s.volume * 100);
      $('vol').value = pct;
      $('vpct').textContent = pct + '%';
    }
    $('m-win-t').textContent = s.windowVisible ? 'Свернуть окно в трей' : 'Открыть окно плеера';
    $('p-mini').textContent = s.isMiniMode ? 'Вкл' : 'Выкл';
    $('p-fx').textContent = s.fxEnabled !== false ? 'Вкл' : 'Выкл';
    if (Array.isArray(s.palette) && s.palette.length >= 2) {
      document.documentElement.style.setProperty('--g1', 'rgb(' + s.palette[0].join(',') + ')');
      document.documentElement.style.setProperty('--g2', 'rgb(' + s.palette[1].join(',') + ')');
    }
  }
  window.trayAPI.getState().then(render);
  window.trayAPI.onStateUpdate(render);

  $('b-prev').onclick = () => window.trayAPI.act('prev');
  $('b-play').onclick = () => window.trayAPI.act('toggle-play');
  $('b-next').onclick = () => window.trayAPI.act('next');
  $('b-like').onclick = () => window.trayAPI.act('toggle-like');
  $('vol').oninput = (e) => {
    const v = Number(e.target.value);
    $('vpct').textContent = v + '%';
    window.trayAPI.act('set-volume', v / 100);
  };
  $('m-win').onclick = () => window.trayAPI.act('toggle-window');
  $('m-mini').onclick = () => window.trayAPI.act('toggle-mini');
  $('m-fx').onclick = () => window.trayAPI.act('toggle-fx');
  $('m-quit').onclick = () => window.trayAPI.act('quit');
  window.addEventListener('keydown', (e) => { if (e.key === 'Escape') window.trayAPI.act('close-menu'); });
</script>
</body>
</html>`;
}

class AppTray {
  constructor(handlers) {
    this.handlers = handlers;
    this.tray = null;
    this.popupWin = null;
    this.state = {
      title: 'VK Музыка',
      artist: 'Готов к воспроизведению',
      cover: '',
      isPlaying: false,
      isLiked: false,
      volume: 0.8,
      isMiniMode: false,
      windowVisible: true,
      fxEnabled: true,
      palette: null
    };
    this.lastTooltip = '';
    this.init();
  }

  init() {
    const trayIconPath = path.join(__dirname, '..', '..', 'assets', 'tray.png');
    const image = nativeImage.createFromPath(trayIconPath);
    this.tray = new Tray(image);
    this.tray.setToolTip('VK Музыка');

    // ЛКМ — мгновенное открытие/скрытие окна плеера
    this.tray.on('click', () => {
      this.closePopup();
      this.handlers.onToggleWindow();
    });

    // ПКМ — стильное кастомное всплывающее меню вместо сырого системного меню Windows
    this.tray.on('right-click', () => {
      this.showCustomPopup();
    });
  }

  updateState(partial) {
    if (!partial) return;
    this.state = { ...this.state, ...partial };

    const hasTrack =
      this.state.title &&
      this.state.title !== 'VK Музыка' &&
      this.state.title !== 'VK Музыка готова';
    const tip = hasTrack
      ? `${this.state.artist ? this.state.artist + ' — ' : ''}${this.state.title}`
      : 'VK Музыка';

    if (tip !== this.lastTooltip && this.tray && !this.tray.isDestroyed()) {
      this.lastTooltip = tip;
      this.tray.setToolTip(tip);
    }

    if (this.popupWin && !this.popupWin.isDestroyed()) {
      this.popupWin.webContents.send('tray-state-push', this.state);
    }
  }

  showCustomPopup() {
    if (this.popupWin && !this.popupWin.isDestroyed()) {
      this.closePopup();
      return;
    }

    const cursor = screen.getCursorScreenPoint();
    const display = screen.getDisplayNearestPoint(cursor);
    const wa = display.workArea;
    const width = 288;
    const height = 344;

    const x = Math.max(wa.x + 8, Math.min(cursor.x - Math.round(width / 2), wa.x + wa.width - width - 8));
    const y = Math.max(wa.y + 8, Math.min(cursor.y - height - 8, wa.y + wa.height - height - 8));

    this.state.windowVisible = this.handlers.isMainWindowVisible ? this.handlers.isMainWindowVisible() : false;

    this.popupWin = new BrowserWindow({
      x,
      y,
      width,
      height,
      frame: false,
      resizable: false,
      movable: false,
      minimizable: false,
      maximizable: false,
      fullscreenable: false,
      skipTaskbar: true,
      alwaysOnTop: true,
      roundedCorners: true,
      hasShadow: true,
      backgroundColor: '#0a0a0f',
      show: false,
      webPreferences: {
        preload: path.join(__dirname, '..', 'preload', 'tray-preload.js'),
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
        spellcheck: false,
        webgl: false
      }
    });

    const encodedHtml = 'data:text/html;charset=utf-8,' + encodeURIComponent(buildTrayPopupHtml());
    this.popupWin.loadURL(encodedHtml);

    this.popupWin.once('ready-to-show', () => {
      if (this.popupWin && !this.popupWin.isDestroyed()) {
        this.popupWin.show();
        this.popupWin.focus();
      }
    });

    this.popupWin.on('blur', () => {
      this.closePopup();
    });
  }

  closePopup() {
    if (this.popupWin && !this.popupWin.isDestroyed()) {
      try {
        this.popupWin.destroy();
      } catch (_) {}
    }
    this.popupWin = null;
  }

  destroy() {
    this.closePopup();
    if (this.tray && !this.tray.isDestroyed()) {
      this.tray.destroy();
    }
  }
}

module.exports = { AppTray };
