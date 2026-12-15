// Backend falso para `npm run dev` no navegador: permite iterar no visual sem
// compilar Rust. Nunca é usado dentro do app Tauri.
import type { LogEntry, NssmOp, NssmParams, NssmService } from './types';
import type { DeviceView, FolderView, GithubActor, NetworkStatus, StFolder } from './types';
import type { CompressionOutcome, FolderHooks, NetworkInstance } from './types';
import type { SyncInput, SyncProfile, SyncRun } from './types';
import type { RetentionInput, RetentionPolicy, RetentionProfile, RetentionRun } from './types';
import type { BackupProfile, BackupProfileInput, BackupRun, CronPreview, HistoryEntry, ServiceStatus, Task, TaskInput, ToolConfig } from './types';

const now = Date.now();
const iso = (offsetMin: number) => new Date(now + offsetMin * 60_000).toISOString();

let tasks: Task[] = [
  mk('1', 'Backup MySQL diário', '0 3 * * *', 'C:\\Scripts\\backup-mysql.ps1', true),
  mk('2', 'Limpeza de temporários', '*/30 * * * *', 'C:\\Scripts\\limpa-temp.bat', true),
  mk('3', 'Relatório semanal', '15 8 * * 1-5', 'C:\\Tools\\relatorio.exe', false),
];
const history: HistoryEntry[] = [
  hist('1', 'Backup MySQL diário', 'success', -420, 'Dump concluído (1,2 GB)'),
  hist('2', 'Limpeza de temporários', 'success', -25, '312 arquivos removidos'),
  hist('2', 'Limpeza de temporários', 'error', -55, 'Acesso negado: C:\\Windows\\Temp\\x.tmp'),
  hist('3', 'Relatório semanal', 'timeout', -1440, 'timeout after 300s'),
];

let backups: BackupProfile[] = [
  bk('b1', 'ERP produção', 'mysql', ['erp', 'financeiro'], 'zip', '0 2 * * *', 'partial', 1),
  bk('b2', 'Vendas (SQL Server)', 'sqlserver', ['Vendas'], 'none', '30 1 * * *', 'partial', 0),
];
const backupRuns: BackupRun[] = [
  { id: 'r1', profileId: 'b1', profileName: 'ERP produção', startedAt: iso(-600), durationMs: 48_000, status: 'partial', totalSize: 1_288_490_188,
    results: [{ database: 'erp', success: true, message: '1.1 GB', filePath: 'D:\\Backups\\erp_20250601_020000.sql.zip', size: 1_181_116_006, remoteOnly: false, uploads: [{ targetId: 't1', target: 'sftp://nas01:22/volume1/backups', success: true, message: '', remotePath: '/volume1/backups/erp_20250601_020000.sql.zip' }] },
      { database: 'financeiro', success: true, message: '102.4 MB', filePath: 'D:\\Backups\\financeiro_20250601_020000.sql.zip', size: 107_374_182, remoteOnly: false, uploads: [{ targetId: 't1', target: 'sftp://nas01:22/volume1/backups', success: false, message: 'upload.authFailed', remotePath: null }] }] },
  { id: 'r2', profileId: 'b2', profileName: 'Vendas (SQL Server)', startedAt: iso(-690), durationMs: 9_000, status: 'partial', totalSize: 0,
    results: [{ database: 'Vendas', success: true, message: 'backup.remoteOnly', filePath: 'E:\\SQLBackup\\Vendas.bak', size: 0, remoteOnly: true, uploads: [] }] },
];

export const DEFAULT_POLICY: RetentionPolicy = {
  enabled: true, dateSource: 'metadata', datePattern: '', extensions: null,
  byAge: true, keepDays: 30, byCount: false, keepCount: 10, bySize: false, freeGb: 0,
  byWeekly: false, weeklyKeepWeeks: 8, byBiweekly: false, biweeklyKeepPeriods: 12, byMonthly: false, monthlyKeepMonths: 12, minKeep: 3,
};
let retention: RetentionProfile[] = [
  { id: 'rt1', name: 'Dumps do ERP', description: '', folderPath: 'D:\\Backups\\ERP', policy: { ...DEFAULT_POLICY, dateSource: 'names', byMonthly: true },
    cronExpression: '0 4 * * *', enabled: true, createdAt: iso(-9999), updatedAt: iso(-9999), lastRun: iso(-500), lastStatus: 'partial' },
];
const retentionRuns: RetentionRun[] = [
  { id: 'rr1', profileId: 'rt1', profileName: 'Dumps do ERP', folderPath: 'D:\\Backups\\ERP', startedAt: iso(-500), durationMs: 640, status: 'partial',
    deleted: 4, freed: 4_831_838_208, planned: 5, failed: [{ rel: 'erp_20250401.zip', message: 'Acesso negado.' }], removed: [], removedTruncated: false, error: null },
];
function retentionFromInput(i: RetentionInput, old?: RetentionProfile): RetentionProfile {
  if (!i.name.trim()) throw { code: 'error.validation', message: 'name' };
  if (!/^([a-zA-Z]:\\|\\\\|\/)./.test(i.folderPath)) throw { code: 'error.retention', message: 'retention.folderNotAbsolute' };
  const p = i.policy;
  if (p.enabled && !(p.byAge || p.byCount || (p.bySize && p.freeGb > 0) || p.byWeekly || p.byBiweekly || p.byMonthly)) throw { code: 'error.retention', message: 'retention.noCriteria' };
  return { ...i, id: old?.id ?? crypto.randomUUID(), createdAt: old?.createdAt ?? iso(0), updatedAt: iso(0), lastRun: old?.lastRun ?? null, lastStatus: old?.lastStatus ?? null };
}

