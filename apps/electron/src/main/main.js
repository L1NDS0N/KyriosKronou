// main.js - Electron Main Process (with System Tray + Autostart + Audit Logging + Service Mode)
const { app, BrowserWindow, ipcMain, dialog, Tray, Menu, nativeImage, Notification, shell } = require('electron');
const path = require('path');
const fs = require('fs');
const { execSync } = require('child_process');
const CronParser = require('./cronParser');
const Logger = require('./logger');
const ConfigManager = require('./configManager');
const TaskManager = require('./taskManager');
const ServiceManager = require('./serviceManager');
const NssmInstaller = require('./nssmInstaller');
const WrapperGenerator = require('./wrapperGenerator');
const ApiServer = require('./apiServer');
const BackupManager = require('./backupManager');
const SyncManager = require('./sync/syncManager');
const RetentionManager = require('./retentionManager');
const SyncNetwork = require('./syncthing/network');
const UpdateManager = require('./updateManager');
const KyrionService = require('./kyrionService');
const paths = require('./paths');
const { SchedulerCore, ROLE_GUI, readOwner } = require('./schedulerCore');
const WebPermissions = require('./webPermissions');
const WebAuth = require('./webAuth');
const trayI18n = require('./trayI18n');
const linkPolicy = require('./linkPolicy');
const RunRegistry = require('./runRegistry');

// ─── Single instance ───
// Only one GUI process may exist. A second launch (double-clicked icon, tray
// relaunch, autostart racing a manual start) must surface the existing window
// instead of starting a second scheduler.
const gotSingleInstanceLock = app.requestSingleInstanceLock();
if (!gotSingleInstanceLock) {
  app.quit();
  process.exit(0);
}

const SERVICE_NAME = KyrionService.SERVICE_NAME;

// Must match the NSIS shortcut's AppUserModelID, or Windows treats the running
// window as a different application and falls back to Electron's icon.
const APP_USER_MODEL_ID = 'com.kyrioschronos.app';
if (process.platform === 'win32') app.setAppUserModelId(APP_USER_MODEL_ID);
// Passed by the Windows startup entry when "start minimized" is on.
const MINIMIZED_FLAG = '--minimized';
const startedMinimized = process.argv.includes(MINIMIZED_FLAG);

let mainWindow;
let tray = null;
let cronParser, logger, config, taskManager, serviceManager, nssmInstaller;
let kyrionService;
let scheduler;
let runs;
let wrapperGenerator;
let apiServer;
let webPermissions;
let backupManager;
let syncManager;
let retentionManager;
let syncNetwork;
let syncNetworkActor = null;
let desktopWebAuth = null;
let updateManager = null;
let isQuitting = false;

// ─── Push Notifications ───
function sendNotification(title, body, type) {
  try {
    if (!config || !config.getSetting('Notifications', true)) return;
    if (!Notification.isSupported()) return;

    // Try push-128.png, fallback to push-64.png, then tray-32.png
    const assetDir = path.join(__dirname, '..', 'renderer', 'assets');
    let iconPath = path.join(assetDir, 'push-128.png');
    if (!fs.existsSync(iconPath)) iconPath = path.join(assetDir, 'push-64.png');
    if (!fs.existsSync(iconPath)) iconPath = path.join(assetDir, 'tray-32.png');
    if (!fs.existsSync(iconPath)) iconPath = path.join(__dirname, '..', 'build-resources', 'icon.ico');
    const notif = new Notification({
      title,
      body,
      silent: false,
      icon: fs.existsSync(iconPath) ? iconPath : undefined
    });
    notif.on('click', () => {
      if (mainWindow) { mainWindow.show(); mainWindow.focus(); }
    });
    notif.show();
  } catch (e) { /* notifications are best-effort */ }
}

function sendTaskNotification(task, result) {
  const success = result && result.success !== false;
  const title = success ? '\u2705 Task Completed' : '\u274c Task Failed';
  const body = `${task.Name}\n${success ? 'Executed successfully' : 'Failed: ' + (result.error || 'Unknown error')}${result.duration ? '\nDuration: ' + result.duration : ''}`;
  sendNotification(title, body, success ? 'success' : 'error');
}

function sendServiceNotification(action, serviceName, success, message) {
  const icon = success ? '\u2705' : '\u274c';
  const title = `${icon} Service ${action}`;
  sendNotification(title, `${serviceName}\n${message || (success ? 'Operation completed' : 'Operation failed')}`, success ? 'success' : 'error');
}

/**
 * Register (or clear) the Windows startup entry.
 * Windows has no "start minimized" flag of its own, so the preference is
 * carried as a launch argument that createWindow() reads back.
 */
function applyLoginItem() {
  const openAtLogin = config.getSetting('StartWithWindows', false);
  const minimized = config.getSetting('StartMinimized', false);
  app.setLoginItemSettings({
    openAtLogin,
    path: app.getPath('exe'),
    args: minimized ? [MINIMIZED_FLAG] : [],
  });
}

/**
 * The application icon, as a file path.
 *
 * Without this the window - and therefore the taskbar button - fell back to
 * Electron's own logo, even though the packaged .exe carried the right icon.
 * The exe icon and the window icon are two different things on Windows.
 */
function appIconPath() {
  const candidates = [
    path.join(__dirname, '..', '..', 'build-resources', 'icon.ico'),
    path.join(process.resourcesPath || '', 'app.asar', 'build-resources', 'icon.ico'),
    path.join(process.resourcesPath || '', 'app', 'build-resources', 'icon.ico'),
    path.join(path.dirname(process.execPath), 'icon.ico'),
  ];
  for (const candidate of candidates) {
    try { if (fs.existsSync(candidate)) return candidate; } catch (e) {}
  }
  return null;
}

function createWindow() {
  const iconPath = appIconPath();
  mainWindow = new BrowserWindow({
    width: 1200,
    height: 800,
    minWidth: 900,
    minHeight: 600,
    frame: false,
    backgroundColor: '#050508',
    show: false,
    ...(iconPath ? { icon: iconPath } : {}),
    webPreferences: {
      nodeIntegration: false,
      contextIsolation: true,
      preload: path.join(__dirname, 'preload.js')
    }
  });

  mainWindow.loadFile(path.join(__dirname, '..', 'renderer', 'index.html'));

  // Link clicado vai para o navegador do sistema, nunca para uma janela dentro
  // do app. Sem isto, uma página de terceiros abre com o preload em cima e
  // recebe window.api inteira - mudar configuração, parar o servidor web, abrir
  // diálogo de arquivo. A política fica aqui, no main, e não em cada âncora:
  // o app monta links em runtime (a descrição de uma tarefa aceita http,
  // https e mailto digitados pela pessoa) e corrigir um por um deixaria
  // exatamente esses de fora.
  linkPolicy.aplicarEm(mainWindow.webContents, {
    paginaDoApp: `file://${path.join(__dirname, '..', 'renderer', 'index.html').replace(/\\/g, '/')}`,
    avisar: (reason) => {
      if (logger) logger.warn?.(`Link recusado (${reason}); nada foi aberto.`);
    },
  });

  mainWindow.once('ready-to-show', () => {
    // Launched by the Windows startup entry with --minimized: go straight to
    // the tray instead of flashing a window the user did not ask for.
    if (startedMinimized) return;
    mainWindow.show();
    // A conferência espera a janela existir para poder empurrar o aviso no
    // rodapé; o updateManager já tem a lista de janelas e a recebe aqui.
    if (updateManager) updateManager.check();
  });

  // Close → minimize to tray if setting enabled
  mainWindow.on('close', (e) => {
    const closeToTray = config ? config.getSetting('CloseToTray', true) : true;
    if (closeToTray && !isQuitting) {
      e.preventDefault();
      mainWindow.hide();
      return;
    }
    if (scheduler) scheduler.stop();
    if (logger) logger.flush();
  });

    mainWindow.on('closed', () => { mainWindow = null; });
}

// ============================================================================
// Menu da bandeja
// ============================================================================
//
// O menu é montado aqui e não no renderer porque ele precisa funcionar com a
// janela escondida - que é justamente o estado em que a bandeja é usada.
//
// Duas decisões que vieram de medir o app, não de ler o código:
//
//  - "Run due tasks" abre um submenu com as tarefas vencidas, nome por nome. Um
//    item único que roda tudo é irreversível: a pessoa clica sem saber o quê.
//    O item que roda todas continua lá, abaixo de um separador.
//  - O menu mostra o que está rodando agora. Fechar a janela é a forma comum de
//    disparar um backup de vinte minutos e depois perguntar onde ele foi parar.
//
// Os rótulos vêm do mesmo dicionário da janela (trayI18n carrega o i18n.js do
// renderer), porque antes este menu era o único lugar da interface inteiramente
// em inglês dentro de um app em português.

function showWindow(page) {
  if (!mainWindow) {
    createWindow();
  } else {
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  }
  if (page && mainWindow && mainWindow.webContents) {
    mainWindow.webContents.send('navigate-to', page);
  }
}

function notifyTray(title, body) {
  try {
    new Notification({ title, body }).show();
  } catch (e) { /* notificação é cortesia, não garantia */ }
}

function refreshTrayMenu() {
  if (tray) tray.setContextMenu(buildTrayMenu());
}

// Um submenu com até N itens e o resto resumido. Um menu de 40 perfis não é um
// menu, é uma lista rolável que ninguém usa.
function listaLimitada(itens, vazio, limite = 8) {
  if (itens.length === 0) return [{ label: vazio, enabled: false }];
  const visiveis = itens.slice(0, limite);
  const resto = itens.slice(limite);
  if (resto.length) visiveis.push({ type: 'separator' }, { label: `+${resto.length}`, enabled: false });
  return visiveis;
}

