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
}
