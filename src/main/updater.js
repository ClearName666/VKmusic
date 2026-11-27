/**
 * Модуль автоматической проверки и установки обновлений с GitHub Releases (ClearName666/VKmusic).
 *  - Автоматически проверяет наличие новой версии при запуске приложения (и вручную из настроек)
 *  - Скачивает свежий установщик VK-Music-Setup-*.exe с прогресс-баром прямо в интерфейсе плеера
 *  - Проверяет целостность PE-заголовка (MZ), сохраняет сессию ВК, тихо обновляет программу и перезапускает ее!
 */
const { app, net, shell } = require('electron');
const path = require('path');
const fs = require('fs');
const { spawn } = require('child_process');

const GITHUB_OWNER = 'ClearName666';
const GITHUB_REPO = 'VKmusic';
const LATEST_RELEASE_API = `https://api.github.com/repos/${GITHUB_OWNER}/${GITHUB_REPO}/releases/latest`;
const RELEASES_PAGE_URL = `https://github.com/${GITHUB_OWNER}/${GITHUB_REPO}/releases/latest`;

function normalizeVersion(raw) {
  return String(raw || '')
    .trim()
    .replace(/^[vV]+/, '')
    .split('-')[0];
}

function compareSemver(a, b) {
  const pa = normalizeVersion(a).split('.').map((n) => parseInt(n, 10) || 0);
  const pb = normalizeVersion(b).split('.').map((n) => parseInt(n, 10) || 0);
  const len = Math.max(pa.length, pb.length, 3);
  for (let i = 0; i < len; i++) {
    const va = pa[i] || 0;
    const vb = pb[i] || 0;
    if (va > vb) return 1;
    if (va < vb) return -1;
  }
  return 0;
}

