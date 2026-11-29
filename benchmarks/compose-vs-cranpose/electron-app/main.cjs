const { app, BrowserWindow } = require('electron');

let window;

function windowTitle(page) {
  if (process.env.PERF_TITLE) {
    return process.env.PERF_TITLE;
  }
  const fromPage = page.searchParams.get('title');
  if (fromPage) {
    return fromPage;
  }
  const scenario = page.searchParams.get('scenario');
  const layout = scenario === 'wall' ? 'Still wall' : scenario === 'patchwork' ? 'Patchwork' : 'Gauntlet';
  const tier = page.searchParams.get('tier') || '5';
  return `Electron · ${layout} · tier ${tier}`;
}

app.whenReady().then(async () => {
  const page = new URL(app.commandLine.getSwitchValue('page'));
  if (page.protocol !== 'http:' || page.hostname !== '127.0.0.1') {
    throw new Error('The benchmark page must use the local HTTP server');
  }
  window = new BrowserWindow({
    title: windowTitle(page),
    width: 1280,
    height: 820,
    useContentSize: true,
    resizable: false,
    // On Linux the window has no menu bar above the page, as on a Mac.
    autoHideMenuBar: true,
    webPreferences: { sandbox: true }
  });
  window.on('page-title-updated', (event) => event.preventDefault());
  await window.loadURL(page.href);
});

app.on('window-all-closed', () => app.quit());
