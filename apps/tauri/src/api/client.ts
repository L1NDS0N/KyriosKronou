// Única porta do frontend para o backend. Nenhum componente chama `invoke`
// direto: assim os nomes de comando ficam num lugar e a prévia no navegador
// (sem Tauri) troca só este módulo.
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { mockBackend } from './mock';
import { webCall } from './web';
import { desktopCall } from './desktop';
import type { MetricSample, MetricsCurrent, WebAccessView, WebLoginPoll, WebLoginStart, WebMe } from './types';
import type { ServiceAccount, UpdateState, WindowBackend } from './types';
import type { BackupHistoryStats, FileFilter, PathOptions, PathValidation, Revealed, RunDetail, RunSummary, ScriptFile, ScriptType, SuggestResult } from './types';
import type { BackupImportReport, CalendarData, ExportDone, HistoryExportFormat, PendingSchedule, ScheduleAdvice, ScheduleExclude, TaskImportReport } from './types';
import type { TrayLabels, WindowPrefs } from './types';
import type { NssmOp, NssmService, NssmStatus } from './types';
import type { ExportFormat, LogEntry, LogKind } from './types';
import type { DeviceAuth, DeviceFlow, DeviceView, FolderView, GithubActor, LoginPoll, NetworkOverview, NetworkStatus, StFolder } from './types';
import type { CompressionOutcome, FolderHooks, NetworkInstance } from './types';
import type { SyncDestination, SyncInput, SyncPreview, SyncProfile, SyncRun } from './types';
import type { MemoryConfig, MemoryRun, MemoryRunRequest, MemoryStatus } from './types';
import type { RetentionAnalysis, RetentionInput, RetentionPlan, RetentionPolicy, RetentionProfile, RetentionRun } from './types';
import type { BackupProfile, BackupProfileInput, BackupRun, BackupTools, ConnectionInput, TargetInput, TargetTest, CronPreview, DashboardStats, HistoryEntry, ImportReport, SchedulerStatus, ServiceAction, ServiceStatus, Task, TaskInput, ToolConfig } from './types';

export const isTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
/** Build do painel web (`vite build --mode web`): decidido na compilação, o
 *  ramo da janela some do pacote web e vice-versa. */
export const isWeb = import.meta.env.MODE === 'web';
/** Onde a UI está rodando: janela, painel web ou prévia no navegador. */
export const surface: 'desktop' | 'web' | 'preview' = isWeb ? 'web' : isTauri ? 'desktop' : 'preview';

type Args = Record<string, unknown>;
const call = <T>(cmd: string, args?: Args): Promise<T> => (isWeb ? webCall<T>(cmd, args) : isTauri ? desktopCall<T>(cmd, args) : mockBackend<T>(cmd, args));