let syncs: SyncProfile[] = [
  { id: 's1', name: 'Documentos → NAS', description: '', sourcePath: 'D:\\Documentos', dest: { engine: 'smb', path: '\\\\nas01\\docs', host: '', port: null, user: 'backup', tls: false, hostKey: null },
    hasPassword: true, mode: 'incremental', mirror: true, excludes: ['*.tmp', 'node_modules'], retention: { ...DEFAULT_POLICY, enabled: false },
    cronExpression: '0 */2 * * *', triggerTaskId: null, triggerOnFailure: false, watchEnabled: true, watchDebounceMs: 1500, enabled: true, createdAt: iso(-9999), updatedAt: iso(-9999), lastRun: iso(-80), lastStatus: 'success' },
  { id: 's2', name: 'Artefatos do build', description: '', sourcePath: 'C:\\Build\\out', dest: { engine: 'sftp', path: '/srv/artefatos', host: 'deploy01', port: 22, user: 'ci', tls: false, hostKey: 'SHA256:8diCqHalbGeoTKEe5LGvcB7b5X65KbEm1TKPsz5THa0' },
    hasPassword: true, mode: 'incremental', mirror: false, excludes: [], retention: { ...DEFAULT_POLICY, byAge: false, byCount: true, keepCount: 20 },
    cronExpression: '', triggerTaskId: '3', triggerOnFailure: false, watchEnabled: false, watchDebounceMs: 1500, enabled: true, createdAt: iso(-9999), updatedAt: iso(-9999), lastRun: iso(-300), lastStatus: 'partial' },
];
const syncRuns: SyncRun[] = [
  { id: 'sr1', profileId: 's1', profileName: 'Documentos → NAS', dest: '\\\\nas01\\docs', startedAt: iso(-80), durationMs: 3_400, trigger: 'schedule', status: 'success',
    copied: 12, copiedBytes: 48_234_496, deleted: 2, skipped: 1_830, totalSource: 1_842, failed: [], failedTruncated: false, retentionDeleted: 0, retentionFreed: 0, retentionError: null, error: null },
  { id: 'sr2', profileId: 's2', profileName: 'Artefatos do build', dest: 'sftp://deploy01:22/srv/artefatos', startedAt: iso(-300), durationMs: 9_100, trigger: 'task', status: 'partial',
    copied: 3, copiedBytes: 310_378_496, deleted: 0, skipped: 40, totalSource: 43, failed: [{ rel: 'app-1.4.2.msi', message: 'size mismatch' }], failedTruncated: false, retentionDeleted: 1, retentionFreed: 104_857_600, retentionError: null, error: null },
];
function syncFromInput(i: SyncInput, old?: SyncProfile): SyncProfile {
  if (!i.name.trim()) throw { code: 'error.validation', message: 'name' };
  if (!/^([a-zA-Z]:\\|\\\\|\/)./.test(i.sourcePath)) throw { code: 'error.sync', message: 'sync.sourceNotAbsolute' };
  if ((i.dest.engine === 'ftp' || i.dest.engine === 'sftp') && !i.dest.host.trim()) throw { code: 'error.sync', message: 'sync.hostRequired' };
  const { password, ...rest } = i;
  return { ...rest, id: old?.id ?? crypto.randomUUID(), hasPassword: password === undefined ? (old?.hasPassword ?? false) : password !== '',
    createdAt: old?.createdAt ?? iso(0), updatedAt: iso(0), lastRun: old?.lastRun ?? null, lastStatus: old?.lastStatus ?? null };
}

