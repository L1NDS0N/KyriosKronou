// Única porta do frontend para o backend. Nenhum componente chama `invoke`
// direto: assim os nomes de comando ficam num lugar e a prévia no navegador
// (sem Tauri) troca só este módulo.
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { mockBackend } from './mock';
import type { CronPreview, DashboardStats, HistoryEntry, ImportReport, SchedulerStatus, ServiceAction, ServiceStatus, Task, TaskInput } from './types';

export const isTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

type Args = Record<string, unknown>;
const call = <T>(cmd: string, args?: Args): Promise<T> => (isTauri ? invoke<T>(cmd, args) : mockBackend<T>(cmd, args));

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
  cron: {
    preview: (expression: string, count = 5) => call<CronPreview>('cron_preview', { expression, count }),
  },
};

// Nomes espelhados em src-tauri/src/events.rs.
export const EVENTS = { runOutput: 'run://output', runFinished: 'run://finished', ownership: 'scheduler://ownership' } as const;

export interface RunOutputEvent {
  taskId: string;
  stream: 'stdout' | 'stderr';
  line: string;
}

export function onEvent<T>(name: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  if (!isTauri) return Promise.resolve(() => {});
  return listen<T>(name, (e) => handler(e.payload));
}