function buildTrayMenu() {
  const t = (chave, params) => trayI18n.t(chave, params);

  const agora = [];
  try {
    if (runs && typeof runs.active === 'function') {
      for (const run of runs.active()) {
        agora.push({
          label: `${trayI18n.t('tray.runningNow')}: ${run.name || run.targetId || run.Id || ''}`,
          enabled: false,
        });
      }
    }
  } catch (e) { /* registro pode não existir ainda */ }

  const vencidas = taskManager ? taskManager.getDueTasks() : [];
  const perfisBackup = backupManager ? backupManager.getAllProfiles() : [];
  const perfisRetencao = retentionManager ? retentionManager.getAllProfiles() : [];

  return Menu.buildFromTemplate([
    { label: t('tray.show'), click: () => showWindow() },
    { type: 'separator' },

    ...(agora.length ? [{ label: t('tray.runningNow'), submenu: agora }, { type: 'separator' }] : []),

    {
      label: t('tray.runDue'),
      submenu: [
        ...listaLimitada(
          vencidas.map((task) => ({
            label: task.Name || task.Id,
            click: async () => {
              const result = await taskManager.executeTask(task);
              if (logger && logger.auditTaskExecuted) logger.auditTaskExecuted(task.Id, task.Name, result);
              sendTaskNotification(task, result);
              notifyTray(t('tray.title'), t('tray.notifyDone'));
              refreshTrayMenu();
            },
          })),
          t('tray.noDue')
        ),
        ...(vencidas.length ? [{ type: 'separator' }, { label: `${t('tray.runDue')} (${vencidas.length})`, click: () => { runDueTasksFromTray(); } }] : []),
      ],
    },
    { type: 'separator' },

    {
      label: t('tray.backups'),
      submenu: listaLimitada(
        perfisBackup.map((p) => ({
          label: p.Name || p.Id,
          click: () => {
            backupManager.executeBackup(p.Id)
              .then(() => { refreshTrayMenu(); })
              .catch((e) => notifyTray(t('tray.title'), e.message));
          },
        })),
        t('tray.noBackups')
      ),
    },
    {
      label: t('tray.retention'),
      submenu: listaLimitada(
        perfisRetencao.map((p) => ({
          label: p.Name || p.Id,
          click: () => {
            retentionManager.runProfile(p.Id)
              .then(() => { refreshTrayMenu(); })
              .catch((e) => notifyTray(t('tray.title'), e.message));
          },
        })),
        t('tray.noRetention')
      ),
    },
    { label: t('tray.syncNetwork'), click: () => showWindow('network') },
    { type: 'separator' },

    {
      label: t('tray.checkUpdates'),
      click: async () => {
        notifyTray(t('tray.title'), t('tray.checking'));
        const r = await updateManager.check();
        refreshTrayMenu();
        if (!r.ok) { notifyTray(t('tray.title'), r.reason === 'update.blockedDev' || r.reason === 'update.blockedPortable' ? t('tray.updateBlocked') : t('tray.updateFailed')); return; }
        if (r.status === 'available') notifyTray(t('tray.title'), t('tray.updateAvailable', { v: r.version }));
        else if (r.status === 'ready') notifyTray(t('tray.title'), t('tray.updateReady', { v: r.version }));
        else notifyTray(t('tray.title'), t('tray.upToDate'));
      },
    },
    { type: 'separator' },

    {
      label: t('tray.service'),
      submenu: [
        { label: t('tray.serviceHealth'), click: () => showWindow('services') },
        { label: t('tray.openLogs'), click: () => shell.openPath(paths.ensureDirs().logsDir) },
        { label: t('tray.openData'), click: () => shell.openPath(paths.ensureDirs().configDir) },
      ],
    },
    { label: t('tray.settings'), click: () => showWindow('settings') },
    { type: 'separator' },

    {
      label: t('tray.startWithWindows'), type: 'checkbox', checked: app.getLoginItemSettings().openAtLogin,
      click: (menuItem) => {
        if (config) {
          const old = config.getSetting('StartWithWindows', false);
          config.setSetting('StartWithWindows', menuItem.checked);
          config.save();
          applyLoginItem();
          if (logger) logger.auditSettingsChanged('StartWithWindows', old, menuItem.checked);
        }
      }
    },
    {
      label: t('tray.closeToTray'), type: 'checkbox', checked: config ? config.getSetting('CloseToTray', true) : true,
      click: (menuItem) => {
        if (config) {
          const old = config.getSetting('CloseToTray', true);
          config.setSetting('CloseToTray', menuItem.checked);
          config.save();
          if (logger) logger.auditSettingsChanged('CloseToTray', old, menuItem.checked);
        }
      }
    },
    { type: 'separator' },
    { label: t('tray.quit'), click: () => { isQuitting = true; app.quit(); } }
  ]);
}

function createTray() {
  // Load logo from assets for system tray
  let trayIcon;
  const trayPath = path.join(__dirname, '..', 'renderer', 'assets', 'tray-32.png');
  if (fs.existsSync(trayPath)) {
    trayIcon = nativeImage.createFromPath(trayPath).resize({ width: 16, height: 16 });
  } else {
    // Fallback: generate a 16x16 purple circle
    const size = 16;
    const buf = Buffer.alloc(size * size * 4);
    for (let y = 0; y < size; y++) {
      for (let x = 0; x < size; x++) {
        const i = (y * size + x) * 4;
        const cx = x - size / 2 + 0.5, cy = y - size / 2 + 0.5;
        const dist = Math.sqrt(cx * cx + cy * cy);
        const radius = size / 2 - 1;
        if (dist < radius - 0.5) {
          buf[i] = 130; buf[i + 1] = 90; buf[i + 2] = 200; buf[i + 3] = 255;
        } else if (dist < radius + 0.5) {
          const alpha = Math.max(0, Math.min(255, Math.round(255 * (radius + 0.5 - dist))));
          buf[i] = 130; buf[i + 1] = 90; buf[i + 2] = 200; buf[i + 3] = alpha;
        } else {
          buf[i] = 0; buf[i + 1] = 0; buf[i + 2] = 0; buf[i + 3] = 0;
        }
      }
    }
    trayIcon = nativeImage.createFromBuffer(buf, { width: size, height: size }).resize({ width: 16, height: 16 });
  }

  tray = new Tray(trayIcon);
  tray.setToolTip('Κύριος Χρόνος');
  // O idioma vem da config, e não do renderer: a bandeja aparece antes da
  // janela em boa parte dos casos (autostart minimizado), e sem ler a
  // preferência aqui o primeiro menu que a pessoa vê estaria em inglês.
  trayI18n.setLang(config ? config.getSetting('Language', 'en') : 'en');
  tray.setToolTip(trayI18n.t('tray.title'));

  tray.setContextMenu(buildTrayMenu());

  tray.on('double-click', () => {
    if (mainWindow) { mainWindow.show(); mainWindow.focus(); }
  });

  if (config) {
    // Os checkboxes leem a config dentro de buildTrayMenu(). Eles ficavam
    // neste bloco ajustados por índice - contextMenu.items[7] - e a variável
    // deixou de existir quando o menu virou função: o app nem subia.
    // Ajustar por índice também quebrava sozinho se um item fosse inserido.
    logConfiguracaoDaBandeja();
  }
}

// Confere o que o usuário configurou sobre a bandeja. Só registra: o menu já
// foi montado com esses valores, e a validação fica visível no log.
function logConfiguracaoDaBandeja() {
  if (!config) return;
  const closeToTray = config.getSetting('CloseToTray', true);
  const startWithWin = config.getSetting('StartWithWindows', false);
  if (logger) {
    logger.info(`Bandeja: fechar vai para a bandeja=${closeToTray ? ' sim' : ' nao'}, iniciar com o Windows${startWithWin ? ' sim' : ' nao'}`);
  }
}

async function runDueTasksFromTray() {
  if (!taskManager) return;
  const dueTasks = taskManager.getDueTasks();
  for (const task of dueTasks) {
    const result = await taskManager.executeTask(task);
    logger.auditTaskExecuted(task.Id, task.Name, result);
    sendTaskNotification(task, result);
    if (mainWindow && mainWindow.webContents) {
      mainWindow.webContents.send('task-executed', result);
      mainWindow.webContents.send('data-updated');
    }
  }
}

function initComponents() {
  // Config lives in %ProgramData% so the GUI (running as the user) and the
  // service (running as LocalSystem) read and write the SAME files.
  const { configDir, logsDir } = paths.ensureDirs();
  const migration = paths.migrateLegacyData();

  cronParser = new CronParser();
  logger = new Logger(logsDir);
  config = new ConfigManager(configDir, 'default');
  webPermissions = new WebPermissions(config, logger);
  // Tracks in-flight runs so the UI can show progress and live output.
  runs = new RunRegistry();
  taskManager = new TaskManager(config, logger, cronParser, runs);
  serviceManager = new ServiceManager(logger, config);
  // Was declared and used by the nssm-* IPC handlers but never constructed,
  // so every one of them threw "Cannot read properties of undefined".
  nssmInstaller = new NssmInstaller(logger);
  kyrionService = new KyrionService(logger, serviceManager);
  wrapperGenerator = new WrapperGenerator(config, logger);
  backupManager = new BackupManager(config, logger, runs);
  syncManager = new SyncManager(config, logger, runs);
  retentionManager = new RetentionManager({ syncManager, cronParser, logger });
  syncNetwork = new SyncNetwork({ logger, config, taskManager, runRegistry: runs });
  // Mesma implementação de device flow do painel web, sem sessão nem cookie: o
  // desktop só precisa da identidade verificada para autorizar dispositivos.
  desktopWebAuth = new WebAuth(config, logger);

  // Atualização do próprio app. Fica ligado mesmo minimizado na bandeja: é
  // quando o app passa a maior parte do tempo, e é o que faz o aviso
  // aparecer sem o usuário precisar abrir nada.
  updateManager = new UpdateManager({
    logger,
    getVersion: () => app.getVersion(),
    hasRunningWork: () => {
      // Instalar fecha o app; sair no meio de um backup ou de uma
      // sincronização deixa a operação pela metade.
      try { return runs.active().length; } catch (e) { return 0; }
    },
  });

  if (migration.migrated) {
    logger.log('INFO', `Migrated ${migration.copied} file(s) from ${migration.sources.join(', ')} to ${paths.dataDir()}`);
  }

  logger.log('INFO', `Κύριος Χρόνος started (data: ${paths.dataDir()})`);
  logger.audit('APP_STARTED', { targetType: 'app', after: { version: app.getVersion() } });
}

