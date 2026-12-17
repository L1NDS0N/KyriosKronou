// Única porta do frontend para o backend. Nenhum componente chama `invoke`
// direto: assim os nomes de comando ficam num lugar e a prévia no navegador
// (sem Tauri) troca só este módulo.
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { mockBackend } from './mock';
import type { UpdateState } from './types';
import type { TrayLabels, WebAccess, WindowPrefs } from './types';
import type { NssmOp, NssmService, NssmStatus } from './types';
import type { ExportFormat, LogEntry, LogKind } from './types';
import type { CompressionOutcome, FolderHooks } from './types';
import type { DeviceAuth, DeviceFlow, DeviceView, FolderView, GithubActor, LoginPoll, NetworkOverview, NetworkStatus, StFolder } from './types';
import type { SyncDestination, SyncInput, SyncPreview, SyncProfile, SyncRun } from './types';
import type { RetentionAnalysis, RetentionInput, RetentionPlan, RetentionPolicy, RetentionProfile, RetentionRun } from './types';
import type { BackupProfile, BackupProfileInput, BackupRun, BackupTools, ConnectionInput, TargetInput, TargetTest, CronPreview, DashboardStats, HistoryEntry, ImportReport, SchedulerStatus, ServiceAction, ServiceStatus, Task, TaskInput } from './types';

export const isTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
/** Build do painel web (`npm run build:web`): mesmo React, servido pelo serviço. */
export const isWeb = !isTauri && import.meta.env.VITE_TARGET === 'web';

type Args = Record<string, unknown>;

// Token anti-CSRF da sessão; vem de /api/me e vai em toda escrita.
let csrf = '';
export const UNAUTHORIZED_EVENT = 'kyrios:unauthorized';

async function web<T>(method: 'GET' | 'POST', path: string, body?: unknown): Promise<T> {
  const res = await fetch(path, {
    method,
    credentials: 'same-origin',
    headers: method === 'POST' ? { 'content-type': 'application/json', 'x-csrf-token': csrf } : undefined,
    body: method === 'POST' ? JSON.stringify(body ?? {}) : undefined,
  });
  if (res.status === 401) window.dispatchEvent(new Event(UNAUTHORIZED_EVENT));
  if (res.status === 204) return undefined as T;
  const data = await res.json().catch(() => null);
  if (!res.ok) {
    // Mesmo formato de erro do invoke ({ code, message }): errorText funciona igual.
    throw data && typeof data.code === 'string' ? data : { code: `error.web.${data?.error ?? res.status}`, message: String(data?.error ?? res.status) };
  }
  return data as T;
}

const call = <T>(cmd: string, args?: Args): Promise<T> =>
  isTauri ? invoke<T>(cmd, args) : isWeb ? web<T>('POST', `/api/rpc/${cmd}`, args) : mockBackend<T>(cmd, args);

export interface WebMe { githubId: number; login: string; name: string; avatar: string; scopes: string[]; csrf: string }
export interface WebFlow { handle: string; userCode: string; verificationUri: string; interval: number; expiresIn: number }
export type WebPoll = { status: 'pending'; interval: number } | { status: 'done' | 'expired' | 'denied' | 'forbidden' };

/** Sessão do painel web (só existe no build web). */
export const webAuth = {
  me: async () => {
    const me = await web<WebMe>('GET', '/api/me');
    csrf = me.csrf;
    return me;
  },
  start: () => web<WebFlow>('POST', '/auth/device/start'),
  poll: (handle: string) => web<WebPoll>('POST', '/auth/device/poll', { handle }),
  logout: async () => {
    await web<void>('POST', '/auth/logout');
    source?.close();
    source = null;
  },
};

