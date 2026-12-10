import { Fragment } from 'react';
import { useI18n } from '../../i18n';
import { ROUTES, type Route, type RouteId } from '../../app/routes';

export function Sidebar({ current, onNavigate }: { current: RouteId; onNavigate(id: RouteId): void }) {
  const { t } = useI18n();
  return (
    <nav className="sidebar">
      <div className="sidebar-nav">
        {(ROUTES as readonly Route[]).map((r) => (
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
