import type { ReactNode } from 'react';
import { Search } from 'lucide-react';

export function Toolbar({ left, right }: { left?: ReactNode; right?: ReactNode }) {
  return (
    <div className="toolbar">
      <div className="toolbar-group">{left}</div>
      <div className="toolbar-group">{right}</div>
    </div>
  );
}

export function SearchInput({ value, onChange, placeholder }: { value: string; onChange(v: string): void; placeholder: string }) {
  return (
    <div className="search">
      <Search aria-hidden />
      <input className="input" type="search" value={value} placeholder={placeholder} aria-label={placeholder} onChange={(e) => onChange(e.target.value)} />
    </div>
  );
}