/**
 * Start or stop the GUI's web interface to match scheduler ownership.
 * Only the process actually running the jobs serves the web UI, which keeps
 * the two from racing for the port and means the page always reflects the
 * process doing the work.
 */
function syncWebInterface() {
  const enabled = config.getSetting('ApiEnabled', false);
  const shouldHost = enabled && scheduler && scheduler.isOwner;

  if (shouldHost && (!apiServer || !apiServer.isRunning())) {
    // Sync e retenção vão junto: sem eles as telas do painel respondem 503.
    apiServer = new ApiServer(taskManager, config, logger, serviceManager, wrapperGenerator, backupManager, {
        syncManager, retentionManager, syncNetwork, permissions: webPermissions,
    });
    apiServer.start()
      .then((info) => logger.log('INFO', `Web interface started on ${info.url}`))
      .catch((err) => logger.error('Web interface failed to start', err));
  } else if (!shouldHost && apiServer && apiServer.isRunning()) {
    logger.log('INFO', 'Handing the web interface to the service');
    apiServer.stop().catch(() => {});
  }
}

// ─── GUI scheduler ───
// Same engine the service runs. It only executes when it holds the ownership
// lease, so with the service installed the GUI stays a passive viewer and jobs
// never fire twice.
function startScheduler() {
  scheduler = new SchedulerCore(
    { taskManager, backupManager, syncManager, retentionManager, cronParser, logger },
    ROLE_GUI,
    {
      onTaskExecuted: (task, result) => {
        sendTaskNotification(task, result);
        if (mainWindow && mainWindow.webContents) {
          mainWindow.webContents.send('task-executed', result);
          mainWindow.webContents.send('data-updated');
        }
        // Syncs attached to this task run after it finishes (success by
        // default) - the same hook the service scheduler uses.
        if (syncManager) syncManager.maybeTriggerForTask(result);
      },
      onBackupExecuted: (profile, result) => {
        sendNotification(
          result && result.success ? '✅ Backup Completed' : '❌ Backup Failed',
          `${profile.Name}
${result && result.success ? 'Backup successful' : 'Backup failed'}
Duration: ${(result && result.duration) || '-'}`,
          result && result.success ? 'success' : 'error'
        );
        if (mainWindow && mainWindow.webContents) mainWindow.webContents.send('data-updated');
      },
      onSyncExecuted: (profile, result) => {
        sendNotification(
          result && result.success ? '✅ Sync Completed' : '❌ Sync Failed',
          `${profile.Name}\n${result && result.success ? 'Sync successful' : 'Sync failed'}\nDuration: ${(result && result.duration) || '-'}`,
          result && result.success ? 'success' : 'error'
        );
        if (mainWindow && mainWindow.webContents) mainWindow.webContents.send('data-updated');
      },
      onOwnershipChange: (isOwner) => {
        syncWebInterface();
        if (mainWindow && mainWindow.webContents) {
          mainWindow.webContents.send('scheduler-ownership-changed', { isOwner });
        }
      },
    }
  ).start();
}


