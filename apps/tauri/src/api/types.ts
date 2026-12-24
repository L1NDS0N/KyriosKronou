// Espelho dos tipos de crates/kyrios-core/src/model.rs (serde camelCase).
export type ScriptKind = 'ps1' | 'bat' | 'exe';
export type RunStatus = 'success' | 'error' | 'timeout';

export interface Task {
  id: string;
  name: string;
  cronExpression: string;
  scriptPath: string;
  scriptKind: ScriptKind;
  arguments: string[];
  workingDirectory: string | null;
  description: string;
  enabled: boolean;
  timeoutSecs: number;
  createdAt: string;
  updatedAt: string;
}

export interface TaskInput {
  name: string;
  cronExpression: string;
  scriptPath: string;
  scriptKind?: ScriptKind;
  arguments: string[];
  workingDirectory?: string | null;
  description: string;
  enabled: boolean;
  timeoutSecs?: number;
}

export interface HistoryEntry {
  id: string;
  taskId: string;
  taskName: string;
  startedAt: string;
  durationMs: number;
  status: RunStatus;
  exitCode: number | null;
  message: string;
  stdout: string;
  stderr: string;
}

export interface DashboardStats {
  totalTasks: number;
  activeTasks: number;
  successToday: number;
  errorsToday: number;
}

export type CronDescription =
  | { kind: 'everyMinute' }
  | { kind: 'everyNMinutes'; n: number }
  | { kind: 'everyNHours'; n: number; minute: number }
  | { kind: 'dailyAt'; hour: number; minute: number }
  | { kind: 'weeklyAt'; hour: number; minute: number; days: number[] }
  | { kind: 'monthlyAt'; hour: number; minute: number; day: number }
  | { kind: 'custom'; expression: string };

export interface CronPreview {
  description: CronDescription;
  nextRuns: string[];
}

/** Formato de erro do Rust (`Error` serializado). `code` é chave de i18n. */
export interface ApiError {
  code: string;
  message: string;
}

export function isApiError(e: unknown): e is ApiError {
  return typeof e === 'object' && e !== null && 'code' in e && 'message' in e;
}

export type Role = 'service' | 'gui';
export interface LeaseOwner { pid: number; role: Role; host: string; ts: number }
export interface SchedulerStatus { thisWindowOwns: boolean; owner: LeaseOwner | null }

export type ServiceState = 'notInstalled' | 'stopped' | 'startPending' | 'stopPending' | 'running' | 'other' | 'unsupported';
export interface ServiceStatus { name: string; state: ServiceState; pid: number | null }
export type ServiceAction = 'install' | 'uninstall' | 'start' | 'stop';

/** O que a importação do Electron trouxe e deixou pendente (legacy.rs). */
export interface ImportReport {
  tasksImported: number;
  historyImported: number;
  tasksInvalidCron: string[];
  tasksNssm: string[];
  pendingBackupProfiles: number;
  pendingSyncProfiles: number;
  pendingRetentionProfiles: number;
  retentionImported?: number;
  retentionHistoryImported?: number;
  retentionDisabled?: string[];
  syncsImported?: number;
  syncHistoryImported?: number;
  syncsDisabled?: string[];
  syncsMirrorOff?: string[];
  filesDamaged?: string[];
  backupsImported: number;
  backupHistoryImported: number;
  backupsNssm: string[];
  backupsWithUploads: string[];
}

// Espelho de crates/kyrios-core/src/backup.
export type Engine = 'mysql' | 'sqlserver';
export type SqlServerFormat = 'bak' | 'bacpac';
export type Compression = 'none' | 'zip' | '7z';
export type BackupStatus = 'success' | 'partial' | 'error';
/** Banco "todos" do MySQL. */
export const ALL_DATABASES = '*';

