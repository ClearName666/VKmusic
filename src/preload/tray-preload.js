/**
 * Безопасный минималистичный мост для кастомного всплывающего меню системного трея.
 */
const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('trayAPI', {
  getState: () => ipcRenderer.invoke('tray-get-state'),
  act: (action, value) => ipcRenderer.send('tray-menu-action', { action, value }),
  onStateUpdate: (cb) => {
    ipcRenderer.on('tray-state-push', (_e, state) => cb(state));
  }
});
