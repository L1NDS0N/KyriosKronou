// Contas de data da tela Calendário, fora do componente para serem testadas.
// Semana começa no domingo, como o dia-da-semana do cron (0 = domingo).
import type { ScheduleKind } from '../../api/types';

export type CalendarView = 'month' | 'week' | 'agenda' | 'load';

/** Espelho de `calendar::MAX_OCCURRENCES_PER_SOURCE` (kyrios-core). */
export const MAX_OCCURRENCES_PER_SOURCE = 500;

/** Agenda e carga olham duas semanas à frente. */
export const LOOKAHEAD_DAYS = 14;

/** Tela de cada tipo (ids de `routes.ts`). */
export const KIND_ROUTE: Record<ScheduleKind, string> = { task: 'tasks', backup: 'backup', sync: 'sync', retention: 'retention' };

const atMidnight = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate());
export const addDays = (d: Date, n: number) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);

/** Data LOCAL, igual ao `day` que o backend manda. */
export function dayKey(d: Date): string {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

/** Primeiro e último dia (inclusive) que a visão mostra. */
export function viewRange(view: CalendarView, anchor: Date): { from: Date; to: Date } {
  const a = atMidnight(anchor);
  if (view === 'month') {
    const first = new Date(a.getFullYear(), a.getMonth(), 1);
    const from = addDays(first, -first.getDay());
    // Sempre 6 semanas: a grade não muda de altura entre meses.
    return { from, to: addDays(from, 41) };
  }
  if (view === 'week') {
    const from = addDays(a, -a.getDay());
    return { from, to: addDays(from, 6) };
  }
  return { from: a, to: addDays(a, LOOKAHEAD_DAYS - 1) };
}

/** Avança/volta uma unidade da visão. */
export function shiftAnchor(view: CalendarView, anchor: Date, dir: 1 | -1): Date {
  if (view === 'month') return new Date(anchor.getFullYear(), anchor.getMonth() + dir, 1);
  return addDays(anchor, dir * (view === 'week' ? 7 : LOOKAHEAD_DAYS));
}

export function daysBetween(from: Date, to: Date): Date[] {
  const out: Date[] = [];
  for (let d = atMidnight(from); d <= to; d = addDays(d, 1)) out.push(d);
  return out;
}

/** Fim do último dia, para o pedido ao backend cobrir o dia todo. */
export function endOfDay(d: Date): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate(), 23, 59, 59, 999);
}
