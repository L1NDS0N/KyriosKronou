// Transporte do painel web: os mesmos comandos do `client.ts`, por HTTP.
// Só o `client.ts` usa este módulo. Cada comando vira uma rota do
// `kyrios-web`; o que não tem rota é da janela e é recusado aqui mesmo.
import type { ApiError, WebMe } from './types';

type Args = Record<string, unknown>;
type Method = 'GET' | 'POST' | 'PUT' | 'DELETE';
export interface Target { method: Method; path: string; body?: unknown }

const enc = encodeURIComponent;
const qs = (q: Record<string, unknown>) => {
  const p = Object.entries(q).filter(([, v]) => v !== undefined && v !== null).map(([k, v]) => `${enc(k)}=${enc(String(v))}`);
  return p.length ? `?${p.join('&')}` : '';
};
const get = (path: string): Target => ({ method: 'GET', path });
const post = (path: string, body?: unknown): Target => ({ method: 'POST', path, body: body ?? {} });
const put = (path: string, body: unknown): Target => ({ method: 'PUT', path, body });
const del = (path: string): Target => ({ method: 'DELETE', path });

/** Comando → rota. Ids sempre codificados: nunca viram outro caminho. */
const ROUTES: Record<string, (a: Args) => Target> = {
  list_tasks: () => get('/api/tasks'),
  create_task: (a) => post('/api/tasks', a.input),
  update_task: (a) => put(`/api/tasks/${enc(String(a.id))}`, a.input),
  delete_task: (a) => del(`/api/tasks/${enc(String(a.id))}`),
  set_task_enabled: (a) => post(`/api/tasks/${enc(String(a.id))}/enabled`, { enabled: a.enabled }),
  run_task_now: (a) => post(`/api/tasks/${enc(String(a.id))}/run`),
  list_history: (a) => get(`/api/history${qs({ limit: a.limit, task: a.taskId })}`),
  dashboard_stats: () => get('/api/dashboard'),
  cron_preview: (a) => get(`/api/cron/preview${qs({ expression: a.expression, count: a.count })}`),
  scheduler_status: () => get('/api/scheduler'),
  legacy_report: () => get('/api/legacy'),
  list_backup_profiles: () => get('/api/backups'),
  create_backup_profile: (a) => post('/api/backups', a.input),
  update_backup_profile: (a) => put(`/api/backups/${enc(String(a.id))}`, a.input),
  delete_backup_profile: (a) => del(`/api/backups/${enc(String(a.id))}`),
  set_backup_enabled: (a) => post(`/api/backups/${enc(String(a.id))}/enabled`, { enabled: a.enabled }),
  run_backup_now: (a) => post(`/api/backups/${enc(String(a.id))}/run`),
  backup_history: (a) => get(`/api/backups/history${qs({ limit: a.limit })}`),
  test_backup_connection: (a) => post('/api/backups/test-connection', { conn: a.conn }),
  list_backup_databases: (a) => post('/api/backups/databases', { conn: a.conn }),
  backup_tools: () => get('/api/backups/tools'),
  test_upload_target: (a) => post('/api/backups/test-target', { target: a.target, profileId: a.profileId }),
  memory_config: () => get('/api/memory/config'),
  save_memory_config: (a) => put('/api/memory/config', a.config),
  memory_status: () => get('/api/memory/status'),
  memory_history: (a) => get(`/api/memory/history${qs({ limit: a.limit })}`),
  request_memory_cleanup: () => post('/api/memory/run'),
  list_retention_profiles: () => get('/api/retention'),
  create_retention_profile: (a) => post('/api/retention', a.input),
  update_retention_profile: (a) => put(`/api/retention/${enc(String(a.id))}`, a.input),
  delete_retention_profile: (a) => del(`/api/retention/${enc(String(a.id))}`),
  set_retention_enabled: (a) => post(`/api/retention/${enc(String(a.id))}/enabled`, { enabled: a.enabled }),
  run_retention_now: (a) => post(`/api/retention/${enc(String(a.id))}/run`),
  preview_retention: (a) => post('/api/retention/preview', { folder: a.folder, policy: a.policy }),
  analyze_retention_folder: (a) => post('/api/retention/analyze', { folder: a.folder, policy: a.policy }),
  retention_history: (a) => get(`/api/retention/history${qs({ limit: a.limit })}`),
  list_sync_profiles: () => get('/api/sync'),
  create_sync_profile: (a) => post('/api/sync', a.input),
  update_sync_profile: (a) => put(`/api/sync/${enc(String(a.id))}`, a.input),
  delete_sync_profile: (a) => del(`/api/sync/${enc(String(a.id))}`),
  set_sync_enabled: (a) => post(`/api/sync/${enc(String(a.id))}/enabled`, { enabled: a.enabled }),
  run_sync_now: (a) => post(`/api/sync/${enc(String(a.id))}/run`),
  preview_sync: (a) => get(`/api/sync/${enc(String(a.id))}/preview`),
  sync_history: (a) => get(`/api/sync/history${qs({ limit: a.limit })}`),
  test_sync_destination: (a) => post('/api/sync/test-destination', { dest: a.dest, password: a.password, profileId: a.profileId }),
  read_logs: (a) => get(`/api/logs${qs({ kind: a.kind, days: a.days, limit: a.limit })}`),
  network_status: () => get('/api/network/status'),
  network_start: () => post('/api/network/daemon/start'),
  network_stop: () => post('/api/network/daemon/stop'),
  network_overview: () => get('/api/network/overview'),
  network_folders: () => get('/api/network/folders'),
  network_save_folder: (a) => post('/api/network/folders', { folder: a.folder }),
  network_delete_folder: (a) => del(`/api/network/folders/${enc(String(a.id))}`),
  network_rescan: (a) => post(`/api/network/folders/${enc(String(a.id))}/rescan`),
  network_ignores: (a) => get(`/api/network/folders/${enc(String(a.id))}/ignores`),
  network_save_ignores: (a) => put(`/api/network/folders/${enc(String(a.id))}/ignores`, { lines: a.lines }),
  network_devices: () => get('/api/network/devices'),
  network_identity: () => get('/api/network/identity'),
  network_authorize: (a) => post(`/api/network/devices/${enc(String(a.deviceId))}/authorize`, { name: a.name }),
  network_revoke: (a) => del(`/api/network/devices/${enc(String(a.deviceId))}/authorize`),
  network_resume_folder: (a) => post(`/api/network/folders/${enc(String(a.id))}/resume`),
  network_compress_folder: (a) => post(`/api/network/folders/${enc(String(a.id))}/compress`),
  network_restore_folder: (a) => post(`/api/network/folders/${enc(String(a.id))}/restore`),
  network_folder_hooks: () => get('/api/network/hooks'),
  network_save_folder_hooks: (a) => put(`/api/network/hooks/${enc(String(a.id))}`, { hooks: a.hooks }),
  network_instances: () => get('/api/network/instances'),
  network_create_instance: (a) => post('/api/network/instances', { name: a.name }),
  network_remove_instance: (a) => del(`/api/network/instances/${enc(String(a.id))}`),
  network_start_instance: (a) => post(`/api/network/instances/${enc(String(a.id))}/start`),
  network_stop_instance: (a) => post(`/api/network/instances/${enc(String(a.id))}/stop`),
  // Execuções ao vivo e agenda: leitura, filtrada no servidor pelo tipo.
  active_runs: () => get('/api/runs/active'),
  recent_runs: () => get('/api/runs/recent'),
  run_detail: (a) => get(`/api/runs/${enc(String(a.runId))}${qs({ since: a.sinceSeq })}`),
  run_for_target: (a) => get(`/api/runs/target/${enc(String(a.targetId))}`),
  get_calendar: (a) => get(`/api/calendar${qs({ from: a.from, to: a.to, includeDisabled: a.includeDisabled })}`),
  check_schedule_conflicts: (a) => post('/api/schedule/conflicts', { expression: a.expression, exclude: a.exclude, pending: a.pending }),
  backup_history_stats: (a) => get(`/api/backups/stats${qs({ profile: a.profileId })}`),
  log_renderer_error: (a) => post('/api/renderer-error', { message: a.message, stack: a.stack, source: a.source }),
  nssm_status: () => get('/api/services/status'),
  nssm_list: () => get('/api/services'),
  metrics_current: () => get('/api/metrics'),
  metrics_history: (a) => get(`/api/metrics/history${qs({ limit: a.limit })}`),
  web_me: () => get('/api/me'),
  web_login_start: () => post('/auth/device/start'),
  web_login_poll: (a) => post('/auth/device/poll', { handle: a.handle }),
  web_logout: () => post('/auth/logout'),
};

