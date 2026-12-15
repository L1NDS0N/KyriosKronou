import type { LiveStatus, RunKind } from '../../api/types';
import type { MessageKey } from '../../i18n';
import { maybeKey } from '../../lib/format';
import type { Tone } from '../../components/ui';

type T = (key: MessageKey, vars?: Record<string, string | number>) => string;

export const kindLabel = (t: T, k: RunKind) => t(`runs.kind.${k}`);
export const statusLabel = (t: T, s: LiveStatus) => t(`runs.status.${s}`);
/** Passo vem do núcleo como `runs.step.database|vendas`. */
export const stepLabel = (t: T, label: string) => (label ? maybeKey(t, label) : '');

export const statusTone = (s: LiveStatus): Tone | undefined =>
  s === 'success' ? 'green' : s === 'running' || s === 'partial' ? 'amber' : s === 'failed' || s === 'abandoned' ? 'red' : undefined;

export function elapsed(ms: number): string {
  const secs = Math.max(0, Math.round(ms / 1000));
  if (secs < 60) return `${secs}s`;
  return `${Math.floor(secs / 60)}m ${String(secs % 60).padStart(2, '0')}s`;
}
