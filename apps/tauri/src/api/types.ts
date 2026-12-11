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
export interface BackupStepEvent { profileId: string; database: string }