/** Perfil como a UI recebe: nunca traz a senha, só se ela existe. */
export interface BackupProfile {
  id: string;
  name: string;
  description: string;
  engine: Engine;
  host: string;
  port: number;
  user: string;
  hasPassword: boolean;
  databases: string[];
  backupPath: string;
  namingPattern: string;
  compression: Compression;
  compressionLevel: number;
  extraArgs: string[];
  sqlserverFormat: SqlServerFormat;
  encrypt: boolean;
  cronExpression: string;
  enabled: boolean;
  timeoutSecs: number;
  targets: UploadTarget[];
  keepLocal: boolean;
  createdAt: string;
  updatedAt: string;
  lastRun: string | null;
  lastStatus: BackupStatus | null;
}

/** `password` ausente mantém a salva; `''` apaga. */
export interface BackupProfileInput {
  name: string;
  description: string;
  engine: Engine;
  host: string;
  port?: number;
  user: string;
  password?: string;
  databases: string[];
  backupPath: string;
  namingPattern?: string;
  compression: Compression;
  compressionLevel?: number;
  extraArgs?: string[];
  sqlserverFormat: SqlServerFormat;
  encrypt: boolean;
  cronExpression: string;
  enabled: boolean;
  timeoutSecs?: number;
  targets: TargetInput[];
  keepLocal: boolean;
}

export type TargetKind = 'ftp' | 'sftp' | 'smb';

/** Destino como a UI recebe: sem senha, só se ela existe. */
export interface UploadTarget {
  id: string;
  kind: TargetKind;
  host: string;
  port: number | null;
  user: string;
  hasPassword: boolean;
  path: string;
  tls: boolean;
  hostKey: string | null;
  enabled: boolean;
}

/** `id` de um existente preserva a senha (`password` ausente) e a chave SFTP
 *  (`hostKey` ausente, mesmo servidor). `hostKey: ''` desfixa. */
export interface TargetInput {
  id?: string;
  kind: TargetKind;
  host: string;
  port?: number;
  user: string;
  password?: string;
  path: string;
  tls: boolean;
  hostKey?: string;
  enabled: boolean;
}

export interface TargetTest { detail: string; hostKey: string | null }

export interface UploadOutcome {
  targetId: string;
  target: string;
  success: boolean;
  message: string;
  remotePath: string | null;
}

export interface ConnectionInput {
  profileId?: string;
  engine: Engine;
  host: string;
  port?: number;
  user: string;
  password?: string;
  encrypt: boolean;
}

export interface DbResult {
  database: string;
  success: boolean;
  message: string;
  filePath: string | null;
  size: number;
  remoteOnly: boolean;
  uploads: UploadOutcome[];
}

export interface BackupRun {
  id: string;
  profileId: string;
  profileName: string;
  startedAt: string;
  durationMs: number;
  status: BackupStatus;
  totalSize: number;
  results: DbResult[];
}

export interface BackupTools { mysqldump: string | null; sqlpackage: string | null; sevenZip: string | null }
/** Caminho escolhido pelo usuário; vazio = busca automática. */
export interface ToolConfig { mysqldump: string; sqlpackage: string; sevenZip: string }
export interface BackupStepEvent { profileId: string; database: string }

// ---- Retenção ----
export type DateSource = 'names' | 'metadata';
export type RetentionStatus = 'success' | 'partial' | 'error' | 'busy';

export interface RetentionPolicy {
  enabled: boolean;
  dateSource: DateSource;
  datePattern: string;
  /** null = padrão (.7z, .zip); [] = todos os formatos. */
  extensions: string[] | null;
  byAge: boolean; keepDays: number;
  byCount: boolean; keepCount: number;
  bySize: boolean; freeGb: number;
  byWeekly: boolean; weeklyKeepWeeks: number;
  byBiweekly: boolean; biweeklyKeepPeriods: number;
  byMonthly: boolean; monthlyKeepMonths: number;
  minKeep: number;
}

export interface RetentionProfile {
  id: string;
  name: string;
  description: string;
  folderPath: string;
  policy: RetentionPolicy;
  cronExpression: string;
  enabled: boolean;
  createdAt: string;
  updatedAt: string;
  lastRun: string | null;
  lastStatus: RetentionStatus | null;
}

