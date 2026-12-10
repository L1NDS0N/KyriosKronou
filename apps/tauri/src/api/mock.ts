// Backend falso para `npm run dev` no navegador: permite iterar no visual sem
// compilar Rust. Nunca é usado dentro do app Tauri.
import type { CronPreview, HistoryEntry, ServiceStatus, Task, TaskInput } from './types';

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
      case 'legacy_report': return { tasksImported: 3, historyImported: 4, tasksInvalidCron: [], tasksNssm: ['Relatório semanal'], pendingBackupProfiles: 2, pendingSyncProfiles: 1, pendingRetentionProfiles: 0 };
      case 'scheduler_status': return service.state === 'running'
        ? { thisWindowOwns: false, owner: { pid: 4242, role: 'service', host: 'SRV01', ts: Date.now() } }
        : { thisWindowOwns: true, owner: { pid: 1, role: 'gui', host: 'SRV01', ts: Date.now() } };
      case 'service_status': return service;
      case 'service_control': {
        const a = args.action as string;
        service = { ...service, state: a === 'uninstall' ? 'notInstalled' : a === 'stop' ? 'stopped' : 'running', pid: a === 'install' || a === 'start' ? 4242 : null };
        return service;
      }
      case 'cron_preview': return preview(args.expression as string);
      default: throw { code: 'error.unknown', message: `comando desconhecido: ${cmd}` };
    }
  })();
  return result as T;
}