export const api = {
  tasks: {
    list: () => call<Task[]>('list_tasks'),
    create: (input: TaskInput) => call<Task>('create_task', { input }),
    update: (id: string, input: TaskInput) => call<Task>('update_task', { id, input }),
    remove: (id: string) => call<void>('delete_task', { id }),
    setEnabled: (id: string, enabled: boolean) => call<Task>('set_task_enabled', { id, enabled }),
    runNow: (id: string) => call<HistoryEntry>('run_task_now', { id }),
  },
  history: {
    list: (opts: { limit?: number; taskId?: string } = {}) => call<HistoryEntry[]>('list_history', opts),
  },
  dashboard: {
    stats: () => call<DashboardStats>('dashboard_stats'),
  },
  legacy: {
    report: () => call<ImportReport | null>('legacy_report'),
  },
  scheduler: {
    status: () => call<SchedulerStatus>('scheduler_status'),
  },
  service: {
    status: () => call<ServiceStatus>('service_status'),
    /** Pede elevação (UAC) no Windows. */
    control: (action: ServiceAction) => call<ServiceStatus>('service_control', { action }),
  },
  update: {
    state: () => call<UpdateState>('update_state'),
    check: () => call<UpdateState>('update_check'),
    /** Baixa, confere a assinatura e instala; no Windows o app fecha. */
    install: () => call<UpdateState>('update_install'),
  },
  tray: {
    /** O menu da bandeja usa os textos do i18n da janela. */
    setLabels: (labels: TrayLabels) => call<void>('set_tray_labels', { labels }),
  },
  webAccess: {
    get: () => call<WebAccess>('web_access_get'),
    /** Devolve como ficou gravado (logins limpos, escopos inválidos removidos). */
    save: (access: WebAccess) => call<WebAccess>('web_access_save', { access }),
  },
  window: {
    prefs: () => call<WindowPrefs>('get_window_prefs'),
    setPrefs: (prefs: WindowPrefs) => call<WindowPrefs>('set_window_prefs', { prefs }),
  },
  nssm: {
    status: () => call<NssmStatus>('nssm_status'),
    list: () => call<NssmService[]>('nssm_list'),
    /** Pede elevação (UAC); devolve o serviço como ficou (null se removido). */
    apply: (op: NssmOp) => call<NssmService | null>('nssm_apply', { op }),
  },
  logs: {
    read: (kind: LogKind, days?: number, limit?: number) => call<LogEntry[]>('read_logs', { kind, days, limit }),
    /** Devolve o caminho do arquivo gerado. */
    export: (kind: LogKind, format: ExportFormat, days?: number) => call<string>('export_logs', { kind, format, days }),
  },
  network: {
    status: () => call<NetworkStatus>('network_status'),
    /** `true` = já estava de pé. */
    start: () => call<boolean>('network_start'),
    /** Chocolatey (UAC no app; direto pelo serviço no painel web). */
    install: () => call<NetworkStatus>('network_install'),
    stop: () => call<boolean>('network_stop'),
    overview: () => call<NetworkOverview>('network_overview'),
    folders: () => call<FolderView[]>('network_folders'),
    saveFolder: (folder: StFolder) => call<StFolder>('network_save_folder', { folder }),
    deleteFolder: (id: string) => call<void>('network_delete_folder', { id }),
    rescan: (id: string) => call<void>('network_rescan', { id }),
    ignores: (id: string) => call<string[]>('network_ignores', { id }),
    saveIgnores: (id: string, lines: string[]) => call<void>('network_save_ignores', { id, lines }),
    hooks: (id: string) => call<FolderHooks>('network_folder_hooks', { id }),
    saveHooks: (hooks: FolderHooks) => call<FolderHooks>('network_save_folder_hooks', { hooks }),
    compressNow: (id: string) => call<CompressionOutcome>('network_compress_now', { id }),
    /** Extrai o container de volta na pasta; devolve quantos arquivos. */
    restoreArchive: (id: string) => call<number>('network_restore_archive', { id }),
    devices: () => call<DeviceView[]>('network_devices'),
    identity: () => call<GithubActor | null>('network_identity'),
    loginStart: () => call<DeviceFlow>('network_login_start'),
    loginPoll: (deviceCode: string) => call<LoginPoll>('network_login_poll', { deviceCode }),
    logout: () => call<void>('network_logout'),
    /** Sem githubId: o backend vincula à conta da sessão. */
    authorize: (deviceId: string, name: string) => call<DeviceAuth>('network_authorize', { deviceId, name }),
    revoke: (deviceId: string) => call<void>('network_revoke', { deviceId }),
  },
  sync: {
    list: () => call<SyncProfile[]>('list_sync_profiles'),
    create: (input: SyncInput) => call<SyncProfile>('create_sync_profile', { input }),
    update: (id: string, input: SyncInput) => call<SyncProfile>('update_sync_profile', { id, input }),
    remove: (id: string) => call<void>('delete_sync_profile', { id }),
    setEnabled: (id: string, enabled: boolean) => call<SyncProfile>('set_sync_enabled', { id, enabled }),
    runNow: (id: string) => call<SyncRun>('run_sync_now', { id }),
    preview: (id: string) => call<SyncPreview>('preview_sync', { id }),
    history: (limit?: number) => call<SyncRun[]>('sync_history', { limit }),
    testDestination: (dest: SyncDestination, password?: string, profileId?: string) => call<TargetTest>('test_sync_destination', { dest, password, profileId }),
  },
  retention: {
    list: () => call<RetentionProfile[]>('list_retention_profiles'),
    create: (input: RetentionInput) => call<RetentionProfile>('create_retention_profile', { input }),
    update: (id: string, input: RetentionInput) => call<RetentionProfile>('update_retention_profile', { id, input }),
    remove: (id: string) => call<void>('delete_retention_profile', { id }),
    setEnabled: (id: string, enabled: boolean) => call<RetentionProfile>('set_retention_enabled', { id, enabled }),
    runNow: (id: string) => call<RetentionRun>('run_retention_now', { id }),
    preview: (folder: string, policy: RetentionPolicy) => call<RetentionPlan>('preview_retention', { folder, policy }),
    analyze: (folder: string, policy: RetentionPolicy) => call<RetentionAnalysis>('analyze_retention_folder', { folder, policy }),
    history: (limit?: number) => call<RetentionRun[]>('retention_history', { limit }),
  },
  backups: {
    list: () => call<BackupProfile[]>('list_backup_profiles'),
    create: (input: BackupProfileInput) => call<BackupProfile>('create_backup_profile', { input }),
    update: (id: string, input: BackupProfileInput) => call<BackupProfile>('update_backup_profile', { id, input }),
    remove: (id: string) => call<void>('delete_backup_profile', { id }),
    setEnabled: (id: string, enabled: boolean) => call<BackupProfile>('set_backup_enabled', { id, enabled }),
    runNow: (id: string) => call<BackupRun>('run_backup_now', { id }),
    history: (limit?: number) => call<BackupRun[]>('backup_history', { limit }),
    testConnection: (conn: ConnectionInput) => call<string>('test_backup_connection', { conn }),
    listDatabases: (conn: ConnectionInput) => call<string[]>('list_backup_databases', { conn }),
    tools: () => call<BackupTools>('backup_tools'),
    testTarget: (target: TargetInput, profileId?: string) => call<TargetTest>('test_upload_target', { target, profileId }),
  },
  cron: {
    preview: (expression: string, count = 5) => call<CronPreview>('cron_preview', { expression, count }),
  },
};