// IPC Handlers with audit logging and error wrappers
function registerIPC() {
  // ─── Task Operations ───
  ipcMain.handle('get-tasks', () => taskManager.getAllTasks());

  ipcMain.handle('add-task', (e, data) => {
    const result = taskManager.addTask(data);
    if (result.success !== false) {
      logger.auditTaskCreated({ Id: result.Id, Name: data.Name, CronExpression: data.CronExpression, ScriptPath: data.ScriptPath });
    }
    return result;
  });

  ipcMain.handle('update-task', (e, data) => {
    const existing = taskManager.getTask(data.Id);
    const wasEnabled = existing ? existing.Enabled : true;
    const result = taskManager.updateTask(data);
    if (result.success !== false) {
      logger.auditTaskUpdated(data.Id,
        existing ? { name: existing.Name, cron: existing.CronExpression, enabled: existing.Enabled } : null,
        { name: data.Name, cron: data.CronExpression, enabled: data.Enabled }
      );

      // If task was just disabled and is NSSM-managed, stop the service (don't remove)
      if (wasEnabled && !data.Enabled && data.ManagementMode === 'nssm') {
        const serviceName = `Kyrion_${String(data.Id).replace(/[^a-zA-Z0-9]/g, '').substring(0, 20)}`;
        try {
          const svcInfo = serviceManager.getServiceInfo(serviceName);
          if (svcInfo && svcInfo.Status === 'Running') {
            serviceManager.stopService(serviceName);
            logger.log('INFO', `NSSM service stopped (task disabled): ${serviceName}`);
          }
        } catch (err) {
          logger.error(`Failed to stop NSSM service on disable: ${serviceName}`, err);
        }
      }

      // If task was just re-enabled and is NSSM-managed, start the service
      if (!wasEnabled && data.Enabled && data.ManagementMode === 'nssm') {
        const serviceName = `Kyrion_${String(data.Id).replace(/[^a-zA-Z0-9]/g, '').substring(0, 20)}`;
        try {
          const svcInfo = serviceManager.getServiceInfo(serviceName);
          if (svcInfo && svcInfo.Status !== 'Running') {
            serviceManager.startService(serviceName);
            logger.log('INFO', `NSSM service started (task enabled): ${serviceName}`);
          }
        } catch (err) {
          logger.error(`Failed to start NSSM service on enable: ${serviceName}`, err);
        }
      }
    }
    return result;
  });

  ipcMain.handle('delete-task', (e, id) => {
    const existing = taskManager.getTask(id);
    const result = taskManager.deleteTask(id);
    if (result.success !== false) {
      logger.auditTaskDeleted(id, existing ? existing.Name : id);
    }
    return result;
  });

  ipcMain.handle('execute-task', async (e, task) => {
    const result = await taskManager.executeTask(task);
    logger.auditTaskExecuted(task.Id, task.Name, result);
    sendTaskNotification(task, result);
    if (mainWindow) mainWindow.webContents.send('data-updated');
    return result;
  });

  ipcMain.handle('get-due-tasks', () => taskManager.getDueTasks());

  // ─── History ───
  ipcMain.handle('get-history', () => taskManager.getHistory());
  ipcMain.handle('export-history', async (e, format) => {
    const result = await dialog.showSaveDialog(mainWindow, {
      filters: [{ name: format.toUpperCase(), extensions: [format] }]
    });
    if (!result.canceled && result.filePath) {
      const res = taskManager.exportHistory(result.filePath);
      logger.auditExport(format, res.count || 0);
      return res;
    }
    return { success: false, message: 'Cancelled' };
  });

  // ─── Import / Export Tasks ───
  ipcMain.handle('export-tasks', async () => {
    const result = await dialog.showSaveDialog(mainWindow, {
      filters: [{ name: 'JSON', extensions: ['json'] }]
    });
    if (!result.canceled && result.filePath) {
      const res = taskManager.exportTasks(result.filePath);
      logger.auditExport('json', res.count || 0);
      return res;
    }
    return { success: false, message: 'Cancelled' };
  });

  ipcMain.handle('import-tasks', async () => {
    const result = await dialog.showOpenDialog(mainWindow, {
      filters: [{ name: 'JSON', extensions: ['json'] }],
      properties: ['openFile']
    });
    if (!result.canceled && result.filePaths.length > 0) {
      const res = taskManager.importTasks(result.filePaths[0]);
      if (res.success) logger.auditImport(res.count || 0);
      return res;
    }
    return { success: false, message: 'Cancelled' };
  });

  // ─── Services ───
  ipcMain.handle('get-services', async () => serviceManager.getAllServicesAsync());
  ipcMain.handle('get-service-count', () => serviceManager.getServiceCount());
  ipcMain.handle('check-nssm', (e, p) => serviceManager.checkNssm(p));

  // ─── NSSM Installer ───
  ipcMain.handle('nssm-check-installed', (e, p) => nssmInstaller.checkInstalled(p));
  ipcMain.handle('nssm-check-managers', () => nssmInstaller.checkPackageManagers());
  ipcMain.handle('nssm-install-via', async (e, manager) => {
    const result = await nssmInstaller.installVia(manager);
    // NSSM's location just changed, so the cached "not found" answer is stale.
    serviceManager.clearNssmCache();
    logger.auditNssmInstalled(manager, result.success);
    return result;
  });
  ipcMain.handle('nssm-download-manual', async () => {
    const result = await nssmInstaller.downloadManual(app.getPath('userData'));
    serviceManager.clearNssmCache();
    logger.auditNssmInstalled('manual-download', result.success);
    return result;
  });

  // ─── Service Management (async to avoid UI freeze) ───
  ipcMain.handle('install-service', async (e, data) => {
    const result = await serviceManager.installServiceAsync(data.name, data.appPath, data.args, data.workDir, data.startupType);
    if (result.success) logger.auditServiceInstalled(data.name, data.appPath);
    return result;
  });

  ipcMain.handle('start-service', async (e, name) => {
    const result = await serviceManager._runNssmAsync('start', name);
    if (result.success) logger.auditServiceStarted(name);
    return { success: result.success, message: result.success ? 'Started' : result.message };
  });

  ipcMain.handle('stop-service', async (e, name) => {
    const result = await serviceManager._runNssmAsync('stop', name);
    if (result.success) logger.auditServiceStopped(name);
    return { success: result.success, message: result.success ? 'Stopped' : result.message };
  });

  ipcMain.handle('restart-service', async (e, name) => {
    await serviceManager._runNssmAsync('stop', name);
    const result = await serviceManager._runNssmAsync('start', name);
    if (result.success) {
      logger.auditServiceStopped(name);
      logger.auditServiceStarted(name);
    }
    return { success: result.success, message: result.success ? 'Restarted' : result.message };
  });

  ipcMain.handle('uninstall-service', async (e, name) => {
    const result = await serviceManager.uninstallServiceAsync(name);
    if (result.success) logger.auditServiceUninstalled(name);
    return result;
  });

  // ─── Wrapper + Deploy ───
  ipcMain.handle('generate-wrapper', (e, task) => wrapperGenerator.generateWrapper(task));
  ipcMain.handle('remove-wrapper', (e, taskId) => wrapperGenerator.removeWrapper(taskId));
  ipcMain.handle('list-wrappers', () => wrapperGenerator.listWrappers());

  // ─── Service Parameter Editing ───
  ipcMain.handle('get-service-params', (e, serviceName) => {
    try {
      const info = serviceManager.getServiceInfo(serviceName);
      if (!info) return { success: false, message: 'Service not found' };
      // Get all NSSM parameters
      const params = {};
      const fields = ['Application', 'AppDirectory', 'AppParameters', 'DisplayName', 'Description', 'Start', 'AppStdout', 'AppStderr', 'AppRotateFiles', 'AppRotateBytes'];
      for (const field of fields) {
        const result = serviceManager._runNssm('get', serviceName, field);
        params[field] = result.output ? result.output.trim() : '';
      }
      params.Name = serviceName;
      params.Status = info.Status;
      return { success: true, params };
    } catch (err) {
      return { success: false, message: err.message };
    }
  });

  ipcMain.handle('set-service-params', (e, serviceName, params) => {
    try {
      // Apply each parameter
      if (params.Application) serviceManager._runNssm('set', serviceName, 'Application', params.Application);
      if (params.AppDirectory) serviceManager._runNssm('set', serviceName, 'AppDirectory', params.AppDirectory);
      if (params.AppParameters !== undefined) serviceManager._runNssm('set', serviceName, 'AppParameters', params.AppParameters);
      if (params.DisplayName) serviceManager._runNssm('set', serviceName, 'DisplayName', params.DisplayName);
      if (params.Description) serviceManager._runNssm('set', serviceName, 'Description', params.Description);
      if (params.Start) serviceManager._runNssm('set', serviceName, 'Start', params.Start);
      if (params.AppStdout) serviceManager._runNssm('set', serviceName, 'AppStdout', params.AppStdout);
      if (params.AppStderr) serviceManager._runNssm('set', serviceName, 'AppStderr', params.AppStderr);
      if (params.AppRotateFiles !== undefined) serviceManager._runNssm('set', serviceName, 'AppRotateFiles', params.AppRotateFiles ? 1 : 0);
      if (params.AppRotateBytes) serviceManager._runNssm('set', serviceName, 'AppRotateBytes', params.AppRotateBytes);
      logger.log('INFO', `Service parameters updated: ${serviceName}`);
      return { success: true };
    } catch (err) {
      return { success: false, message: err.message };
    }
  });

  ipcMain.handle('rename-service', async (e, oldName, newName) => {
    try {
      if (!oldName || !newName) return { success: false, message: 'Names required' };
      // Get current params
      const info = serviceManager.getServiceInfo(oldName);
      if (!info) return { success: false, message: 'Service not found' };
      const params = {};
      const fields = ['Application', 'AppDirectory', 'AppParameters', 'DisplayName', 'Description', 'Start', 'AppStdout', 'AppStderr'];
      for (const field of fields) {
        const result = serviceManager._runNssm('get', oldName, field);
        params[field] = result.output ? result.output.trim() : '';
      }
      // Stop and remove old service
      serviceManager.stopService(oldName);
      serviceManager.uninstallService(oldName);
      // Install new service with same params
      serviceManager.installService(newName, params.Application, params.AppParameters, params.AppDirectory, 'Automatic');
      // Restore other params
      if (params.DisplayName) serviceManager._runNssm('set', newName, 'DisplayName', params.DisplayName);
      if (params.Description) serviceManager._runNssm('set', newName, 'Description', params.Description);
      if (params.AppStdout) serviceManager._runNssm('set', newName, 'AppStdout', params.AppStdout);
      if (params.AppStderr) serviceManager._runNssm('set', newName, 'AppStderr', params.AppStderr);
      serviceManager.startService(newName);
      logger.audit('SERVICE_RENAMED', { targetType: 'service', before: { name: oldName }, after: { name: newName } });
      return { success: true, newName };
    } catch (err) {
      return { success: false, message: err.message };
    }
  });

  ipcMain.handle('read-service-log', (e, taskId) => {
    try {
      const logPath = require('path').join(config.configDir, '..', 'logs', `task-${taskId}.log`);
      if (require('fs').existsSync(logPath)) {
        const content = require('fs').readFileSync(logPath, 'utf8');
        const lines = content.split('\n');
        return { success: true, content, lines: lines.slice(-50) }; // last 50 lines
      }
      return { success: false, message: 'Log file not found', content: '' };
    } catch (err) {
      return { success: false, message: err.message, content: '' };
    }
  });

  // ─── Script File Management ───
  ipcMain.handle('read-script-file', (e, filePath) => {
    try {
      if (!filePath || !fs.existsSync(filePath)) {
        return { success: false, message: 'File not found' };
      }
      const content = fs.readFileSync(filePath, 'utf8');
      return { success: true, content };
    } catch (err) {
      return { success: false, message: err.message };
    }
  });

  ipcMain.handle('save-script-file', (e, filePath, content) => {
    try {
      const dir = path.dirname(filePath);
      if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });
      fs.writeFileSync(filePath, content, 'utf8');
      return { success: true, path: filePath };
    } catch (err) {
      return { success: false, message: err.message };
    }
  });

  ipcMain.handle('get-scripts-dir', () => {
    const dir = path.join(config.configDir, '..', 'scripts');
    if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });
    return dir;
  });

  ipcMain.handle('browse-folder', async (e, title) => {
    const result = await dialog.showOpenDialog(mainWindow, {
      title: title || 'Select Folder',
      properties: ['openDirectory']
    });
    if (result.canceled || !result.filePaths.length) return { path: '' };
    return { path: result.filePaths[0] };
  });

  ipcMain.handle('deploy-task-service', async (e, task) => {
    try {
      if (!task || !task.Id || !task.ScriptPath) {
        logger.error('Deploy failed: invalid task data', null, { taskId: task?.Id });
        return { success: false, message: 'Invalid task data' };
      }

      // Check if NSSM is installed
      const nssmCheck = serviceManager.checkNssm();
      if (!nssmCheck.installed) {
        return { success: false, message: 'NSSM is not installed. Go to Services > Check NSSM to install it first.' };
      }

      // Check if script exists
      const fs = require('fs');
      if (!fs.existsSync(task.ScriptPath)) {
        return { success: false, message: `Script not found: ${task.ScriptPath}` };
      }

      const { wrapperPath, serviceName } = wrapperGenerator.generateWrapper(task);

      // Stop existing service if any
      const existingInfo = serviceManager.getServiceInfo(serviceName);
      if (existingInfo) {
        serviceManager.stopService(serviceName);
        serviceManager.uninstallService(serviceName);
        // Wait a moment for the service to be fully removed
        await new Promise(r => setTimeout(r, 1000));
      }

      const result = serviceManager.installService(serviceName, 'powershell.exe', `-ExecutionPolicy Bypass -NoProfile -File "${wrapperPath}"`, path.dirname(wrapperPath), 'Automatic');
      if (!result.success) {
        return { success: false, message: result.message || 'Failed to install service' };
      }

      // Configure NSSM restart behavior:
      // - Restart on failure (delay 5000ms)
      // - Exit with no error = don't restart (graceful stop)
      // - Exit with error = restart after delay
      serviceManager._runNssm('set', serviceName, 'AppExit', 'Default', 'Restart');
      serviceManager._runNssm('set', serviceName, 'AppRestartDelay', '5000');

      // Set process priority to below normal (less resource usage)
      serviceManager._runNssm('set', serviceName, 'AppPriority', 'BELOW_NORMAL_PRIORITY_CLASS');

      // Start the service
      const startResult = serviceManager.startService(serviceName);
      logger.auditServiceDeployed(task.Id, serviceName);

      // Verify the service actually started (check after 5s)
      setTimeout(() => {
        const info = serviceManager.getServiceInfo(serviceName);
        if (info) {
          if (info.Status === 'Running') {
            logger.log('INFO', `Service ${serviceName} verified running`);
          } else {
            logger.error(`Service ${serviceName} installed but status: ${info.Status}`, null, { taskId: task.Id, status: info.Status });
          }
        }
      }, 5000);

      sendServiceNotification('Deployed', serviceName, true, `Task: ${task.Name}`);
      return { success: true, serviceName, wrapperPath, message: `Service ${serviceName} installed and started` };
    } catch (err) {
      logger.error('Deploy failed', err, { taskId: task?.Id });
      sendServiceNotification('Deploy Failed', task?.Name || 'Unknown', false, err.message);
      return { success: false, message: `Deploy failed: ${err.message}` };
    }
  });

  ipcMain.handle('undeploy-task-service', async (e, task) => {
    try {
      if (!task || !task.Id) return { success: false, message: 'Invalid task' };
      const serviceName = `Kyrion_${task.Id.replace(/[^a-zA-Z0-9]/g, '').substring(0, 20)}`;
      serviceManager.stopService(serviceName);
      const result = serviceManager.uninstallService(serviceName);
      wrapperGenerator.removeWrapper(task.Id);
      logger.auditServiceUndeployed(task.Id, serviceName);
      sendServiceNotification('Undeployed', serviceName, true, `Task: ${task.Name}`);
      return result;
    } catch (err) {
      logger.error('Undeploy failed', err, { taskId: task?.Id });
      sendServiceNotification('Undeploy Failed', task?.Name || 'Unknown', false, err.message);
      return { success: false, message: `Undeploy failed: ${err.message}` };
    }
  });

  ipcMain.handle('get-task-service-status', (e, taskId) => {
    try {
      if (!taskId) return { serviceName: '', installed: false, status: null };
      // Check NSSM is available first
      const nssmCheck = serviceManager.checkNssm();
      if (!nssmCheck.installed) {
        return { serviceName: '', installed: false, status: null, nssmAvailable: false };
      }
      const serviceName = `Kyrion_${String(taskId).replace(/[^a-zA-Z0-9]/g, '').substring(0, 20)}`;
      const info = serviceManager.getServiceInfo(serviceName);
      const wrapperPath = wrapperGenerator.getWrapperPath(taskId);
      return { serviceName, installed: !!info, status: info ? info.Status : null, nssmAvailable: true, wrapperPath };
    } catch (err) {
      logger.error('Failed to check task service status', err, { taskId });
      return { serviceName: '', installed: false, status: null, nssmAvailable: false };
    }
  });

  // ─── Backup Profiles ───
  ipcMain.handle('get-db-engines', () => require('./db').list());

  // ─── Calendar ───
  // Tasks, backups and service-managed jobs on one timeline, so the shape of
  // the night is visible instead of spread across three screens.
  ipcMain.handle('get-calendar', (e, fromIso, toIso, options) => {
    try {
      const calendar = require('./calendarData');
      let backupHistory = [];
      try { backupHistory = (backupManager.getHistory ? backupManager.getHistory() : backupManager.history) || []; } catch (err) {}

      const result = calendar.build(cronParser, {
        tasks: taskManager.getAllTasks(),
        profiles: backupManager ? backupManager.getAllProfiles() : [],
        taskHistory: taskManager.history || [],
        backupHistory,
      }, { from: new Date(fromIso), to: new Date(toIso) }, options || {});

      return { success: true, ...result, hours: calendar.hourHistogram(result) };
    } catch (err) {
      return { success: false, days: {}, totals: {}, message: err.message };
    }
  });

  // ─── Live run monitoring ───
  ipcMain.handle('get-active-runs', () => (runs ? runs.active() : []));
  ipcMain.handle('get-recent-runs', () => (runs ? runs.recent() : []));
  ipcMain.handle('get-run-detail', (e, runId, sinceSeq) => (runs ? runs.detail(runId, sinceSeq || 0) : null));
  ipcMain.handle('get-run-for-target', (e, targetId) => (runs ? runs.activeFor(targetId) : null));

  // ─── Schedule conflicts ───
  // Two heavy jobs in the same minute is a real operational problem; the UI
  // warns before saving rather than leaving it to be discovered at 02:00.
  ipcMain.handle('check-schedule-conflicts', (e, expression, excludeId) => {
    try {
      const advisor = require('./scheduleAdvisor');
      const schedules = advisor.collectSchedules(
        taskManager.getAllTasks(),
        backupManager ? backupManager.getAllProfiles() : []
      );
      const conflicts = advisor.findConflicts(cronParser, expression, schedules, { excludeId });
      const suggestion = conflicts.length
        ? advisor.suggestFreeSlot(cronParser, expression, schedules, { excludeId })
        : null;
      return { success: true, conflicts, suggestion, totalScheduled: schedules.length };
    } catch (err) {
      return { success: false, conflicts: [], suggestion: null, message: err.message };
    }
  });

  // ─── Windows path completion (used by every path field) ───
  ipcMain.handle('suggest-path', (e, input, options) => {
    try { return require('./pathSuggest').suggest(input, options || {}); }
    catch (err) { return { base: '', suggestions: [], error: err.message }; }
  });
  ipcMain.handle('validate-path', (e, input, options) => {
    try { return require('./pathSuggest').validate(input, options || {}); }
    catch (err) { return { exists: false, message: err.message }; }
  });
  ipcMain.handle('get-backup-profiles', () => backupManager.getAllProfiles());
  ipcMain.handle('create-backup-profile', (e, data) => backupManager.createProfile(data));
  ipcMain.handle('update-backup-profile', (e, data) => backupManager.updateProfile(data));
  ipcMain.handle('delete-backup-profile', (e, id) => backupManager.deleteProfile(id));
  ipcMain.handle('run-backup', async (e, profileId) => {
    try {
      const result = await backupManager.executeBackup(profileId);
      return result;
    } catch (err) {
      return { success: false, message: err.message };
    }
  });
  ipcMain.handle('test-mysql-connection', (e, host, port, user, pass) => backupManager.testConnection(host, port, user, pass));
  ipcMain.handle('list-mysql-databases', (e, host, port, user, pass) => backupManager.listDatabases(host, port, user, pass));
  ipcMain.handle('export-backup-profile', (e, id) => {
    const dialog = require('electron').dialog;
    const win = BrowserWindow.getFocusedWindow();
    const result = dialog.showSaveDialogSync(win, { title: 'Export Backup Profile', defaultPath: `backup-profile-${id}.json`, filters: [{ name: 'JSON', extensions: ['json'] }] });
    if (result) return backupManager.exportProfile(id, result);
    return { success: false, message: 'Cancelled' };
  });
  ipcMain.handle('import-backup-profile', async () => {
    const dialog = require('electron').dialog;
    const win = BrowserWindow.getFocusedWindow();
    const result = dialog.showOpenDialogSync(win, { title: 'Import Backup Profile', filters: [{ name: 'JSON', extensions: ['json'] }], properties: ['openFile'] });
    if (result && result[0]) return backupManager.importProfile(result[0]);
    return { success: false, message: 'Cancelled' };
  });
  ipcMain.handle('check-mysqldump', () => backupManager.getStatus());

  // ─── Sync (folder synchronization with old-content retention) ───
  ipcMain.handle('get-sync-profiles', () => syncManager.getAllProfiles());
  ipcMain.handle('create-sync-profile', (e, data) => syncManager.createProfile(data));
  ipcMain.handle('update-sync-profile', (e, data) => syncManager.updateProfile(data));
  ipcMain.handle('delete-sync-profile', (e, id) => syncManager.deleteProfile(id));
  ipcMain.handle('run-sync', async (e, profileId) => {
    try {
      return await syncManager.executeSync(profileId);
    } catch (err) {
      return { success: false, message: err.message };
    }
  });
  ipcMain.handle('get-sync-engines', () => require('./sync/engines').list());
  ipcMain.handle('analyze-sync-folder', (e, dir, options) => syncManager.analyzeFolder(dir, options || {}));
  ipcMain.handle('preview-sync-retention', (e, dir, retentionCfg) => syncManager.previewRetention(dir, retentionCfg));
  ipcMain.handle('run-retention-now', (e, dir, retentionCfg) => syncManager.runRetentionNow(dir, retentionCfg));
  ipcMain.handle('get-retention-profiles', () => retentionManager.getAllProfiles());
  ipcMain.handle('create-retention-profile', (e, data) => retentionManager.createProfile(data));
  ipcMain.handle('update-retention-profile', (e, data) => retentionManager.updateProfile(data));
  ipcMain.handle('delete-retention-profile', (e, id) => retentionManager.deleteProfile(id));
  ipcMain.handle('run-retention-profile', (e, id) => retentionManager.runProfile(id));
  ipcMain.handle('preview-sync-plan', async (e, draft) => {
    try { return await syncManager.previewSyncPlan(draft); }
    catch (err) { return { ok: false, error: err.message };
  }});
  ipcMain.handle('get-sync-history', (e, profileId) => ({ history: syncManager.getHistory(profileId), stats: syncManager.getHistoryStats(profileId) }));
  ipcMain.handle('test-sync-connection', async (e, engineId, cfg) => {
    try {
      const engine = require('./sync/engines').get(engineId);
      return await engine.testConnection(cfg);
    } catch (err) {
      return { success: false, message: err.message };
    }
  });

  // ─── Rede de sincronismo (daemon Syncthing) ───
  const syncNetworkCall = (channel, fn) => {
    ipcMain.handle(channel, async (e, ...args) => {
      try { return await fn(...args); }
      catch (err) { return { ok: false, error: err.message }; }
    });
  };

  syncNetworkCall('get-sync-network-identity', async () => ({
    loggedIn: Boolean(syncNetworkActor),
    user: syncNetworkActor ? { login: syncNetworkActor.githubLogin, id: syncNetworkActor.githubId, name: syncNetworkActor.githubName, avatar: syncNetworkActor.githubAvatar } : null,
  }));
  syncNetworkCall('start-github-device-flow', async () => {
    try {
      const flow = await desktopWebAuth.startDeviceFlow();
      return { ok: true, deviceCode: flow.deviceCode, userCode: flow.userCode, verificationUri: flow.verificationUri, expiresIn: flow.expiresIn, interval: flow.interval };
    } catch (err) { return { ok: false, error: err.message }; }
  });
  syncNetworkCall('poll-github-device-flow', async (deviceCode) => {
    try {
      const result = await desktopWebAuth.pollDeviceFlow(deviceCode);
      // "pending" e "slow_down" não são erro: o usuário ainda não aprovou no
      // navegador, e tratá-los como falha derrubaria o modal de login.
      if (result.status === 'pending' || result.status === 'slow_down') {
        return { ok: false, pending: true, interval: result.interval || 5 };
      }
      if (result.status !== 'token') return { ok: false, pending: false, error: result.message };

      const user = await desktopWebAuth.fetchGithubUser(result.token);
      // Só o id numérico devolvido pela API do GitHub entra aqui. O renderer
      // recebe só este objeto; ele não escolhe o próprio githubId.
      syncNetworkActor = {
        githubId: user.id,
        githubLogin: String(user.login || '').toLowerCase(),
        githubName: user.name || '',
        githubAvatar: user.avatar || '',
        isAdmin: false,
      };
      logger.log('INFO', `SYNC_NETWORK_IDENTITY github=${syncNetworkActor.githubLogin}#${syncNetworkActor.githubId}`);
      return { ok: true, user: { login: syncNetworkActor.githubLogin, id: syncNetworkActor.githubId, name: syncNetworkActor.githubName, avatar: syncNetworkActor.githubAvatar } };
    } catch (err) { return { ok: false, pending: false, error: err.message }; }
  });
  syncNetworkCall('logout-github-device-flow', async () => {
    if (syncNetworkActor) logger.log('INFO', `SYNC_NETWORK_LOGOUT github=${syncNetworkActor.githubLogin}#${syncNetworkActor.githubId}`);
    syncNetworkActor = null;
    return { ok: true };
  });

  // ─── Atualização do app ───
  // O canal é 'update:*' e não entra no syncNetworkCall: o wrapper de erro
  // daquele traduz motivos da rede, e aqui o estado tem forma própria.
  ipcMain.handle('check-app-update', async () => {
    try { return await updateManager.check(); }
    catch (err) { return { ok: false, error: err.message }; }
  });
  ipcMain.handle('get-app-update-state', async () => updateManager.snapshot());
  // O idioma vem do renderer porque é lá que a preferência vive. O menu da
  // bandeja é montado aqui e ficaria em inglês sem este aviso.
  ipcMain.handle('set-ui-language', async (e, lang) => {
    trayI18n.setLang(lang);
    refreshTrayMenu();
    return { ok: true };
  });
  ipcMain.handle('download-app-update', async () => {
    try { return await updateManager.download(); }
    catch (err) { return { ok: false, error: err.message }; }
  });
  ipcMain.handle('install-app-update', async () => {
    try { return updateManager.install(); }
    catch (err) { return { ok: false, error: err.message }; }
  });

  syncNetworkCall('get-sync-network-status', () => syncNetwork.status());
  syncNetworkCall('get-sync-network-instances', async () => ({ ok: true, instances: syncNetwork.listInstances() }));  syncNetworkCall('create-sync-network-instance', async (name) => {
    const result = await syncNetwork.createInstance(name);
    if (result.ok) logger.log('INFO', `SYNC_INSTANCE_CREATED id=${result.instance.Id} device=${result.deviceID}`);
    return result;
  });
  syncNetworkCall('remove-sync-network-instance', async (id) => {
    const result = await syncNetwork.removeInstance(id);
    if (result.ok) logger.log('INFO', `SYNC_INSTANCE_REMOVED id=${id}`);
    return result;
  });
  syncNetworkCall('start-sync-network-instance', async (id) => syncNetwork.startInstance(id));
  syncNetworkCall('stop-sync-network-instance', async (id) => syncNetwork.stopInstance(id));  syncNetworkCall('install-syncthing', () => syncNetwork.install());
  syncNetworkCall('start-syncthing', () => syncNetwork.start());
  syncNetworkCall('stop-syncthing', () => syncNetwork.stop());
  syncNetworkCall('get-sync-network-overview', () => syncNetwork.overview());
  syncNetworkCall('get-sync-network-folders', () => syncNetwork.folders());
  syncNetworkCall('get-sync-network-devices', () => syncNetwork.devices());
  syncNetworkCall('get-sync-network-ignores', (id) => syncNetwork.ignores(id));
  syncNetworkCall('save-sync-network-ignores', (id, lines) => syncNetwork.saveIgnores(id, lines));
  syncNetworkCall('rescan-sync-network-folder', (id) => syncNetwork.rescanFolder(id));
  // Compactar é irreversible no disco: o original sai depois que o container é
  // conferido, e não há como desfazer sem o restore. Fica com auditoria.
  syncNetworkCall('compress-sync-network-folder', async (id, policy) => {
    const result = await syncNetwork.compressFolder(id, policy);
    if (result.ok) logger.log('INFO', `SYNC_COMPRESSED folder=${id} mode=${result.mode || 'none'} added=${result.added || 0} updated=${result.updated || 0}`);
    return result;
  });
  syncNetworkCall('restore-sync-network-folder', async (id, policy) => {
    const result = await syncNetwork.restoreFolder(id, policy);
    if (result.ok) logger.log('INFO', `SYNC_COMPRESSION_RESTORED folder=${id} files=${result.restored}`);
    return result;
  });
  syncNetworkCall('save-sync-network-folder', async (folder) => {
    const result = await syncNetwork.saveFolder(folder);
    if (result.ok) logger.log('INFO', `SYNC_FOLDER_SAVED folder=${result.folder.id} type=${result.folder.type} devices=${(result.folder.devices || []).length}`);
    return result;
  });
  syncNetworkCall('delete-sync-network-folder', async (id) => {
    const result = await syncNetwork.deleteFolder(id);
    if (result.ok) logger.log('INFO', `SYNC_FOLDER_DELETED folder=${id}`);
    return result;
  });
  // A autorização exige o ator: só a sessão OAuth verificada decide quem entra
  // na rede. O `actor` NUNCA vem do renderer - um ipcRenderer adulterado
  // mandando githubId próprio passaria por qualquer verificação. A identidade
  // usada aqui é a que o main guardou depois do device flow.
  syncNetworkCall('authorize-sync-network-device', async (payload) => {
    if (!syncNetworkActor) return { ok: false, reason: 'network.loginRequired' };
    const result = await syncNetwork.authorizeDevice(payload, syncNetworkActor);
    if (result.ok) logger.log('INFO', `SYNC_DEVICE_AUTHORIZED device=${result.entry.deviceID} github=${result.entry.githubLogin}#${result.entry.githubId}`);
    return result;
  });
  syncNetworkCall('revoke-sync-network-device', async (deviceID) => {
    const result = await syncNetwork.revokeDevice(deviceID);
    logger.log('INFO', `SYNC_DEVICE_REVOKED device=${deviceID} actor=${(syncNetworkActor && syncNetworkActor.githubLogin) || 'unauthenticated'}`);
    return result;
  });

  ipcMain.handle('test-ftp-connection', async (e, config) => {
    try {
      const ftp = require('basic-ftp');
      const client = new ftp.Client();
      client.ftp.verbose = false;
      await client.access({ host: config.host, user: config.user, password: config.password, port: parseInt(config.port) || 21 });
      if (config.path) await client.cd(config.path);
      await client.close();
      return { success: true, message: 'FTP connection successful' };
    } catch (err) {
      return { success: false, message: err.message };
    }
  });

  ipcMain.handle('test-sftp-connection', async (e, cfg) => {
    try {
      const Client = require('ssh2-sftp-client');
      const sftp = new Client();
      await sftp.connect({ host: cfg.host, port: parseInt(cfg.port) || 22, username: cfg.user, password: cfg.password });
      if (cfg.path) await sftp.cwd(cfg.path);
      await sftp.end();
      return { success: true, message: 'SFTP connection successful' };
    } catch (err) {
      return { success: false, message: err.message };
    }
  });
  ipcMain.handle('test-smb-connection', async (e, target) => {
    try {
      return await backupManager.testSmbConnection(target);
    } catch (err) {
      return { success: false, message: err.message };
    }
  });
  ipcMain.handle('set-mysqldump-path', (e, p) => backupManager.setCustomPath(p));
  ipcMain.handle('download-mysqldump', async () => {
    const targetDir = path.join(app.getPath('userData'), 'mysql-tools');
    return await backupManager.downloadMysqldump(targetDir);
  });

  // ─── Backup History ───
  ipcMain.handle('get-backup-history', (e, profileId) => {
    try {
      return { success: true, history: backupManager.getHistory(profileId) };
    } catch (err) {
      return { success: false, history: [], message: err.message };
    }
  });
  ipcMain.handle('get-backup-history-stats', (e, profileId) => {
    try {
      return { success: true, stats: backupManager.getHistoryStats(profileId) };
    } catch (err) {
      return { success: false, stats: {}, message: err.message };
    }
  });

  // ─── Local Backup Artifacts ───
  // The renderer sends a profile id and a file NAME, never a path. The path is
  // rebuilt here from the profile's own folder and checked, so a tampered
  // history file or a hostile renderer cannot aim Explorer somewhere else. No
  // `explorer.exe /select` on the command line: the argument would be
  // re-parsed by the shell, and shell.* takes the path as a value.
  ipcMain.handle('reveal-backup-artifact', (e, profileId, name) => {
    try {
      const target = require('./backupArtifacts').findArtifact(backupManager, profileId, name);
      if (!target.ok) return target;
      shell.showItemInFolder(target.filePath);
      logger.audit('BACKUP_ARTIFACT_REVEALED', {
        targetType: 'backup', target: profileId, after: { file: target.fileName }
      });
      return { ok: true, fileName: target.fileName, folder: target.folder };
    } catch (err) {
      return { ok: false, reason: 'artifact.notFound' };
    }
  });
  ipcMain.handle('open-backup-folder', async (e, profileId) => {
    try {
      const target = require('./backupArtifacts').findFolder(backupManager, profileId);
      if (!target.ok) return target;
      // openPath resolves with an error string instead of throwing, and a
      // non-empty one means Explorer never got there.
      const failure = await shell.openPath(target.folder);
      if (failure) return { ok: false, reason: 'artifact.folderNotFound' };
      return { ok: true, folder: target.folder };
    } catch (err) {
      return { ok: false, reason: 'artifact.folderNotFound' };
    }
  });

  // ─── Backup NSSM Deployment ───
  ipcMain.handle('deploy-backup-nssm', async (e, profileId) => {
    try {
      const profile = backupManager.getProfile(profileId);
      if (!profile) return { success: false, message: 'Profile not found' };
      if (!wrapperGenerator) return { success: false, message: 'Wrapper generator not initialized' };
      // The wrapper only knows mysqldump.
      if (require('./db').forProfile(profile).id !== 'mysql') return { success: false, message: 'Service mode only supports MySQL. Keep this profile on the scheduler.' };
      const nssmCheck = serviceManager.checkNssm();
      if (!nssmCheck.installed) return { success: false, message: 'NSSM not installed' };
      // Generate wrapper script for the backup
      const serviceName = `KyrionBackup_${profile.Name.replace(/[^a-zA-Z0-9]/g, '_')}`;
      // Create a PowerShell wrapper that runs mysqldump with the profile settings
      const wrapperScript = backupManager.generateBackupWrapper(profile);
      const wrappersDir = wrapperGenerator.wrappersDir;
      const wrapperPath = path.join(wrappersDir, `${serviceName}.ps1`);
      if (!fs.existsSync(wrappersDir)) fs.mkdirSync(wrappersDir, { recursive: true });
      // Write with UTF-8 BOM so PowerShell 5.1 reads it correctly
      const BOM = Buffer.from([0xEF, 0xBB, 0xBF]);
      const contentBuffer = Buffer.from(wrapperScript, 'utf8');
      fs.writeFileSync(wrapperPath, Buffer.concat([BOM, contentBuffer]));
      // Write profile config as JSON (wrapper reads this at runtime)
      if (backupManager._lastGeneratedConfig) {
        const configPath = path.join(wrappersDir, `backup-profile-${profileId}.json`);
        fs.writeFileSync(configPath, JSON.stringify(backupManager._lastGeneratedConfig.configJson, null, 2), 'utf8');
      }
      // Install via NSSM (async to avoid blocking UI)
      const installResult = await serviceManager._runNssmAsync('install', serviceName, 'powershell.exe', `-ExecutionPolicy Bypass -NoProfile -File \"${wrapperPath}\"`);
      if (installResult.success) {
        await serviceManager._runNssmAsync('set', serviceName, 'AppDirectory', wrappersDir);
        await serviceManager._runNssmAsync('set', serviceName, 'Start', 'SERVICE_AUTO_START');
        // Set NSSM to capture stdout/stderr for debugging
        const nssmLogDir = path.join(app.getPath('logs'), 'nssm');
        if (!fs.existsSync(nssmLogDir)) fs.mkdirSync(nssmLogDir, { recursive: true });
        await serviceManager._runNssmAsync('set', serviceName, 'AppStdout', path.join(nssmLogDir, `${serviceName}-stdout.log`));
        await serviceManager._runNssmAsync('set', serviceName, 'AppStderr', path.join(nssmLogDir, `${serviceName}-stderr.log`));
        await serviceManager._runNssmAsync('set', serviceName, 'AppStdoutCreationDisposition', 4);
        await serviceManager._runNssmAsync('set', serviceName, 'AppStderrCreationDisposition', 4);
        await serviceManager._runNssmAsync('set', serviceName, 'AppRotateFiles', 1);
        await serviceManager._runNssmAsync('set', serviceName, 'AppRotateBytes', 1048576);
        await serviceManager._runNssmAsync('start', serviceName);
        backupManager.updateProfile({ Id: profileId, ManagementMode: 'nssm', NssmServiceName: serviceName });
        sendNotification('Backup Service Deployed', `${serviceName} is now running as an NSSM service`, 'success');
      }
      return { success: installResult.success, message: installResult.message, serviceName };
    } catch (err) {
      return { success: false, message: err.message };
    }
  });
  ipcMain.handle('undeploy-backup-nssm', async (e, profileId) => {
    try {
      const profile = backupManager.getProfile(profileId);
      if (!profile) return { success: false, message: 'Profile not found' };
      const serviceName = profile.NssmServiceName;
      if (!serviceName) return { success: false, message: 'No NSSM service linked' };
      await serviceManager._runNssmAsync('stop', serviceName);
      await serviceManager._runNssmAsync('remove', serviceName, 'confirm');
      // Remove wrapper and config files
      const wrappersDir = wrapperGenerator.wrappersDir;
      const wrapperPath = path.join(wrappersDir, `${serviceName}.ps1`);
      const configPath = path.join(wrappersDir, `backup-profile-${profileId}.json`);
      if (fs.existsSync(wrapperPath)) fs.unlinkSync(wrapperPath);
      if (fs.existsSync(configPath)) fs.unlinkSync(configPath);
      backupManager.updateProfile({ Id: profileId, NssmServiceName: '' });
      sendNotification('Backup Service Removed', `${serviceName} has been stopped and removed`, 'info');
      return { success: true, message: 'Service removed' };
    } catch (err) {
      return { success: false, message: err.message };
    }
  });
  ipcMain.handle('get-backup-nssm-status', async (e, profileId) => {
    try {
      const profile = backupManager.getProfile(profileId);
      if (!profile || !profile.NssmServiceName) return { success: true, status: null };
      // Use async NSSM calls to avoid blocking main thread
      const statusResult = await serviceManager._runNssmAsync('status', profile.NssmServiceName);
      let statusText = null;
      if (statusResult.output) {
        if (statusResult.output.includes('SERVICE_RUNNING')) statusText = 'Running';
        else if (statusResult.output.includes('SERVICE_STOPPED')) statusText = 'Stopped';
        else if (statusResult.output.includes('SERVICE_PAUSED')) statusText = 'Paused';
      }
      return { success: true, status: statusText ? { Status: statusText, Name: profile.NssmServiceName } : null };
    } catch (err) {
      return { success: false, status: null };
    }
  });

  // ─── API Server ───
  ipcMain.handle('api-server-start', async (e, port) => {
    try {
      if (apiServer && apiServer.isRunning()) return { success: false, message: 'API server already running' };
      apiServer = new ApiServer(taskManager, config, logger, serviceManager, wrapperGenerator, backupManager, {
        syncManager, retentionManager, syncNetwork, permissions: webPermissions,
      });
      const result = await apiServer.start(port);
      config.setSetting('ApiEnabled', true);
      if (port) config.setSetting('ApiPort', port);
      config.save();
      return result;
    } catch (err) {
      return { success: false, message: err.message };
    }
  });
  ipcMain.handle('api-server-stop', async () => {
    try {
      if (!apiServer) return { success: true, message: 'Not running' };
      const result = await apiServer.stop();
      config.setSetting('ApiEnabled', false);
      config.save();
      return result;
    } catch (err) {
      return { success: false, message: err.message };
    }
  });
  ipcMain.handle('api-server-status', () => {
    return {
      running: apiServer ? apiServer.isRunning() : false,
      port: apiServer ? apiServer.port : config.getSetting('ApiPort', 7600),
      url: apiServer && apiServer.isRunning() ? `http://localhost:${apiServer.port}` : null
    };
  });

  // ─── Settings ───
  ipcMain.handle('get-setting', (e, key, defaultVal) => config.getSetting(key, defaultVal));
  ipcMain.handle('set-setting', (e, key, value) => {
    const old = config.getSetting(key);
    config.setSetting(key, value);
    config.save();
    logger.auditSettingsChanged(key, old, value);
  });
  ipcMain.handle('get-profiles', () => config.getProfileList());
  ipcMain.handle('load-profile', (e, name) => {
    const oldProfile = config.getSetting('_activeProfile', 'default');
    config.loadProfile(name);
    logger.auditProfileSwitched(oldProfile, name);
  });

  // ─── Cron Validation ───
  ipcMain.handle('validate-cron', (e, expr) => cronParser.validate(expr));
  ipcMain.handle('get-cron-description', (e, expr) => cronParser.getDescription(expr));
  ipcMain.handle('get-next-run', (e, expr) => {
    const next = cronParser.getNextRunTime(expr);
    return next ? next.toISOString() : null;
  });

  // ─── Dialog ───
  ipcMain.handle('open-script-dialog', async () => {
    const result = await dialog.showOpenDialog(mainWindow, {
      filters: [
        { name: 'PowerShell Scripts', extensions: ['ps1'] },
        { name: 'Executables', extensions: ['exe'] },
        { name: 'Batch Files', extensions: ['bat', 'cmd'] },
        { name: 'All Files', extensions: ['*'] }
      ],
      properties: ['openFile']
    });
    if (!result.canceled && result.filePaths.length > 0) return { success: true, path: result.filePaths[0] };
    return { success: false };
  });

  // ─── System Tray ───
  ipcMain.handle('get-tray-settings', () => ({
    closeToTray: config.getSetting('CloseToTray', true),
    startWithWindows: config.getSetting('StartWithWindows', false),
    startMinimized: config.getSetting('StartMinimized', false)
  }));

  ipcMain.handle('set-close-to-tray', (e, enabled) => {
    const old = config.getSetting('CloseToTray', true);
    config.setSetting('CloseToTray', enabled);
    config.save();
    logger.auditSettingsChanged('CloseToTray', old, enabled);
  });

  ipcMain.handle('set-start-with-windows', (e, enabled) => {
    const old = config.getSetting('StartWithWindows', false);
    config.setSetting('StartWithWindows', enabled);
    config.save();
    applyLoginItem();
    logger.auditSettingsChanged('StartWithWindows', old, enabled);
  });

  ipcMain.handle('set-start-minimized', (e, enabled) => {
    const old = config.getSetting('StartMinimized', false);
    config.setSetting('StartMinimized', enabled);
    config.save();
    applyLoginItem();
    logger.auditSettingsChanged('StartMinimized', old, enabled);
  });

  // ─── Window Controls ───
  ipcMain.handle('window-minimize', () => mainWindow.minimize());
  ipcMain.handle('window-maximize', () => {
    if (mainWindow.isMaximized()) mainWindow.unmaximize();
    else mainWindow.maximize();
  });
  ipcMain.handle('window-close', () => {
    const closeToTray = config.getSetting('CloseToTray', true);
    if (closeToTray) {
      mainWindow.hide();
    } else {
      isQuitting = true;
      mainWindow.close();
    }
  });

  // ─── Log Access (for UI) ───
  // Read from disk, not from this process's memory: tasks and backups run in
  // the service process, and their log lines only reach the GUI via the files.
  ipcMain.handle('get-logs', () => logger.getRecentLogsFromDisk(200));
  // From disk, like the app log: errors and audit entries written by the
  // Windows service were invisible while these read process memory only.
  ipcMain.handle('get-errors', () => logger.getRecentErrorsFromDisk(300));
  ipcMain.handle('get-audit-logs', () => logger.getRecentAuditFromDisk(300));
  ipcMain.handle('get-log-stats', () => logger.getStats());

  ipcMain.handle('export-logs', async (e, type, format) => {
    const filters = format === 'csv'
      ? [{ name: 'CSV', extensions: ['csv'] }]
      : format === 'json'
        ? [{ name: 'JSON', extensions: ['json'] }]
        : [{ name: 'Text', extensions: ['log', 'txt'] }];

    const result = await dialog.showSaveDialog(mainWindow, { filters });
    if (result.canceled || !result.filePath) return { success: false, message: 'Cancelled' };

    if (type === 'errors') return logger.exportErrors(result.filePath, format);
    if (type === 'audit') return logger.exportAudit(result.filePath, format);
    return logger.exportLogs(result.filePath, format);
  });

  ipcMain.handle('renderer-error', (e, errorData) => {
    logger.error(`Renderer: ${errorData.message}`, null, {
      source: 'renderer',
      stack: errorData.stack,
      filename: errorData.filename,
      lineno: errorData.lineno,
      colno: errorData.colno
    });
  });

  // ─── Service management (install/uninstall the headless Windows service) ───
  ipcMain.handle('get-kyrion-service-status', async () => {
    try {
      const nssmCheck = serviceManager.checkNssm();
      if (nssmCheck.installed && nssmCheck.path && nssmCheck.path !== 'nssm') {
        config.setSetting('NssmPath', nssmCheck.path);
      }
      const health = await kyrionService.getHealth();
      return {
        ...health,
        nssmAvailable: nssmCheck.installed,
        nssmPath: nssmCheck.path,
        serviceName: SERVICE_NAME,
      };
    } catch (err) {
      return { installed: false, running: false, nssmAvailable: false, status: null, error: err.message };
    }
  });

  ipcMain.handle('install-kyrion-service', async () => {
    try {
      const result = await kyrionService.install();
      sendServiceNotification('Installed', SERVICE_NAME, result.success, result.message);
      return result;
    } catch (err) {
      logger.error('Failed to install service', err);
      return { success: false, message: `Install failed: ${err.message}` };
    }
  });

  ipcMain.handle('uninstall-kyrion-service', async () => {
    try {
      const result = await kyrionService.uninstall();
      sendServiceNotification('Uninstalled', SERVICE_NAME, result.success, result.message);
      return result;
    } catch (err) {
      logger.error('Failed to uninstall service', err);
      return { success: false, message: `Uninstall failed: ${err.message}` };
    }
  });

  ipcMain.handle('restart-kyrion-service', async () => {
    try {
      const result = await kyrionService.restart();
      sendServiceNotification('Restarted', SERVICE_NAME, result.success, result.message);
      return result;
    } catch (err) {
      return { success: false, message: `Restart failed: ${err.message}` };
    }
  });

  // ─── Web access control (GitHub allowlist) ───
  ipcMain.handle('get-web-access', () => {
    const raw = config.getSetting('WebAllowedUsers', []);
    const users = WebPermissions.normalizeList(raw);
    return {
      clientId: config.getSetting('GithubClientId', ''),
      // Never send the secret back to the renderer; only whether one is set.
      hasClientSecret: !!config.getSetting('GithubClientSecret', ''),
      baseUrl: config.getSetting('WebBaseUrl', ''),
      bindAll: config.getSetting('ApiBindAll', false),
      port: config.getSetting('ApiPort', 7600),
      users,
      permissions: {
        screens: WebPermissions.SCREENS,
        actions: WebPermissions.ACTIONS,
        table: webPermissions.table(),
        users: Object.fromEntries(users.map(login => [login, webPermissions.forLogin(login).list()])),
      },
    };
  });

  ipcMain.handle('set-web-access', (e, data) => {
    try {
      if (data.clientId !== undefined) config.setSetting('GithubClientId', String(data.clientId).trim());
      // An empty string means "leave the stored secret alone".
      if (data.clientSecret) config.setSetting('GithubClientSecret', String(data.clientSecret).trim());
      if (data.baseUrl !== undefined) config.setSetting('WebBaseUrl', String(data.baseUrl).trim());
      if (data.bindAll !== undefined) config.setSetting('ApiBindAll', !!data.bindAll);
      logger.audit('WEB_ACCESS_SETTINGS_CHANGED', {
        targetType: 'web',
        after: { clientId: config.getSetting('GithubClientId', ''), bindAll: config.getSetting('ApiBindAll', false) },
      });
      return { success: true };
    } catch (err) {
      return { success: false, message: err.message };
    }
  });

  ipcMain.handle('add-web-user', (e, login) => {
    const name = String(login || '').trim().replace(/^@/, '');
    if (!name) return { success: false, message: 'Informe um login do GitHub' };
    if (!/^[A-Za-z0-9-]{1,39}$/.test(name)) {
      return { success: false, message: 'Login do GitHub inválido' };
    }
    const users = WebPermissions.normalizeList(config.getSetting('WebAllowedUsers', []));
    if (users.some(u => u === name.toLowerCase())) {
      return { success: false, message: 'Esse login já está na lista' };
    }
    users.push(name);
    config.setSetting('WebAllowedUsers', users);
    logger.audit('WEB_USER_ALLOWED', { targetType: 'web', target: name, after: { login: name } });
    return { success: true, users };
  });

  ipcMain.handle('remove-web-user', (e, login) => {
    const name = String(login || '').trim();
    const users = WebPermissions.normalizeList(config.getSetting('WebAllowedUsers', []))
      .filter(u => u !== name.toLowerCase());
    config.setSetting('WebAllowedUsers', users);
    const table = webPermissions.table();
    if (table && typeof table === 'object' && !Array.isArray(table)) {
      delete table[name.toLowerCase()];
      config.setSetting('WebUserPermissions', table);
    }
    // Kick the account out now rather than letting its session run its course.
    if (apiServer && apiServer.auth) apiServer.auth.revokeUser(name);
    logger.audit('WEB_USER_REVOKED', { targetType: 'web', target: name, before: { login: name } });
    return { success: true, users };
  });

  ipcMain.handle('set-web-user-permissions', (e, login, scopes) => {
    const name = String(login || '').trim().replace(/^@/, '').toLowerCase();
    if (!name) return { success: false, message: 'Informe um login do GitHub' };
    const allowed = WebPermissions.normalizeList(config.getSetting('WebAllowedUsers', []));
    if (!allowed.includes(name)) return { success: false, message: 'O login não está na lista de acesso' };
    const requested = WebPermissions.normalizeList(scopes);
    if (requested.some(scope => !WebPermissions.isValidScope(scope))) {
      return { success: false, message: 'Contém escopo desconhecido' };
    }
    const table = webPermissions.table() && typeof webPermissions.table() === 'object' && !Array.isArray(webPermissions.table())
      ? { ...webPermissions.table() }
      : {};
    table[name] = requested;
    config.setSetting('WebUserPermissions', table);
    logger.audit('WEB_USER_PERMISSIONS_CHANGED', {
      targetType: 'web', target: name, after: { login: name, scopes: requested },
    });
    return { success: true, permissions: webPermissions.summarize(name) };
  });

  ipcMain.handle('get-web-sessions', () => {
    if (!apiServer || !apiServer.auth) return { success: true, sessions: [] };
    return { success: true, sessions: apiServer.auth.listSessions() };
  });

  ipcMain.handle('start-kyrion-service', async () => kyrionService.start());
  ipcMain.handle('stop-kyrion-service', async () => kyrionService.stop());

  ipcMain.handle('get-kyrion-service-health', async () => {
    try {
      return { success: true, ...(await kyrionService.getHealth()) };
    } catch (err) {
      return { success: false, error: err.message };
    }
  });

  // Who is currently allowed to execute tasks - drives the GUI banner that
  // explains why the app itself is not running jobs.
  ipcMain.handle('get-scheduler-ownership', () => {
    const owner = readOwner();
    return {
      owner,
      selfIsOwner: !!(scheduler && scheduler.isOwner),
      role: ROLE_GUI,
      pid: process.pid,
      dataDir: paths.dataDir(),
    };
  });
}