export type RetentionInput = Pick<RetentionProfile, 'name' | 'description' | 'folderPath' | 'policy' | 'cronExpression' | 'enabled'>;

export interface RetentionRun {
  id: string;
  profileId: string;
  profileName: string;
  folderPath: string;
  startedAt: string;
  durationMs: number;
  status: RetentionStatus;
  deleted: number;
  freed: number;
  planned: number;
  failed: { rel: string; message: string }[];
  removed: { rel: string; size: number; reason: string; detail: string }[];
  removedTruncated: boolean;
  error: string | null;
}

export interface Verdict {
  rel: string;
  folder: string;
  /** age, count, size, notPeriodic (apaga) · minKeep, weekly, biweekly, monthly (protege). */
  reason: string;
  detail: string;
  date: string | null;
  size: number;
}

export interface RetentionPlan {
  delete: Verdict[];
  kept: Verdict[];
  totalFiles: number;
  totalSnapshots: number;
  deleteBytes: number;
  minKeep: number;
  extensions: string[];
}

export interface FolderAnalysis {
  rel: string;
  isRoot: boolean;
  totalFiles: number;
  totalBytes: number;
  withDates: number;
  dateIsh: number;
  pattern: 'datedFolders' | 'datedFiles' | 'mixed' | 'flat';
  medianGapDays: number | null;
  ignored: string[];
}

export interface RetentionAnalysis {
  totalFiles: number;
  totalBytes: number;
  folders: FolderAnalysis[];
  suggested: RetentionPolicy;
}

// ---- Sincronismo ----
export type SyncEngine = 'local' | 'smb' | 'ftp' | 'sftp';
export type SyncMode = 'incremental' | 'full';
export type SyncStatus = 'success' | 'partial' | 'error' | 'busy';

export interface SyncDestination {
  engine: SyncEngine;
  path: string;
  host: string;
  port: number | null;
  user: string;
  tls: boolean;
  hostKey: string | null;
}

export interface SyncProfile {
  id: string;
  name: string;
  description: string;
  sourcePath: string;
  dest: SyncDestination;
  hasPassword: boolean;
  mode: SyncMode;
  mirror: boolean;
  excludes: string[];
  retention: RetentionPolicy;
  cronExpression: string;
  triggerTaskId: string | null;
  triggerOnFailure: boolean;
  watchEnabled: boolean;
  watchDebounceMs: number;
  enabled: boolean;
  createdAt: string;
  updatedAt: string;
  lastRun: string | null;
  lastStatus: SyncStatus | null;
}

export type SyncInput = Omit<SyncProfile, 'id' | 'hasPassword' | 'createdAt' | 'updatedAt' | 'lastRun' | 'lastStatus'> & {
  /** undefined = manter a salva; '' = apagar. */
  password?: string;
};

export interface SyncRun {
  id: string;
  profileId: string;
  profileName: string;
  dest: string;
  startedAt: string;
  durationMs: number;
  trigger: 'schedule' | 'manual' | 'task' | 'watch';
  status: SyncStatus;
  copied: number;
  copiedBytes: number;
  deleted: number;
  skipped: number;
  totalSource: number;
  failed: { rel: string; message: string }[];
  failedTruncated: boolean;
  retentionDeleted: number;
  retentionFreed: number;
  retentionError: string | null;
  error: string | null;
}

export interface SyncPreview {
  plan: {
    copy: { rel: string; reason: 'new' | 'changed' | 'full'; size: number; mtimeMs: number }[];
    delete: { rel: string; size: number; mtimeMs: number }[];
    skipped: number;
    totalSource: number;
    totalBytes: number;
    copyBytes: number;
    /** Existem na origem, mas não puderam ser lidos. */
    unreadable: string[];
  };
  retention: Verdict[];
  retentionBytes: number;
}

export interface SyncProgressEvent { profileId: string; done: number; total: number; rel: string }

