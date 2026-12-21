import type { ReactNode } from 'react';
import { Info, TriangleAlert } from 'lucide-react';

export function Callout({ tone, children }: { tone?: 'red'; children: ReactNode }) {
  const Icon = tone === 'red' ? TriangleAlert : Info;
  return <div className="callout" data-tone={tone} role={tone === 'red' ? 'alert' : undefined}><Icon aria-hidden /><div>{children}</div></div>;
}
