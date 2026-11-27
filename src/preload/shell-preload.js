/**
 * Безопасный мост между оболочкой плеера (index.html) и главным процессом Electron.
 */
const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('electronAPI', {
  getInitConfig: () => ipcRenderer.invoke('get-preload-paths'),
  checkAuth: () => ipcRenderer.invoke('check-auth'),
  setKnownUid: (uid) => ipcRenderer.send('set-known-uid', uid),
  windowControl: (action) => ipcRenderer.send('window-control', action),
  syncTray: (state) => ipcRenderer.send('tray-sync-track', state),
  logoutVk: () => ipcRenderer.invoke('logout-vk'),
  createDesktopShortcut: () => ipcRenderer.invoke('create-desktop-shortcut'),

  onWindowState: (cb) => {
    ipcRenderer.on('window-state', (_e, data) => cb(data));
  },
  onNavModeChanged: (cb) => {
    ipcRenderer.on('nav-mode-changed', (_e, data) => cb(data));
  },
  onGlobalPlayerCmd: (cb) => {
    ipcRenderer.on('global-player-cmd', (_e, cmd) => cb(cmd));
  }
});