// ─── Rede (Syncthing) ───
export interface NetworkVersion { major: number; minor: number; patch: number; text: string }
export interface NetworkStatus {
  installed: boolean; running: boolean; generated: boolean;
  path: string | null; version: NetworkVersion | null; home: string; port: number | null;
  deviceId: string;
  /** Código i18n do que falta (`network.notInstalled`...). */
  reason: string | null;
}
export interface NetworkOverview {
  deviceID: string; version: string; os: string; arch: string; uptimeSecs: number;
  inRate: number; outRate: number; inBytes: number; outBytes: number;
  localFiles: number; localDirs: number; localBytes: number;
  listenersOk: number; listenersTotal: number;
  discoveryEnabled: boolean; discoveryOk: number; discoveryTotal: number; connections: number;
}
export type FolderType = 'sendreceive' | 'sendonly' | 'receiveonly' | 'receiveencrypted';
export type VersioningType = '' | 'trashcan' | 'simple' | 'staggered';
/** Objeto do Syncthing: os campos abaixo são os que a tela edita; os demais
 *  atravessam intactos no salvar. */
export interface StFolder {
  id: string; label: string; path: string; type: FolderType;
  devices: { deviceID: string; [k: string]: unknown }[];
  fsWatcherEnabled: boolean; rescanIntervalS: number;
  ignorePerms: boolean; syncOwnership: boolean; sendOwnership: boolean; syncXattrs: boolean; sendXattrs: boolean;
  versioning: { type: VersioningType; params: Record<string, string>; [k: string]: unknown };
  [k: string]: unknown;
}
export interface FolderView { folder: StFolder; authorized: boolean; completion: number | null; state: string }
export interface DeviceAuth { deviceID: string; githubId: number; githubLogin: string; name: string; authorizedBy: string; authorizedAt: string }
export interface DeviceView {
  device: { deviceID: string; name?: string; [k: string]: unknown };
  authorized: boolean; auth: DeviceAuth | null; connected: boolean; lastSeen: string; isSelf: boolean;
}
/** Instância do Syncthing; a principal (`isDefault`) é a dos botões do daemon. */
export interface NetworkInstance { id: string; name: string; home: string; deviceId: string; running: boolean; port: number | null; isDefault: boolean }
export type CompressionMode = 'none' | 'perFile' | 'archive';
export interface CompressionPolicy { mode: CompressionMode; level: number; archivePath: string; extensions: string[]; excludes: string[]; minSizeBytes: number }
export interface FolderHooks { preTaskId: string; preBlocks: boolean; postTaskId: string; compression: CompressionPolicy }
export interface CompressionOutcome {
  ok: boolean; mode: CompressionMode | null;
  /** Código i18n (`network.compression.*`) quando falhou. */
  reason: string | null; detail: string | null; file: string | null;
  added: number; updated: number; kept: number; bytesBefore: number; bytesAfter: number;
}
export interface GithubActor { githubId: number; githubLogin: string; githubName: string; githubAvatar: string }
export interface DeviceFlow { deviceCode: string; userCode: string; verificationUri: string; expiresIn: number; interval: number }
export type LoginPoll = { status: 'pending'; interval: number } | { status: 'done'; actor: GithubActor } | { status: 'expired' } | { status: 'denied' };

// ─── Logs ───
export type LogKind = 'app' | 'errors' | 'audit';
export type ExportFormat = 'json' | 'csv';
export interface LogEntry {
  ts: string; level: 'ERROR' | 'WARN' | 'INFO' | 'DEBUG' | 'TRACE'; target: string; message: string;
  /** Processo que gravou. */
  source: 'gui' | 'service'; pid: number;
  fields?: Record<string, string>;
}

// ─── Serviços NSSM ───
export type NssmStartup = 'automatic' | 'delayed' | 'manual' | 'disabled';
export type NssmState = 'running' | 'stopped' | 'paused' | 'starting' | 'stopping' | 'unknown';
export interface NssmParams {
  application: string; parameters: string; directory: string; displayName: string; description: string;
  stdout: string; stderr: string; startup: NssmStartup | null;
}
export interface NssmService { name: string; state: NssmState; params: NssmParams }
export interface NssmStatus { installed: boolean; path: string | null; version: string }
export type NssmOp =
  | { op: 'install' | 'update'; name: string; params: NssmParams }
  | { op: 'start' | 'stop' | 'restart' | 'remove'; name: string };

