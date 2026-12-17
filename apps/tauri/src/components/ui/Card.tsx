import type { ReactNode } from 'react';
import type { LucideIcon } from 'lucide-react';

interface Props {
  title?: ReactNode;
  icon?: LucideIcon;
  actions?: ReactNode;
  flush?: boolean;
  children: ReactNode;
}

export function Card({ title, icon: Icon, actions, flush, children }: Props) {
  return (
    <section className="card">
      {(title || actions) && (
        <header className="card-header">
          <h3 className="card-title">{Icon && <Icon aria-hidden />}{title}</h3>
          {actions}
        </header>
      )}
      <div className="card-body" data-flush={flush || undefined}>{children}</div>
    </section>
  );
}
