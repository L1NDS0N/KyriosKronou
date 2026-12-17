import { ServicesPage } from '../features/services/ServicesPage';
import { LogsPage } from '../features/logs/LogsPage';
import { NetworkPage } from '../features/network/NetworkPage';
import type { ComponentType } from 'react';
import {
  ClipboardList, Clock3, FileText, FolderSync, HardDriveDownload, LayoutDashboard, Network, Server, Settings, Trash2,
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
  /** Tela do catálogo de escopos do painel web; sem ela, a rota só existe no app. */
  webScreen?: string;
}

// Fonte única do menu: ordem, ícone, rótulo e tela. Antes isso vivia
// espalhado entre index.html (botões), app.js (switch) e i18n.js.
export const ROUTES = [
  { id: 'dashboard', label: 'nav.dashboard', icon: LayoutDashboard, component: DashboardPage, webScreen: 'monitor' },
  { id: 'tasks', label: 'nav.tasks', icon: Clock3, component: TasksPage, webScreen: 'tasks' },
  { id: 'backup', label: 'nav.backups', icon: HardDriveDownload, component: BackupsPage, webScreen: 'backups' },
  { id: 'sync', label: 'nav.sync', icon: FolderSync, component: SyncPage, webScreen: 'sync' },
  { id: 'retention', label: 'nav.retention', icon: Trash2, component: RetentionPage, webScreen: 'retention' },
  { id: 'network', label: 'nav.network', icon: Network, component: NetworkPage, webScreen: 'network' },
  { id: 'services', label: 'nav.services', icon: Server, component: ServicesPage, webScreen: 'services' },
  { id: 'history', label: 'nav.history', icon: ClipboardList, component: HistoryPage, dividerBefore: true, webScreen: 'history' },
  { id: 'logs', label: 'nav.logs', icon: FileText, component: LogsPage, webScreen: 'logs' },
  { id: 'settings', label: 'nav.settings', icon: Settings, component: SettingsPage },
] as const satisfies readonly Route[];

export type RouteId = (typeof ROUTES)[number]['id'];

/** Rotas que a conta do painel web pode ver: precisa de `<tela>:view`. */
export function webRoutes(scopes: readonly string[]): Route[] {
  return (ROUTES as readonly Route[]).filter((r) => r.webScreen && scopes.includes(`${r.webScreen}:view`));
}