// ─── Bandeja / janela ───
export interface TrayLabels {
  tooltip: string; show: string; runTask: string; noTasks: string; runBackup: string; noBackups: string;
  sync: string; retention: string; network: string; logs: string; settings: string; closeToTray: string; quit: string;
}
export interface WindowPrefs { closeToTray: boolean; autostart: boolean }

// ─── Atualização ───
export type UpdateStatus = 'idle' | 'checking' | 'current' | 'available' | 'downloading' | 'ready' | 'blocked' | 'error';
export interface UpdateState { status: UpdateStatus; current: string; version: string; notes: string; percent: number; reason: string }

// ─── Execuções ao vivo (gravadas no banco por quem executa: janela ou serviço) ───
export type RunKind = 'task' | 'backup' | 'sync' | 'retention' | 'memory';
export type LiveStatus = 'running' | 'success' | 'partial' | 'failed' | 'abandoned';
export type StepState = 'running' | 'done' | 'failed' | 'skipped';
/** `label` é chave i18n com parâmetros (`runs.step.database|vendas`). */
export interface RunStep { label: string; state: StepState; startedAt: number; endedAt: number | null; detail: string }
export interface RunSummary {
  runId: string; kind: RunKind; targetId: string; name: string; status: LiveStatus; percent: number;
  startedAt: number; endedAt: number | null; elapsedMs: number; currentStepLabel: string; stepCount: number; message: string;
  /** `false` = executada por outro processo (o serviço). */
  thisProcess: boolean;
}
export interface RunLine { seq: number; at: number; stream: 'stdout' | 'stderr'; text: string }
export interface RunDetail extends RunSummary { steps: RunStep[]; lines: RunLine[]; lastSeq: number }

// ─── Caminhos ───
export type PathKind = 'file' | 'directory' | 'any';
export interface PathOptions { kind?: PathKind; extensions?: string[] }
export interface PathSuggestion { name: string; full: string; directory: boolean; hint: string | null }
export interface SuggestResult { base: string; suggestions: PathSuggestion[]; error: string | null; truncated: boolean }
export interface PathValidation { exists: boolean; valid: boolean; directory: boolean; messageKey: string; resolved: string | null; size: number | null }
export type FileFilter = 'script' | 'exe' | 'any';

// ─── Arquivos de backup e scripts ───
export interface Revealed { fileName: string | null; folder: string }
export interface BackupHistoryStats { total: number; success: number; failed: number; lastRun: string | null; totalSize: number }
export type ScriptType = 'ps1' | 'bat';
export interface ScriptFile { path: string; content: string; scriptType: ScriptType }
// ─── Agenda (kyrios-core::schedule) ───
export type ScheduleKind = 'task' | 'backup' | 'sync' | 'retention';
export type OccurrenceState = 'scheduled' | 'success' | 'partial' | 'failed' | 'busy';
export interface Occurrence {
  at: string;
  /** Data local AAAA-MM-DD. */
  day: string;
  kind: ScheduleKind;
  id: string;
  name: string;
  state: OccurrenceState;
  cron: string | null;
  enabled: boolean;
  durationMs: number | null;
  message: string | null;
  historyId: string | null;
}
export interface CalendarData {
  from: string;
  to: string;
  days: Record<string, Occurrence[]>;
  totals: { scheduled: number; success: number; partial: number; failed: number; sources: number };
  /** Carga por hora local (0..23). */
  hours: number[];
  truncated: { kind: ScheduleKind; id: string; name: string }[];
}
export interface ScheduleExclude { kind: ScheduleKind; id: string }
export interface PendingSchedule { name: string; cron: string }
export interface ScheduleConflict { kind: ScheduleKind; id: string; name: string; cron: string; at: string; sharedCount: number; pending: boolean }
export interface ScheduleAdvice {
  conflicts: ScheduleConflict[];
  totalConflicts: number;
  suggestion: { expression: string; minute: number; movedBy: number } | null;
  totalScheduled: number;
}

