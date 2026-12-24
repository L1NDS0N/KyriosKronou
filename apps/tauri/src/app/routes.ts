import { ServicesPage } from '../features/services/ServicesPage';
import { LogsPage } from '../features/logs/LogsPage';
import { NetworkPage } from '../features/network/NetworkPage';
import { CalendarPage } from '../features/calendar/CalendarPage';
import type { ComponentType } from 'react';
import { MonitorPage } from '../features/monitor/MonitorPage';
import { MemoryPage } from '../features/memory/MemoryPage';
import {
  Activity, CalendarDays, ClipboardList, Clock3, FileText, FolderSync, HardDriveDownload, LayoutDashboard, MemoryStick, Network, Server, Settings, Trash2,
  type LucideIcon,
} from 'lucide-react';
import type { MessageKey } from '../i18n';
import { SyncPage } from '../features/sync/SyncPage';
import { RetentionPage } from '../features/retention/RetentionPage';
import { BackupsPage } from '../features/backups/BackupsPage';
import { DashboardPage } from '../features/dashboard/DashboardPage';
import { HistoryPage } from '../features/history/HistoryPage';
import { TasksPage } from '../features/tasks/TasksPage';
import { SettingsPage } from '../features/settings/SettingsPage';

export interface Route {
  id: string;
  label: MessageKey;
  icon: LucideIcon;
  component: ComponentType;
  dividerBefore?: boolean;
  /** Na web, escopo exigido para a tela aparecer (o servidor confere de novo). */
  scope?: string;
  /** Depende da máquina (bandeja, UAC, atualização): fora da web. */
  desktopOnly?: boolean;
  /** Só no painel web. */
  webOnly?: boolean;
}

// Fonte única do menu: ordem, ícone, rótulo e tela. Antes isso vivia
// espalhado entre index.html (botões), app.js (switch) e i18n.js.
export const ROUTES = [
  { id: 'dashboard', label: 'nav.dashboard', icon: LayoutDashboard, component: DashboardPage, scope: 'history:view' },
  { id: 'monitor', label: 'nav.monitor', icon: Activity, component: MonitorPage, scope: 'monitor:view', webOnly: true },
  { id: 'tasks', label: 'nav.tasks', icon: Clock3, component: TasksPage, scope: 'tasks:view' },
  { id: 'calendar', label: 'nav.calendar', icon: CalendarDays, component: CalendarPage, scope: 'calendar:view' },
  { id: 'backup', label: 'nav.backups', icon: HardDriveDownload, component: BackupsPage, scope: 'backups:view' },
  { id: 'sync', label: 'nav.sync', icon: FolderSync, component: SyncPage, scope: 'sync:view' },
  { id: 'retention', label: 'nav.retention', icon: Trash2, component: RetentionPage, scope: 'retention:view' },
  { id: 'memory', label: 'nav.memory', icon: MemoryStick, component: MemoryPage, scope: 'memory:view' },
  { id: 'network', label: 'nav.network', icon: Network, component: NetworkPage, scope: 'network:view' },
  { id: 'services', label: 'nav.services', icon: Server, component: ServicesPage, scope: 'services:view' },
  { id: 'history', label: 'nav.history', icon: ClipboardList, component: HistoryPage, dividerBefore: true, scope: 'history:view' },
  { id: 'logs', label: 'nav.logs', icon: FileText, component: LogsPage, scope: 'logs:view' },
  { id: 'settings', label: 'nav.settings', icon: Settings, component: SettingsPage, desktopOnly: true },
] as const satisfies readonly Route[];

export type RouteId = (typeof ROUTES)[number]['id'];

/** Telas do menu. Na web: sem as da máquina. Com `scopes` (web, ou janela pelo
 *  serviço), só as que a conta pode ver; já vêm expandidos pelo servidor. */
export function visibleRoutes(web: boolean, scopes?: readonly string[]): Route[] {
  const can = (r: Route) => (!scopes && !web) || !r.scope || (scopes ?? []).includes(r.scope);
  return (ROUTES as readonly Route[]).filter((r) => can(r) && !(web ? r.desktopOnly : r.webOnly));
}