function bk(id: string, name: string, engine: BackupProfile['engine'], databases: string[], compression: BackupProfile['compression'], cron: string, last: BackupProfile['lastStatus'], uploads: number): BackupProfile {
  return {
    id, name, description: '', engine, host: engine === 'mysql' ? 'db01' : 'sql01', port: engine === 'mysql' ? 3306 : 1433, user: engine === 'mysql' ? 'backup' : 'sa',
    hasPassword: true, databases, backupPath: 'D:\\Backups', namingPattern: '{database}_{date}_{time}', compression, compressionLevel: 6,
    extraArgs: engine === 'mysql' ? ['--single-transaction', '--routines', '--triggers', '--events'] : [], sqlserverFormat: 'bak', encrypt: true,
    cronExpression: cron, enabled: true, timeoutSecs: 21600, targets: uploads ? [{ id: 't1', kind: 'sftp', host: 'nas01', port: 22, user: 'backup', hasPassword: true, path: '/volume1/backups', tls: false, hostKey: 'SHA256:8diCqHalbGeoTKEe5LGvcB7b5X65KbEm1TKPsz5THa0', enabled: true }] : [], keepLocal: true, createdAt: iso(-9999), updatedAt: iso(-9999), lastRun: iso(-600), lastStatus: last,
  };
}

function backupFromInput(input: BackupProfileInput, base?: BackupProfile): BackupProfile {
  if (!input.name.trim() || !input.host.trim() || !input.user.trim() || !input.backupPath.trim()) throw { code: 'error.validation', message: 'name' };
  if (input.engine === 'sqlserver' && input.databases.length === 0) throw { code: 'error.validation', message: 'databases' };
  preview(input.cronExpression);
  const b = base ?? bk(crypto.randomUUID(), input.name, input.engine, [], 'none', input.cronExpression, null, 0);
  const { password, targets, ...rest } = input;
  return { ...b, ...rest, targets: targets.map((x, i) => ({ id: x.id ?? `t${i}`, kind: x.kind, host: x.host, port: x.port ?? null, user: x.user, hasPassword: x.password ? true : x.password === undefined && !!b.targets.find((o) => o.id === x.id)?.hasPassword, path: x.path, tls: x.tls, hostKey: x.hostKey === '' ? null : x.hostKey ?? b.targets.find((o) => o.id === x.id)?.hostKey ?? null, enabled: x.enabled })), port: input.port ?? b.port, hasPassword: password === undefined ? b.hasPassword : password !== '', lastRun: base?.lastRun ?? null, lastStatus: base?.lastStatus ?? null } as BackupProfile;
}

let service: ServiceStatus = { name: 'KyriosChronos', state: 'notInstalled', pid: null };

function mk(id: string, name: string, cron: string, path: string, enabled: boolean): Task {
  return {
    id, name, cronExpression: cron, scriptPath: path, enabled,
    scriptKind: path.endsWith('.ps1') ? 'ps1' : path.endsWith('.bat') ? 'bat' : 'exe',
    arguments: [], workingDirectory: null, description: '', timeoutSecs: 300, createdAt: iso(-9999), updatedAt: iso(-9999),
  };
}
function hist(taskId: string, taskName: string, status: HistoryEntry['status'], at: number, message: string): HistoryEntry {
  return { id: crypto.randomUUID(), taskId, taskName, startedAt: iso(at), durationMs: 1800 + Math.abs(at) * 7, status, exitCode: status === 'success' ? 0 : 1, message, stdout: '', stderr: '' };
}

function preview(expression: string): CronPreview {
  const parts = expression.trim().split(/\s+/);
  if (parts.length !== 5) throw { code: 'error.invalidCron', message: 'esperados 5 campos' };
  const [m, h] = parts;
  const description: CronPreview['description'] =
    /^\d+$/.test(m) && /^\d+$/.test(h) && parts.slice(2).every((p) => p === '*')
      ? { kind: 'dailyAt', hour: +h, minute: +m }
      : m.startsWith('*/') && parts.slice(1).every((p) => p === '*')
        ? { kind: 'everyNMinutes', n: +m.slice(2) }
        : { kind: 'custom', expression: parts.join(' ') };
  return { description, nextRuns: [60, 120, 180].map((x) => iso(x)) };
}

function fromInput(input: TaskInput, base?: Task): Task {
  if (!input.name.trim() || !input.scriptPath.trim()) throw { code: 'error.validation', message: 'name' };
  preview(input.cronExpression);
  return { ...mk(base?.id ?? crypto.randomUUID(), input.name, input.cronExpression, input.scriptPath, input.enabled), ...input, workingDirectory: input.workingDirectory ?? null, timeoutSecs: input.timeoutSecs ?? 300 } as Task;
}

let updateState = { status: 'idle', current: '2.0.0', version: '', notes: '', percent: 0, reason: '' };
let mockToolConfig: ToolConfig = { mysqldump: '', sqlpackage: '', sevenZip: '' };
let windowPrefs = { closeToTray: true, autostart: false };