export const api = {
  /** De onde a janela lê: o banco direto ou o serviço (`--via-service`). */
  backend: {
    mode: () => call<WindowBackend>('window_backend'),
    /** Só no modo serviço: a conta do Windows e o que ela pode. */
    account: () => call<ServiceAccount>('service_account'),
  },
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
    rendererError: (message: string, stack?: string, source?: string) => call<void>('log_renderer_error', { message, stack, source }),
  },
  network: {
    status: () => call<NetworkStatus>('network_status'),
    /** `true` = já estava de pé. */
    start: () => call<boolean>('network_start'),
    stop: () => call<boolean>('network_stop'),
    overview: () => call<NetworkOverview>('network_overview'),
    folders: () => call<FolderView[]>('network_folders'),
    saveFolder: (folder: StFolder) => call<StFolder>('network_save_folder', { folder }),
    deleteFolder: (id: string) => call<void>('network_delete_folder', { id }),
    rescan: (id: string) => call<void>('network_rescan', { id }),
    ignores: (id: string) => call<string[]>('network_ignores', { id }),
    saveIgnores: (id: string, lines: string[]) => call<void>('network_save_ignores', { id, lines }),
    devices: () => call<DeviceView[]>('network_devices'),
    identity: () => call<GithubActor | null>('network_identity'),
    loginStart: () => call<DeviceFlow>('network_login_start'),
    loginPoll: (deviceCode: string) => call<LoginPoll>('network_login_poll', { deviceCode }),
    logout: () => call<void>('network_logout'),
    /** Sem githubId: o backend vincula à conta da sessão. */
    authorize: (deviceId: string, name: string) => call<DeviceAuth>('network_authorize', { deviceId, name }),
    revoke: (deviceId: string) => call<void>('network_revoke', { deviceId }),
    /** Pede elevação (UAC) no Windows; devolve o status depois de instalar. */
    install: () => call<NetworkStatus>('network_install'),
    instances: () => call<NetworkInstance[]>('network_instances'),
    createInstance: (name: string) => call<NetworkInstance>('network_create_instance', { name }),
    removeInstance: (id: string) => call<void>('network_remove_instance', { id }),
    startInstance: (id: string) => call<boolean>('network_start_instance', { id }),
    stopInstance: (id: string) => call<boolean>('network_stop_instance', { id }),
    folderHooks: () => call<Record<string, FolderHooks>>('network_folder_hooks'),
    saveFolderHooks: (id: string, hooks: FolderHooks) => call<FolderHooks>('network_save_folder_hooks', { id, hooks }),
    /** Usa a política gravada: salve antes. */
    compressFolder: (id: string) => call<CompressionOutcome>('network_compress_folder', { id }),
    restoreFolder: (id: string) => call<CompressionOutcome>('network_restore_folder', { id }),
    resumeFolder: (id: string) => call<void>('network_resume_folder', { id }),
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
  memory: {
    config: () => call<MemoryConfig>('memory_config'),
    save: (config: MemoryConfig) => call<MemoryConfig>('save_memory_config', { config }),
    status: () => call<MemoryStatus>('memory_status'),
    history: (limit?: number) => call<MemoryRun[]>('memory_history', { limit }),
    /** Só pede: quem limpa é o serviço, no próximo tique. */
    requestRun: () => call<MemoryRunRequest>('request_memory_cleanup'),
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
    toolConfig: () => call<ToolConfig>('backup_tool_config'),
    setToolConfig: (config: ToolConfig) => call<BackupTools>('set_backup_tool_config', { config }),
    testTarget: (target: TargetInput, profileId?: string) => call<TargetTest>('test_upload_target', { target, profileId }),
  },
  runs: {
    /** Lidas do banco: mostram também o que o serviço está executando. */
    active: () => call<RunSummary[]>('active_runs'),
    recent: () => call<RunSummary[]>('recent_runs'),
    detail: (runId: string, sinceSeq = 0) => call<RunDetail | null>('run_detail', { runId, sinceSeq }),
    forTarget: (targetId: string) => call<RunSummary | null>('run_for_target', { targetId }),
  },
  files: {
    /** `null` = cancelado. */
    browseFolder: (title?: string, start?: string) => call<string | null>('browse_folder', { title, start }),
    browseFile: (filter: FileFilter, title?: string, start?: string) => call<string | null>('browse_file', { filter, title, start }),
    suggest: (input: string, options?: PathOptions) => call<SuggestResult>('suggest_path', { input, options }),
    validate: (input: string, options?: PathOptions) => call<PathValidation>('validate_path', { input, options }),
    /** Só o NOME do arquivo: o backend refaz o caminho pela pasta do perfil. */
    revealBackup: (profileId: string, name: string) => call<Revealed>('reveal_backup_artifact', { profileId, name }),
    openBackupFolder: (profileId: string) => call<Revealed>('open_backup_folder', { profileId }),
    backupStats: (profileId?: string) => call<BackupHistoryStats>('backup_history_stats', { profileId }),
    scriptsDir: () => call<string>('get_scripts_dir'),
    readScript: (path: string) => call<ScriptFile>('read_script_file', { path }),
    /** Grava na pasta de scripts com nome montado no backend; devolve o caminho. */
    saveScript: (name: string, scriptType: ScriptType, content: string) => call<string>('save_script_file', { name, scriptType, content }),
  },
  links: {
    /** Abre no navegador do sistema (só http/https/mailto). */
    openExternal: (url: string) => call<void>('open_external_link', { url }),
  },
  schedule: {
    /** Dias locais inteiros entre `from` e `to` (no máximo 62). */
    calendar: (from: string, to: string, includeDisabled = false) => call<CalendarData>('get_calendar', { from, to, includeDisabled }),
    /** Colisões por horário real de disparo nos próximos 7 dias. */
    conflicts: (expression: string, exclude?: ScheduleExclude, pending?: PendingSchedule[]) => call<ScheduleAdvice>('check_schedule_conflicts', { expression, exclude, pending }),
  },
  // O caminho é escolhido no diálogo nativo aberto pelo backend; `null` = cancelado.
  transfer: {
    exportTasks: (ids?: string[]) => call<ExportDone | null>('export_tasks', { ids }),
    importTasks: () => call<TaskImportReport | null>('import_tasks'),
    exportBackupProfile: (id: string) => call<ExportDone | null>('export_backup_profile', { id }),
    importBackupProfile: () => call<BackupImportReport | null>('import_backup_profile'),
    exportHistory: (format: HistoryExportFormat) => call<ExportDone | null>('export_history', { format }),
  },
  /** Sessão do painel web (só existe na web). */
  web: {
    me: () => call<WebMe>('web_me'),
    loginStart: () => call<WebLoginStart>('web_login_start'),
    loginPoll: (handle: string) => call<WebLoginPoll>('web_login_poll', { handle }),
    logout: () => call<void>('web_logout'),
  },
  /** Configuração do painel web, na janela. */
  webAccess: {
    get: () => call<WebAccessView>('web_access_get'),
    setServer: (enabled: boolean, port: number, bindAll: boolean) => call<WebAccessView>('web_access_set_server', { enabled, port, bindAll }),
    addUser: (login: string) => call<WebAccessView>('web_user_add', { login }),
    removeUser: (login: string) => call<WebAccessView>('web_user_remove', { login }),
    setScopes: (login: string, scopes: string[]) => call<WebAccessView>('web_user_set_scopes', { login, scopes }),
  },
  metrics: {
    current: () => call<MetricsCurrent>('metrics_current'),
    history: (limit?: number) => call<MetricSample[]>('metrics_history', { limit }),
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

export function onEvent<T>(name: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  if (!isTauri || isWeb) return Promise.resolve(() => {});
  return listen<T>(name, (e) => handler(e.payload));
}