function summarizeReleaseNotes(body) {
  if (!body || typeof body !== 'string') {
    return 'Улучшена производительность, стабильность и функциональность плеера.';
  }
  const lines = body
    .split(/\r?\n/)
    .map((l) => l.replace(/^#+\s*/, '').replace(/^[-*]\s*/, '• ').trim())
    .filter((l) => l && !l.startsWith('![') && !l.startsWith('[!') && !l.startsWith('<'));
  const summary = lines.slice(0, 3).join(' ');
  return summary.length > 180 ? summary.slice(0, 177) + '...' : summary || 'Доступна свежая сборка VK Музыки.';
}

class AppUpdater {
  constructor({ getMainWindow, getUserDataDir, getInstallDir, onReadyToQuitForUpdate }) {
    this.getMainWindow = getMainWindow;
    this.getUserDataDir = getUserDataDir;
    this.getInstallDir = getInstallDir;
    this.onReadyToQuitForUpdate = onReadyToQuitForUpdate;
    this.latestUpdate = null;
    this.isDownloading = false;
    this.checking = false;
  }

  sendStatus(payload) {
    const win = this.getMainWindow && this.getMainWindow();
    if (win && !win.isDestroyed()) {
      win.webContents.send('vkm:update-state', payload);
    }
  }

  async checkForUpdates({ manual = false } = {}) {
    if (this.checking || this.isDownloading) return this.latestUpdate;
    this.checking = true;

    const currentVersion = app.getVersion() || '1.0.0';
    if (manual) {
      this.sendStatus({ status: 'checking', currentVersion });
    }

    try {
      const resp = await net.fetch(LATEST_RELEASE_API, {
        headers: {
          Accept: 'application/vnd.github+json',
          'User-Agent': `VK-Music-Desktop/${currentVersion}`,
          'Cache-Control': 'no-cache'
        }
      });

      if (resp.status === 404) {
        if (manual) {
          this.sendStatus({ status: 'up-to-date', currentVersion });
        }
        return null;
      }

      if (!resp.ok) {
        throw new Error(`GitHub API HTTP ${resp.status}`);
      }

      const release = await resp.json();
      const latestVersion = normalizeVersion(release.tag_name || release.name || '');
      if (!latestVersion) {
        if (manual) this.sendStatus({ status: 'up-to-date', currentVersion });
        return null;
      }

      if (compareSemver(latestVersion, currentVersion) <= 0) {
        this.latestUpdate = null;
        if (manual) {
          this.sendStatus({ status: 'up-to-date', currentVersion, latestVersion });
        }
        return null;
      }

      const assets = Array.isArray(release.assets) ? release.assets : [];
      const setupAsset =
        assets.find((a) => a && typeof a.name === 'string' && /setup.*\.exe$/i.test(a.name)) ||
        assets.find((a) => a && typeof a.name === 'string' && /\.exe$/i.test(a.name));

      this.latestUpdate = {
        currentVersion,
        latestVersion,
        title: release.name || `VK Музыка v${latestVersion}`,
        notes: summarizeReleaseNotes(release.body),
        htmlUrl: release.html_url || RELEASES_PAGE_URL,
        downloadUrl: setupAsset ? setupAsset.browser_download_url : null,
        assetName: setupAsset ? setupAsset.name : `VK-Music-Setup-${latestVersion}.exe`,
        assetSize: setupAsset ? Number(setupAsset.size) || 0 : 0
      };

      this.sendStatus({
        status: 'available',
        ...this.latestUpdate
      });

      return this.latestUpdate;
    } catch (err) {
      if (manual) {
        this.sendStatus({
          status: 'error',
          currentVersion,
          message: 'Не удалось связаться с GitHub для проверки обновлений.'
        });
      }
      return null;
    } finally {
      this.checking = false;
    }
  }

  async downloadAndInstall() {
    if (this.isDownloading) return;
    if (!this.latestUpdate) {
      await this.checkForUpdates({ manual: true });
      if (!this.latestUpdate) return;
    }

    if (!this.latestUpdate.downloadUrl) {
      shell.openExternal(this.latestUpdate.htmlUrl || RELEASES_PAGE_URL);
      return;
    }

    this.isDownloading = true;
    const { latestVersion, downloadUrl, assetName, assetSize } = this.latestUpdate;

    try {
      this.sendStatus({ status: 'downloading', percent: 1, latestVersion });

      const updatesDir = path.join(this.getUserDataDir(), 'updates');
      fs.mkdirSync(updatesDir, { recursive: true });
      const safeName = path.basename(assetName).replace(/[^a-zA-Z0-9._-]/g, '_');
      const targetExe = path.join(updatesDir, safeName);
      const partFile = `${targetExe}.part`;

      try { fs.rmSync(partFile, { force: true }); } catch (_) {}

      const resp = await net.fetch(downloadUrl, {
        headers: {
          'User-Agent': `VK-Music-Desktop/${app.getVersion()}`
        }
      });

      if (!resp.ok || !resp.body) {
        throw new Error(`Ошибка загрузки HTTP ${resp.status}`);
      }

      const totalBytes = Number(resp.headers.get('content-length')) || assetSize || 0;
      let receivedBytes = 0;
      let lastEmitMs = 0;

      const fileStream = fs.createWriteStream(partFile);
      const reader = resp.body.getReader();

      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        if (value && value.byteLength > 0) {
          const buf = Buffer.from(value);
          if (!fileStream.write(buf)) {
            await new Promise((r) => fileStream.once('drain', r));
          }
          receivedBytes += buf.length;
          const now = Date.now();
          if (totalBytes > 0 && now - lastEmitMs > 100) {
            lastEmitMs = now;
            const pct = Math.min(99, Math.max(1, Math.round((receivedBytes / totalBytes) * 100)));
            this.sendStatus({ status: 'downloading', percent: pct, latestVersion });
          }
        }
      }

      await new Promise((resolve, reject) => {
        fileStream.end((err) => (err ? reject(err) : resolve()));
      });

      // Проверка целостности скачанного Windows PE-файла (заголовок MZ и размер)
      const stat = fs.statSync(partFile);
      if (stat.size < 256 * 1024) {
        throw new Error('Скачанный файл обновления поврежден (слишком малый размер).');
      }
      const fd = fs.openSync(partFile, 'r');
      const magic = Buffer.alloc(2);
      fs.readSync(fd, magic, 0, 2, 0);
      fs.closeSync(fd);
      if (magic[0] !== 0x4d || magic[1] !== 0x5a) {
        throw new Error('Скачанный файл не является корректным установщиком Windows (.exe).');
      }

      try { fs.rmSync(targetExe, { force: true }); } catch (_) {}
      fs.renameSync(partFile, targetExe);

      this.sendStatus({ status: 'installing', percent: 100, latestVersion });

      const installDir = this.getInstallDir();
      const args = [
        '--silent-update',
        '--relaunch',
        `--wait-pid=${process.pid}`
      ];
      if (installDir) {
        args.push(`--install-dir=${installDir}`);
      }

      if (this.onReadyToQuitForUpdate) {
        await this.onReadyToQuitForUpdate();
      }

      const child = spawn(targetExe, args, {
        detached: true,
        stdio: 'ignore',
        windowsHide: false
      });
      child.unref();

      setTimeout(() => {
        app.exit(0);
      }, 250);
    } catch (err) {
      this.isDownloading = false;
      this.sendStatus({
        status: 'error',
        currentVersion: app.getVersion(),
        latestVersion,
        message: err && err.message ? err.message : 'Ошибка скачивания обновления.'
      });
    }
  }
}

module.exports = {
  AppUpdater,
  compareSemver,
  normalizeVersion,
  GITHUB_OWNER,
  GITHUB_REPO,
  RELEASES_PAGE_URL
};
