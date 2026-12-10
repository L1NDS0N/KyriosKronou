import type { LucideIcon } from 'lucide-react';

export type Tone = 'primary' | 'green' | 'amber' | 'red';

interface Props {
  label: string;
  value: number | string;
  icon: LucideIcon;
  tone?: Tone;
}

export function StatCard({ label, value, icon: Icon, tone = 'primary' }: Props) {
  return (
    <div className="stat" data-tone={tone === 'primary' ? undefined : tone}>
      <div className="stat-glow" />
      <div className="stat-icon"><Icon aria-hidden /></div>
      <div>
        <div className="stat-label">{label}</div>
        <div className="stat-value">{value}</div>
      </div>
    </div>
  );
}

export function StatsGrid({ children }: { children: React.ReactNode }) {
  return <div className="stats-grid">{children}</div>;
}
