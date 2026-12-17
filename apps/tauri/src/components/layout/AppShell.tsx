import type { ReactNode } from 'react';
import { Background } from './Background';
import { Sidebar } from './Sidebar';
import { Titlebar } from './Titlebar';
import type { Route, RouteId } from '../../app/routes';

interface Props {
  route: RouteId;
  onNavigate(id: RouteId): void;
  title: string;
  topbarRight?: ReactNode;
  routes?: readonly Route[];
  children: ReactNode;
}

export function AppShell({ route, onNavigate, title, topbarRight, routes, children }: Props) {
  return (
    <>
      <Background />
      <Titlebar />
      <div className="app">
        <Sidebar current={route} onNavigate={onNavigate} routes={routes} />
        <main className="content">
          <header className="topbar">
            <h1 className="topbar-title">{title}</h1>
            <div className="topbar-right">{topbarRight}</div>
          </header>
          <div className="page-container">
            <div className="page" key={route}>{children}</div>
          </div>
        </main>
      </div>
    </>
  );
}