// Nomes espelhados em src-tauri/src/events.rs.
export const EVENTS = { runOutput: 'run://output', runFinished: 'run://finished', ownership: 'scheduler://ownership', backupStep: 'backup://step', backupFinished: 'backup://finished', retentionFinished: 'retention://finished', syncFinished: 'sync://finished', syncProgress: 'sync://progress', trayNavigate: 'tray://navigate', settingsChanged: 'settings://changed', updateState: 'update://state' } as const;

export interface RunOutputEvent {
  taskId: string;
  stream: 'stdout' | 'stderr';
  line: string;
}

// Painel web: uma conexão SSE para a página toda; cada tela só registra ouvintes.
// O servidor filtra pelos escopos da sessão e fecha a conexão a cada 5 min; o
// EventSource reconecta sozinho (passando de novo pela allowlist).
let source: EventSource | null = null;
function webSource(): EventSource {
  source ??= new EventSource('/api/events', { withCredentials: true });
  return source;
}

export function onEvent<T>(name: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  if (isWeb) {
    const es = webSource();
    const fn = (e: MessageEvent<string>) => handler(JSON.parse(e.data) as T);
    es.addEventListener(name, fn as EventListener);
    return Promise.resolve(() => es.removeEventListener(name, fn as EventListener));
  }
  if (!isTauri) return Promise.resolve(() => {});
  return listen<T>(name, (e) => handler(e.payload));
}