// ─── Serviços NSSM (prévia) ───
const nssmParams = (application: string, parameters = '', startup: NssmParams['startup'] = 'automatic'): NssmParams => ({ application, parameters, directory: '', displayName: '', description: '', stdout: '', stderr: '', startup });
let nssmServices: NssmService[] = [
  { name: 'nginx', state: 'running', params: { ...nssmParams('C:\\nginx\\nginx.exe', '-p C:\\nginx'), directory: 'C:\\nginx', displayName: 'Nginx', description: 'Proxy reverso do ERP' } },
  { name: 'php-cgi', state: 'stopped', params: nssmParams('C:\\php\\php-cgi.exe', '-b 127.0.0.1:9000', 'manual') },
];
function nssmApply(op: NssmOp): NssmService | null {
  if (!/^[A-Za-z0-9_.-][A-Za-z0-9 _.-]{0,199}$/.test(op.name)) throw { code: 'error.services', message: 'services.invalidName' };
  if (op.name.toLowerCase() === 'kyrioschronos') throw { code: 'error.services', message: 'services.protected' };
  const cur = nssmServices.find((s) => s.name === op.name);
  const put = (s: NssmService) => { nssmServices = [...nssmServices.filter((x) => x.name !== s.name), s].sort((a, b) => a.name.localeCompare(b.name)); return s; };
  switch (op.op) {
    case 'install': case 'update':
      if (!/^([A-Za-z]:\\|\\\\)/.test(op.params.application)) throw { code: 'error.services', message: 'services.applicationNotAbsolute' };
      return put({ name: op.name, state: cur?.state ?? 'stopped', params: op.params });
    case 'remove': nssmServices = nssmServices.filter((x) => x.name !== op.name); return null;
    default: return put({ ...cur!, state: op.op === 'stop' ? 'stopped' : 'running' });
  }
}

// ─── Logs (prévia) ───
const mockLogs: LogEntry[] = [
  { ts: iso(-2), level: 'INFO', target: 'kyrios_core::scheduler', message: 'execução concluída', source: 'service', pid: 4242, fields: { task: 'Backup ERP', status: 'success', ms: '8123' } },
  { ts: iso(-15), level: 'WARN', target: 'kyrios_core::sync::run', message: 'arquivo em uso, tentará de novo', source: 'service', pid: 4242, fields: { profile: 'Documentos → NAS', rel: 'planilha.xlsx' } },
  { ts: iso(-50), level: 'ERROR', target: 'kyrios_core::backup', message: 'backup falhou', source: 'service', pid: 4242, fields: { profile: 'ERP produção', error: '1045 Access denied' } },
  { ts: iso(-70), level: 'INFO', target: 'audit', message: 'dispositivo autorizado na rede', source: 'gui', pid: 1, fields: { actor: 'ana#1001', device: 'MFZWI3D-…' } },
  { ts: iso(-3000), level: 'INFO', target: 'kyrios_chronos_lib', message: 'janela aberta', source: 'gui', pid: 1 },
];

