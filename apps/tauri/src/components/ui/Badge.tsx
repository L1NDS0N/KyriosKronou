import type { ReactNode } from 'react';
import type { LucideIcon } from 'lucide-react';
import type { Tone } from './StatCard';

export function Badge({ tone, icon: Icon, children }: { tone?: Tone; icon?: LucideIcon; children: ReactNode }) {
  return (
    <span className="badge" data-tone={tone === 'primary' ? undefined : tone}>
      {Icon && <Icon aria-hidden />}
      {children}
    </span>
  );
}
