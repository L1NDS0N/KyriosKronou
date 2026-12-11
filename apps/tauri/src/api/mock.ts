// Backend falso para `npm run dev` no navegador: permite iterar no visual sem
// compilar Rust. Nunca é usado dentro do app Tauri.
import type { BackupProfile, BackupProfileInput, BackupRun, CronPreview, HistoryEntry, ServiceStatus, Task, TaskInput } from './types';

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

export async function mockBackend<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  await new Promise((r) => setTimeout(r, 120));
  const id = args.id as string;
  const result: unknown = (() => {
    switch (cmd) {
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
      case 'backup_tools': return { mysqldump: 'C:\\Program Files\\MariaDB 10.11\\bin\\mysqldump.exe', sqlpackage: null, sevenZip: 'C:\\Program Files\\7-Zip\\7z.exe' };
      case 'cron_preview': return preview(args.expression as string);
      default: throw { code: 'error.unknown', message: `comando desconhecido: ${cmd}` };
    }
  })();
  return result as T;
}