// Global error handlers
process.on('uncaughtException', (err) => {
  console.error('Uncaught exception:', err);
  if (logger) {
    logger.error('Uncaught exception', err, { source: 'main-process' });
  }
});
process.on('unhandledRejection', (reason) => {
  console.error('Unhandled rejection:', reason);
  if (logger) {
    const err = reason instanceof Error ? reason : new Error(String(reason));
    logger.error('Unhandled rejection', err, { source: 'main-process' });
  }
});

// A second launch hands its argv to the running instance and raises its window.
app.on('second-instance', () => {
  if (mainWindow) {
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  } else {
    createWindow();
  }
});

app.whenReady().then(() => {
  try {
    initComponents();
    registerIPC();

    // Push run changes to the window rather than making it poll.
    const notifyRuns = () => {
      if (mainWindow && mainWindow.webContents && !mainWindow.webContents.isDestroyed()) {
        mainWindow.webContents.send('runs-changed', runs.active());
      }
    };
    runs.on('changed', notifyRuns);
    runs.on('progress', notifyRuns);

    createWindow();
    createTray();
    startScheduler();

    // The web interface is hosted by whichever process owns the scheduler.
    // With the service installed that is the service, so the GUI must not try
    // to bind the same port - see syncWebInterface().
    syncWebInterface();

    applyLoginItem();
  } catch (err) {
    console.error('Startup error:', err);
    if (logger) logger.error('Startup failed', err);
    dialog.showErrorBox('Κύριος Χρόνος', `Failed to start: ${err.message}`);
  }
});

// Release the execution lease on exit so the service (or a later GUI run) can
// take over immediately instead of waiting for the heartbeat to go stale.
app.on('before-quit', () => {
  isQuitting = true;
  if (scheduler) scheduler.stop();
  if (logger) logger.flush();
});

app.on('window-all-closed', () => {
  const closeToTray = config ? config.getSetting('CloseToTray', true) : true;
  if (!closeToTray || isQuitting) {
    if (scheduler) scheduler.stop();
    if (logger) {
      logger.audit('APP_CLOSED', { targetType: 'app' });
      logger.flush();
    }
    app.quit();
  }
});

app.on('activate', () => {
  if (mainWindow) { mainWindow.show(); }
  else { createWindow(); }
});