/** Sem rota: só existe na janela (UAC, diálogo nativo, Explorer, arquivo
 *  que o serviço executaria, bandeja...). A tela esconde o botão na web; o
 *  servidor recusa de novo (`web.desktopOnly`) se alguém chamar direto. */
export function webRoute(cmd: string, args: Args = {}): Target | null {
  const f = ROUTES[cmd];
  return f ? f(args) : null;
}

let csrf = '';
/** Avisado quando a sessão cai (401): a tela volta para o login. */
export const UNAUTHORIZED_EVENT = 'kyrios:web-unauthorized';

export async function webCall<T>(cmd: string, args: Args = {}): Promise<T> {
  const target = webRoute(cmd, args);
  if (!target) throw { code: 'web.desktopOnly', message: cmd } satisfies ApiError;
  const headers: Record<string, string> = { Accept: 'application/json' };
  if (target.method !== 'GET') {
    headers['Content-Type'] = 'application/json';
    headers['X-CSRF-Token'] = csrf;
  }
  let res: Response;
  try {
    res = await fetch(target.path, {
      method: target.method,
      headers,
      credentials: 'same-origin',
      body: target.method === 'GET' ? undefined : JSON.stringify(target.body ?? {}),
    });
  } catch {
    throw { code: 'web.offline', message: '' } satisfies ApiError;
  }
  const text = await res.text();
  let data: unknown;
  try { data = text ? JSON.parse(text) : undefined; } catch { data = undefined; }
  if (!res.ok) {
    if (res.status === 401 && cmd !== 'web_me') window.dispatchEvent(new Event(UNAUTHORIZED_EVENT));
    const e = data as Partial<ApiError> | undefined;
    throw { code: e?.code ?? 'error.unknown', message: e?.message ?? '' } satisfies ApiError;
  }
  if (cmd === 'web_me') csrf = (data as WebMe).csrf;
  if (cmd === 'web_logout') csrf = '';
  return data as T;
}