// ─── Exportar/importar (kyrios-core::transfer) ───
export interface ExportDone { path: string; count: number }
export interface ImportItemError { index: number; name: string; code: string; message: string }
export type ImportFormat = 'kyrios' | 'electron';
export interface TaskImportReport { format: ImportFormat; imported: string[]; errors: ImportItemError[]; nssm: string[] }
export interface BackupImportReport { format: ImportFormat; id: string; name: string; targets: number }
export type HistoryExportFormat = 'csv' | 'json';
// ─── Painel web ───
/** Quem entrou no painel (`/api/me`). `csrf` vai em toda escrita. */
export interface WebMe { githubId: number; login: string; name: string; avatar: string; scopes: string[]; csrf: string }
export interface WebLoginStart { handle: string; userCode: string; verificationUri: string; interval: number; expiresIn: number }
export type WebLoginPoll = { status: 'pending'; interval: number } | { status: 'done' } | { status: 'expired' } | { status: 'denied' } | { status: 'forbidden' };
export interface WebUser { githubId: number | null; login: string; scopes: string[] }
export interface WebAccess { enabled: boolean; bindAll: boolean; port: number; users: WebUser[] }
export interface WebSession { githubId: number; login: string; ip: string; createdAt: string; lastSeen: string }
export interface WebHostStatus { pid: number; role: Role; listening: string | null; error: string | null; updatedAt: number; sessions: WebSession[] }
export interface WebAccessView { access: WebAccess; status: WebHostStatus | null; screens: string[]; actions: string[] }

// ─── Monitor (métricas do servidor) ───
export interface MetricVolume { drive: string; label: string; total: number; free: number; used: number; pct: number }
export interface MetricSample {
  t: number; cpuPct: number; memTotal: number; memUsed: number; memPct: number;
  diskRead: number; diskWrite: number; netRecv: number; netSent: number; volumes: MetricVolume[];
}
export interface MetricHost { hostname: string; os: string; cpuModel: string; cpuCount: number; totalMemory: number; uptime: number }
export interface MetricsCurrent { running: boolean; sample: MetricSample | null; host: MetricHost | null }

// ---- Limpeza de RAM (issue #7) -------------------------------------------------

export type MemoryTrigger = 'schedule' | 'usage';

export interface MemoryConfig {
  /** Liga os gatilhos automáticos; "limpar agora" funciona desligado. */
  enabled: boolean;
  trigger: MemoryTrigger;
  cronExpression: string;
  thresholdPercent: number;
  hysteresisPercent: number;
  sustainSecs: number;
  cooldownMinutes: number;
  emptyWorkingSets: boolean;
  flushModified: boolean;
  purgeStandby: boolean;
  combinePages: boolean;
  excludedProcesses: string[];
}

export interface MemSnapshot { total: number; available: number; loadPercent: number }

export interface MemoryCleanReport { trimmed: number; excluded: number; inaccessible: number; stepsOk: number; errors: string[] }

export interface MemoryRun {
  id: string;
  startedAt: string;
  trigger: MemoryTrigger | 'manual';
  durationMs: number;
  status: 'success' | 'partial' | 'error';
  before: MemSnapshot | null;
  after: MemSnapshot | null;
  /** Disponível depois − antes, em bytes. */
  freed: number;
  report: MemoryCleanReport;
}

export interface MemoryRunRequest { id: string; requestedAt: number; by: string }

export interface MemoryStatus {
  current: MemSnapshot | null;
  /** Só o serviço limpa; sem ele, o pedido espera (e vence em 10 min). */
  serviceActive: boolean;
  pending: MemoryRunRequest | null;
  lastRun: MemoryRun | null;
}

export type WindowBackend = 'direct' | 'service';
/** Conta do Windows, dita pelo serviço. */
export interface ServiceAccount {
  name: string;
  /** Pode tudo, inclusive ferramentas de backup e acesso web. */
  full: boolean;
  scopes: string[];
}
