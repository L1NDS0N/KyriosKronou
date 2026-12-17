import { Fragment } from 'react';
import { useI18n } from '../../i18n';
import { ROUTES, type Route, type RouteId } from '../../app/routes';

export function Sidebar({ current, onNavigate, routes = ROUTES }: { current: RouteId; onNavigate(id: RouteId): void; routes?: readonly Route[] }) {
  const { t } = useI18n();
  return (
    <nav className="sidebar">
      <div className="sidebar-nav">
        {routes.map((r) => (
          <Fragment key={r.id}>
            {r.dividerBefore && <div className="sidebar-divider" />}
            <button type="button" className="nav-btn" aria-current={current === r.id ? 'page' : undefined} onClick={() => onNavigate(r.id as RouteId)}>
              <r.icon aria-hidden /><span>{t(r.label)}</span>
            </button>
          </Fragment>
        ))}
      </div>
    </nav>
  );
}
