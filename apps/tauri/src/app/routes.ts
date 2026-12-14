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
import { placeholder } from '../features/placeholder/ComingSoonPage';
import { SettingsPage } from '../features/settings/SettingsPage';

export interface Route {
  id: string;
  label: MessageKey;
  icon: LucideIcon;
  component: ComponentType;
  dividerBefore?: boolean;
}

// Fonte única do menu: ordem, ícone, rótulo e tela. Antes isso vivia
// espalhado entre index.html (botões), app.js (switch) e i18n.js.
export const ROUTES = [
  { id: 'dashboard', label: 'nav.dashboard', icon: LayoutDashboard, component: DashboardPage },
  { id: 'tasks', label: 'nav.tasks', icon: Clock3, component: TasksPage },
  { id: 'backup', label: 'nav.backups', icon: HardDriveDownload, component: BackupsPage },
  { id: 'sync', label: 'nav.sync', icon: FolderSync, component: SyncPage },
  { id: 'retention', label: 'nav.retention', icon: Trash2, component: RetentionPage },
  { id: 'network', label: 'nav.network', icon: Network, component: NetworkPage },
  { id: 'services', label: 'nav.services', icon: Server, component: placeholder('nav.services') },
  { id: 'history', label: 'nav.history', icon: ClipboardList, component: HistoryPage, dividerBefore: true },
  { id: 'logs', label: 'nav.logs', icon: FileText, component: LogsPage },
  { id: 'settings', label: 'nav.settings', icon: Settings, component: SettingsPage },
] as const satisfies readonly Route[];

export type RouteId = (typeof ROUTES)[number]['id'];
