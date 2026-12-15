import type { ReactNode } from 'react';
import { Background } from './Background';
import { Sidebar } from './Sidebar';
import { Titlebar } from './Titlebar';
import type { Route, RouteId } from '../../app/routes';

interface Props {
  route: RouteId;
  routes: Route[];
  onNavigate(id: RouteId): void;
  title: string;
  topbarRight?: ReactNode;
  /** Barra fixa no rodapé (execuções em andamento). */
  footer?: ReactNode;
  children: ReactNode;
}

export function AppShell({ route, routes, onNavigate, title, topbarRight, footer, children }: Props) {
  return (
    <>
      <Background />
      <Titlebar />
      <div className="app">
        <Sidebar current={route} routes={routes} onNavigate={onNavigate} />
        <main className="content">
          <header className="topbar">
            <h1 className="topbar-title">{title}</h1>
            <div className="topbar-right">{topbarRight}</div>
          </header>
          <div className="page-container">
            <div className="page" key={route}>{children}</div>
          </div>
          {footer}
        </main>
      </div>
    </>
  );
}