// ─── Rede (prévia) ───
const ME = 'O3EYZX7-VLYIYE3-U7Q73UO-UBCVXMO-TIUWMOQ-OTRN52Q-4YRUUCA-RAKU5A3';
export const MOCK_PEER = 'MFZWI3D-BONSGYC-YLTMRWG-C43ENR5-QXGZDMM-FZWI3DP-BONSGYY-LTMRWAD';
let net: NetworkStatus = { installed: true, running: true, generated: true, path: 'C:\\ProgramData\\chocolatey\\bin\\syncthing.exe', version: { major: 2, minor: 1, patch: 4, text: '2.1.4' }, home: 'C:\\ProgramData\\KyriosChronos\\syncthing', port: 8384, deviceId: ME, reason: null };
let netActor: GithubActor | null = null;
function stFolder(id: string, label: string, path: string, devices: string[]): StFolder {
  return { id, label, path, type: 'sendreceive', devices: devices.map((deviceID) => ({ deviceID })), fsWatcherEnabled: true, rescanIntervalS: 3600, ignorePerms: false, syncOwnership: false, sendOwnership: false, syncXattrs: false, sendXattrs: false, versioning: { type: '', params: {} } };
}
let netFolders: FolderView[] = [
  { folder: stFolder('docs-fin', 'Financeiro', 'D:\\Dados\\Financeiro', [ME, MOCK_PEER]), authorized: true, completion: 100, state: 'idle' },
  { folder: stFolder('fotos', 'Fotos', 'D:\\Fotos', [ME]), authorized: true, completion: 62.5, state: 'syncing' },
];
let netDevices: DeviceView[] = [
  { device: { deviceID: ME, name: 'SRV01' }, authorized: false, auth: null, connected: false, lastSeen: '', isSelf: true },
  { device: { deviceID: MOCK_PEER, name: 'Notebook' }, authorized: true, auth: { deviceID: MOCK_PEER, githubId: 1001, githubLogin: 'ana', name: 'Notebook', authorizedBy: 'ana#1001', authorizedAt: iso(-3000) }, connected: true, lastSeen: iso(-1), isSelf: false },
];
let netIgnores: Record<string, string[]> = { 'docs-fin': ['*.tmp'] };
const netErr = (message: string) => ({ code: 'error.network', message });
const LOCAL_PEER = 'CR3RMNA-6ZVB4MX-P2LKEGR-SQSM5ZM-BSTNPAA-2LQTNLV-WNDB7VO-OCBGRA4';
let netInstances: NetworkInstance[] = [
  { id: 'default', name: 'Local', home: 'C:\\ProgramData\\KyriosChronos\\syncthing', deviceId: ME, running: true, port: 8384, isDefault: true },
  { id: 'hd-externo', name: 'HD Externo', home: 'C:\\ProgramData\\KyriosChronos\\syncthing-hd-externo', deviceId: LOCAL_PEER, running: false, port: null, isDefault: false },
];
let netHooks: Record<string, FolderHooks> = {
  'docs-fin': { preTaskId: '', preBlocks: false, postTaskId: '', compression: { mode: 'none', level: 5, archivePath: '', extensions: [], excludes: [], minSizeBytes: 0 } },
};
const okOutcome = (o: Partial<CompressionOutcome>): CompressionOutcome => ({ ok: true, mode: 'archive', reason: null, detail: null, file: null, added: 0, updated: 0, removed: 0, bytesBefore: 0, bytesAfter: 0, failed: [], ...o });
function mockSaveHooks(id: string, h: FolderHooks): FolderHooks {
  const folder = netFolders.find((f) => f.folder.id === id);
  if (!folder) throw netErr('network.folderNotFound');
  for (const t of [h.preTaskId, h.postTaskId]) if (t && !tasks.some((x) => x.id === t)) throw netErr('network.hookTaskNotFound');
  const c = h.compression;
  if (c.mode === 'archive') {
    if (!c.archivePath) throw netErr('network.compression.archivePathRequired');
    const norm = (p: string) => p.replace(/[\\/]+$/, '').toLowerCase();
    if (norm(c.archivePath).startsWith(norm(folder.folder.path) + '\\')) throw netErr('network.compression.archiveInsideFolder');
  }
  const saved = { ...h, preBlocks: h.preTaskId ? h.preBlocks : false };
  netHooks = { ...netHooks, [id]: saved };
  return saved;
}

export async function mockBackend<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  await new Promise((r) => setTimeout(r, 120));
  const id = args.id as string;
  const result: unknown = (() => {
    switch (cmd) {
      case 'update_state': return updateState;
      case 'update_check': updateState = { ...updateState, status: 'available', version: '2.1.0', notes: 'Correções no sincronismo.', reason: '' }; return updateState;
      case 'update_install': updateState = { ...updateState, status: 'ready', percent: 100 }; return updateState;
      case 'set_tray_labels': return undefined;
      case 'get_window_prefs': return windowPrefs;
      case 'set_window_prefs': windowPrefs = { ...(args.prefs as typeof windowPrefs) }; return windowPrefs;
      case 'nssm_status': return { installed: true, path: 'C:\\ProgramData\\chocolatey\\bin\\nssm.exe', version: '2.24-101' };
      case 'nssm_list': return nssmServices;
      case 'nssm_apply': return nssmApply(args.op as NssmOp);
      case 'read_logs': {
        const kind = args.kind as string;
        const since = Date.now() - ((args.days as number) ?? 7) * 86_400_000;
        return mockLogs.filter((e) => Date.parse(e.ts) >= since && (kind === 'audit' ? e.target === 'audit' : e.target !== 'audit' && (kind === 'app' || e.level === 'ERROR' || e.level === 'WARN')));
      }
      case 'export_logs': return `C:\\ProgramData\\KyriosChronos\\logs\\exports\\kyrios-${args.kind}-20261214-101500.${args.format}`;
      case 'network_status': return net;
      case 'network_start': { const was = net.running; net = { ...net, running: true, port: 8384, deviceId: ME }; return was; }
      case 'network_stop': net = { ...net, running: false, port: null }; return true;
      case 'network_overview':
        if (!net.running) throw netErr('network.notRunning');
        return { deviceID: ME, version: 'v2.1.4', os: 'windows', arch: 'amd64', uptimeSecs: 93_784, inRate: 12_800, outRate: 2_048, inBytes: 734_003_200, outBytes: 52_428_800, localFiles: 18_402, localDirs: 1_204, localBytes: 48_318_382_080, listenersOk: 3, listenersTotal: 3, discoveryEnabled: true, discoveryOk: 4, discoveryTotal: 5, connections: 1 };
      case 'network_folders': if (!net.running) throw netErr('network.notRunning'); return netFolders;
      case 'network_save_folder': {
        const f = args.folder as StFolder;
        if (!f.id) throw netErr('network.folderNeedsId');
        if (!/^([A-Za-z]:\\|\/)/.test(f.path)) throw netErr('network.folderPathNotAbsolute');
        const blocked = f.devices.map((d) => d.deviceID).filter((d) => d !== ME && !netDevices.some((x) => x.device.deviceID === d && x.authorized));
        if (blocked.length) throw netErr(`network.deviceNotAuthorized|${blocked.join(', ')}`);
        const v: FolderView = { folder: f, authorized: true, completion: 100, state: 'idle' };
        netFolders = netFolders.some((x) => x.folder.id === f.id) ? netFolders.map((x) => (x.folder.id === f.id ? v : x)) : [...netFolders, v];
        return f;
      }
      case 'network_delete_folder': netFolders = netFolders.filter((x) => x.folder.id !== id); return undefined;
      case 'network_rescan': return undefined;
      case 'network_ignores': return netIgnores[id] ?? [];
      case 'network_save_ignores': netIgnores = { ...netIgnores, [id]: args.lines as string[] }; return undefined;
      case 'network_devices': return netDevices;
      case 'network_identity': return netActor;
      case 'network_login_start': return { deviceCode: 'dc', userCode: 'ABCD-1234', verificationUri: 'https://github.com/login/device', expiresIn: 900, interval: 1 };
      case 'network_login_poll': netActor = { githubId: 1001, githubLogin: 'ana', githubName: 'Ana', githubAvatar: '' }; return { status: 'done', actor: netActor };
      case 'network_logout': netActor = null; return undefined;
      case 'network_authorize': {
        if (!netActor) throw netErr('network.loginRequired');
        const dev = (args.deviceId as string).trim().toUpperCase();
        if (!/^[A-Z2-7]{7}(-[A-Z2-7]{7}){7}$/.test(dev)) throw netErr('network.invalidDeviceId');
        const auth = { deviceID: dev, githubId: netActor.githubId, githubLogin: netActor.githubLogin, name: args.name as string, authorizedBy: `${netActor.githubLogin}#${netActor.githubId}`, authorizedAt: iso(0) };
        netDevices = [...netDevices.filter((d) => d.device.deviceID !== dev), { device: { deviceID: dev, name: auth.name }, authorized: true, auth, connected: false, lastSeen: '', isSelf: false }];
        return auth;
      }
      case 'network_install': net = { ...net, installed: true, reason: null }; return net;
      case 'network_instances': return netInstances;
      case 'network_create_instance': {
        const name = (args.name as string).trim();
        const slug = name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
        if (!slug) throw netErr('network.instanceNeedsName');
        if (slug === 'default' || netInstances.some((i) => i.id === slug)) throw netErr('network.instanceExists');
        const inst: NetworkInstance = { id: slug, name, home: `C:\\ProgramData\\KyriosChronos\\syncthing-${slug}`, deviceId: LOCAL_PEER, running: false, port: null, isDefault: false };
        netInstances = [...netInstances, inst];
        return inst;
      }
      case 'network_remove_instance':
        if (id === 'default') throw netErr('network.cannotRemoveDefault');
        netInstances = netInstances.filter((i) => i.id !== id); return undefined;
      case 'network_start_instance': case 'network_stop_instance': {
        const on = cmd === 'network_start_instance';
        netInstances = netInstances.map((i) => (i.id === id ? { ...i, running: on, port: on ? 8385 : null } : i)); return false;
      }
      case 'network_folder_hooks': return netHooks;
      case 'network_save_folder_hooks': return mockSaveHooks(id, args.hooks as FolderHooks);
      case 'network_compress_folder': {
        const c = netHooks[id]?.compression;
        if (!c || c.mode === 'none') throw netErr('network.compression.off');
        return okOutcome({ mode: c.mode, added: 12, removed: 1 });
      }
      case 'network_restore_folder': return okOutcome({ added: 12 });
      case 'network_resume_folder': netFolders = netFolders.map((f) => (f.folder.id === id ? { ...f, folder: { ...f.folder, paused: false } } : f)); return undefined;
      case 'network_revoke': netDevices = netDevices.filter((d) => d.device.deviceID !== args.deviceId); return undefined;
      case 'list_tasks': return [...tasks].sort((a, b) => a.name.localeCompare(b.name));
      case 'create_task': { const t = fromInput(args.input as TaskInput); tasks.push(t); return t; }
      case 'update_task': { const t = fromInput(args.input as TaskInput, tasks.find((x) => x.id === id)); tasks = tasks.map((x) => (x.id === id ? t : x)); return t; }
      case 'delete_task': tasks = tasks.filter((t) => t.id !== id); return undefined;
      case 'set_task_enabled': { const t = tasks.find((x) => x.id === id)!; t.enabled = args.enabled as boolean; return t; }
      case 'run_task_now': { const t = tasks.find((x) => x.id === id)!; const h = hist(t.id, t.name, 'success', 0, 'ok (prévia)'); history.unshift(h); return h; }
      case 'list_history': return history.slice(0, (args.limit as number) ?? 200);
      case 'dashboard_stats': return { totalTasks: tasks.length, activeTasks: tasks.filter((t) => t.enabled).length, successToday: history.filter((h) => h.status === 'success').length, errorsToday: history.filter((h) => h.status !== 'success').length };
      case 'legacy_report': return { tasksImported: 3, historyImported: 4, tasksInvalidCron: [], tasksNssm: ['Relatório semanal'], pendingBackupProfiles: 0, pendingSyncProfiles: 1, pendingRetentionProfiles: 0, backupsImported: 2, backupHistoryImported: 14, backupsNssm: [], backupsWithUploads: ['ERP produção'] };
      case 'scheduler_status': return service.state === 'running'
        ? { thisWindowOwns: false, owner: { pid: 4242, role: 'service', host: 'SRV01', ts: Date.now() } }
        : { thisWindowOwns: true, owner: { pid: 1, role: 'gui', host: 'SRV01', ts: Date.now() } };
      case 'service_status': return service;
      case 'service_control': {
        const a = args.action as string;
        service = { ...service, state: a === 'uninstall' ? 'notInstalled' : a === 'stop' ? 'stopped' : 'running', pid: a === 'install' || a === 'start' ? 4242 : null };
        return service;
      }
      case 'list_sync_profiles': return [...syncs].sort((a, b) => a.name.localeCompare(b.name));
      case 'create_sync_profile': { const p = syncFromInput(args.input as SyncInput); syncs.push(p); return p; }
      case 'update_sync_profile': { const p = syncFromInput(args.input as SyncInput, syncs.find((x) => x.id === id)); syncs = syncs.map((x) => (x.id === id ? p : x)); return p; }
      case 'delete_sync_profile': syncs = syncs.filter((p) => p.id !== id); return undefined;
      case 'set_sync_enabled': { const p = syncs.find((x) => x.id === id)!; p.enabled = args.enabled as boolean; return p; }
      case 'run_sync_now': {
        const p = syncs.find((x) => x.id === id)!;
        const r: SyncRun = { ...syncRuns[0], id: crypto.randomUUID(), profileId: p.id, profileName: p.name, startedAt: iso(0), trigger: 'manual', copied: 3, deleted: p.mirror ? 1 : 0 };
        p.lastRun = r.startedAt; p.lastStatus = r.status; syncRuns.unshift(r); return r;
      }
      case 'preview_sync': {
        const p = syncs.find((x) => x.id === id)!;
        return {
          plan: { copy: [{ rel: 'contratos/2025/acordo.pdf', reason: 'new', size: 2_097_152, mtimeMs: now }, { rel: 'planilha.xlsx', reason: 'changed', size: 524_288, mtimeMs: now }],
            delete: p.mirror ? [{ rel: 'rascunho-antigo.docx', size: 40_960, mtimeMs: now - 9e8 }] : [], skipped: 1_830, totalSource: 1_832, totalBytes: 9_663_676_416, copyBytes: 2_621_440 },
          retention: p.retention.enabled ? [{ rel: 'app-1.0.0.msi', folder: '', reason: 'count', detail: '>20', date: null, size: 104_857_600 }] : [],
          retentionBytes: p.retention.enabled ? 104_857_600 : 0,
        };
      }
      case 'sync_history': return syncRuns.slice(0, (args.limit as number) ?? 200);
      case 'test_sync_destination': { const d = args.dest as { engine: string; host: string; path: string }; if (d.engine !== 'local' && d.engine !== 'smb' && !d.host) throw { code: 'error.sync', message: 'sync.hostRequired' }; return { detail: d.path || '/', hostKey: d.engine === 'sftp' ? 'SHA256:8diCqHalbGeoTKEe5LGvcB7b5X65KbEm1TKPsz5THa0' : null }; }
      case 'list_retention_profiles': return [...retention].sort((a, b) => a.name.localeCompare(b.name));
      case 'create_retention_profile': { const r = retentionFromInput(args.input as RetentionInput); retention.push(r); return r; }
      case 'update_retention_profile': { const r = retentionFromInput(args.input as RetentionInput, retention.find((x) => x.id === id)); retention = retention.map((x) => (x.id === id ? r : x)); return r; }
      case 'delete_retention_profile': retention = retention.filter((r) => r.id !== id); return undefined;
      case 'set_retention_enabled': { const r = retention.find((x) => x.id === id)!; r.enabled = args.enabled as boolean; return r; }
      case 'run_retention_now': {
        const p = retention.find((x) => x.id === id)!;
        const r: RetentionRun = { id: crypto.randomUUID(), profileId: p.id, profileName: p.name, folderPath: p.folderPath, startedAt: iso(0), durationMs: 310, status: 'success',
          deleted: 2, freed: 2_147_483_648, planned: 2, failed: [], removed: [], removedTruncated: false, error: null };
        p.lastRun = r.startedAt; p.lastStatus = r.status; retentionRuns.unshift(r); return r;
      }
      case 'retention_history': return retentionRuns.slice(0, (args.limit as number) ?? 200);
      case 'preview_retention': return {
        delete: [
          { rel: 'erp_20250301.zip', folder: '', reason: 'age', detail: '92d', date: '2025-03-01', size: 1_073_741_824 },
          { rel: 'erp_20250302.zip', folder: '', reason: 'age', detail: '91d', date: '2025-03-02', size: 1_073_741_824 },
        ],
        kept: [{ rel: 'erp_20250331.zip', folder: '', reason: 'monthly', detail: '2025-03', date: '2025-03-31', size: 1_073_741_824 }],
        totalFiles: 40, totalSnapshots: 40, deleteBytes: 2_147_483_648, minKeep: 3, extensions: ['.7z', '.zip'],
      };
      case 'analyze_retention_folder': return {
        totalFiles: 40, totalBytes: 42_949_672_960,
        folders: [{ rel: '', isRoot: true, totalFiles: 40, totalBytes: 42_949_672_960, withDates: 40, dateIsh: 1, pattern: 'datedFiles', medianGapDays: 1, ignored: [] }],
        suggested: { ...DEFAULT_POLICY, keepDays: 7, byCount: true, keepCount: 11, minKeep: 3 },
      };
      case 'list_backup_profiles': return [...backups].sort((a, b) => a.name.localeCompare(b.name));
      case 'create_backup_profile': { const b = backupFromInput(args.input as BackupProfileInput); backups.push(b); return b; }
      case 'update_backup_profile': { const b = backupFromInput(args.input as BackupProfileInput, backups.find((x) => x.id === id)); backups = backups.map((x) => (x.id === id ? b : x)); return b; }
      case 'delete_backup_profile': backups = backups.filter((b) => b.id !== id); return undefined;
      case 'set_backup_enabled': { const b = backups.find((x) => x.id === id)!; b.enabled = args.enabled as boolean; return b; }
      case 'run_backup_now': {
        const b = backups.find((x) => x.id === id)!;
        const r: BackupRun = { id: crypto.randomUUID(), profileId: b.id, profileName: b.name, startedAt: iso(0), durationMs: 2100, status: 'success', totalSize: 52_428_800,
          results: b.databases.map((d) => ({ database: d, success: true, message: '50.0 MB', filePath: `${b.backupPath}\\${d}.sql`, size: 52_428_800, remoteOnly: false, uploads: [] })) };
        b.lastRun = r.startedAt; b.lastStatus = r.status; backupRuns.unshift(r); return r;
      }
      case 'backup_history': return backupRuns.slice(0, (args.limit as number) ?? 200);
      case 'test_backup_connection': return 'MariaDB 10.11.6 (prévia)';
      case 'list_backup_databases': return ['erp', 'financeiro', 'estoque', 'rh'];
      case 'test_upload_target': { const tg = args.target as { kind: string; host: string }; if (tg.kind !== 'smb' && !tg.host) throw { code: 'error.backupConnection', message: 'upload.authFailed' }; return { detail: '/volume1/backups', hostKey: tg.kind === 'sftp' ? 'SHA256:8diCqHalbGeoTKEe5LGvcB7b5X65KbEm1TKPsz5THa0' : null }; }
      case 'backup_tool_config': return { ...mockToolConfig };
      case 'set_backup_tool_config': {
        const c = (args as { config: ToolConfig }).config;
        if (c.mysqldump && !/mysqldump(\.exe)?$/i.test(c.mysqldump)) throw { code: 'error.backupConnection', message: 'tool.pathInvalid|mysqldump' };
        mockToolConfig = { ...c };
        return { mysqldump: c.mysqldump || 'C:\\Program Files\\MariaDB 10.11\\bin\\mysqldump.exe', sqlpackage: c.sqlpackage || null, sevenZip: c.sevenZip || 'C:\\Program Files\\7-Zip\\7z.exe' };
      }
      case 'log_renderer_error': return undefined as T;
      case 'backup_tools': return { mysqldump: 'C:\\Program Files\\MariaDB 10.11\\bin\\mysqldump.exe', sqlpackage: null, sevenZip: 'C:\\Program Files\\7-Zip\\7z.exe' };
      case 'cron_preview': return preview(args.expression as string);
      default: throw { code: 'error.unknown', message: `comando desconhecido: ${cmd}` };
    }
  })();
  return result as T;
}
