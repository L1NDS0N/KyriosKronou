import { useMemo, useState } from 'react';
import { CalendarDays, ChevronLeft, ChevronRight, RefreshCw } from 'lucide-react';
import { api } from '../../api/client';
import type { CalendarData, Occurrence, ScheduleKind } from '../../api/types';
import { useNavigate } from '../../app/navigation';
import { Button, Callout, Card, EmptyState, Toggle, Toolbar } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n, type Lang } from '../../i18n';
import { errorText, formatDuration } from '../../lib/format';
import { useRunFinished } from '../tasks/useRunEvents';
import { daysBetween, dayKey, endOfDay, KIND_ROUTE, MAX_OCCURRENCES_PER_SOURCE, shiftAnchor, viewRange, type CalendarView } from './range';

const VIEWS: CalendarView[] = ['month', 'week', 'agenda', 'load'];
const KINDS: ScheduleKind[] = ['task', 'backup', 'sync', 'retention'];
/** Chips por dia na grade do mês; o resto vai para o painel do dia. */
const MONTH_CHIPS = 3;

const timeOf = (lang: Lang, iso: string) => new Intl.DateTimeFormat(lang, { hour: '2-digit', minute: '2-digit' }).format(new Date(iso));

export function CalendarPage() {
  const { t, lang } = useI18n();
  const [view, setView] = useState<CalendarView>('month');
  const [anchor, setAnchor] = useState(() => new Date());
  const [includeDisabled, setIncludeDisabled] = useState(false);
  const [kinds, setKinds] = useState<Set<ScheduleKind>>(() => new Set(KINDS));
  const [selected, setSelected] = useState<string | null>(null);

  const { from, to } = viewRange(view, anchor);
  const data = useAsync(
    () => api.schedule.calendar(from.toISOString(), endOfDay(to).toISOString(), includeDisabled),
    [from.getTime(), to.getTime(), includeDisabled],
  );
  useRunFinished(() => void data.reload());

  // Filtro de tipo no cliente: trocar não refaz a consulta.
  const days = useMemo(() => {
    const out: Record<string, Occurrence[]> = {};
    for (const [k, list] of Object.entries(data.data?.days ?? {})) {
      const kept = list.filter((o) => kinds.has(o.kind));
      if (kept.length) out[k] = kept;
    }
    return out;
  }, [data.data, kinds]);

  const go = (v: CalendarView) => { setView(v); setSelected(null); };
  const shift = (dir: 1 | -1) => { setAnchor((a) => shiftAnchor(view, a, dir)); setSelected(null); };
  const toggleKind = (k: ScheduleKind) => setKinds((s) => { const n = new Set(s); if (n.has(k)) n.delete(k); else n.add(k); return n; });

  const title = view === 'month'
    ? new Intl.DateTimeFormat(lang, { month: 'long', year: 'numeric' }).format(anchor)
    : `${new Intl.DateTimeFormat(lang, { dateStyle: 'medium' }).format(from)} – ${new Intl.DateTimeFormat(lang, { dateStyle: 'medium' }).format(to)}`;

  return (
    <>
      <Toolbar
        left={
          <>
            <div className="segmented" role="group" aria-label={t('calendar.viewLabel')}>
              {VIEWS.map((v) => (
                <button key={v} type="button" className="btn" data-size="sm" aria-pressed={view === v} data-variant={view === v ? 'primary' : undefined} onClick={() => go(v)}>
                  {t(`calendar.views.${v}`)}
                </button>
              ))}
            </div>
            <Button size="sm" icon={ChevronLeft} aria-label={t('calendar.prev')} title={t('calendar.prev')} onClick={() => shift(-1)} />
            <Button size="sm" onClick={() => { setAnchor(new Date()); setSelected(null); }}>{t('calendar.today')}</Button>
            <Button size="sm" icon={ChevronRight} aria-label={t('calendar.next')} title={t('calendar.next')} onClick={() => shift(1)} />
            <span className="cal-title">{title}</span>
          </>
        }
        right={
          <>
            <div className="segmented" role="group" aria-label={t('calendar.filterLabel')}>
              {KINDS.map((k) => (
                <button key={k} type="button" className="btn cal-kind-btn" data-kind={k} data-size="sm" aria-pressed={kinds.has(k)} onClick={() => toggleKind(k)}>
                  {t(`calendar.kinds.${k}`)}
                </button>
              ))}
            </div>
            <label className="cal-inline-toggle">
              <Toggle label={t('calendar.showDisabled')} checked={includeDisabled} onChange={setIncludeDisabled} />
              <span>{t('calendar.showDisabled')}</span>
            </label>
            <Button size="sm" icon={RefreshCw} aria-label={t('common.refresh')} title={t('common.refresh')} onClick={() => void data.reload()} />
          </>
        }
      />

      {data.error ? <Callout tone="red">{errorText(t, data.error)}</Callout> : null}
      {data.data && <Summary data={data.data} />}

      {data.data && view === 'month' && <MonthView anchor={anchor} from={from} days={days} selected={selected} onSelect={setSelected} />}
      {data.data && view === 'week' && <WeekView from={from} to={to} days={days} />}
      {data.data && view === 'agenda' && <AgendaView from={from} to={to} days={days} />}
      {data.data && view === 'load' && <LoadView days={days} />}
    </>
  );
}

function Summary({ data }: { data: CalendarData }) {
  const { t } = useI18n();
  const names = data.truncated.map((x) => x.name);
  return (
    <>
      <p className="cal-summary">{t('calendar.totals', { ...data.totals })}</p>
      {names.length > 0 && <Callout>{t('calendar.truncated', { n: MAX_OCCURRENCES_PER_SOURCE, names: names.join(', ') })}</Callout>}
    </>
  );
}

/** Uma execução: clicar abre a tela do item. */
function Chip({ o, withTime = true }: { o: Occurrence; withTime?: boolean }) {
  const { t, lang } = useI18n();
  const navigate = useNavigate();
  const kind = t(`calendar.kinds.${o.kind}`);
  const state = t(`calendar.states.${o.state}`);
  const tip = [o.name, timeOf(lang, o.at), state, o.cron, o.durationMs != null ? formatDuration(o.durationMs) : null, o.message].filter(Boolean).join(' · ');
  return (
    <button type="button" className="cal-chip" data-kind={o.kind} data-state={o.state} data-disabled={!o.enabled || undefined} title={tip}
      aria-label={t('calendar.open', { name: `${o.name} (${timeOf(lang, o.at)}, ${state})`, kind })} onClick={() => navigate(KIND_ROUTE[o.kind])}>
      <span className="cal-dot" aria-hidden />
      {withTime && <span className="cal-chip-time">{timeOf(lang, o.at)}</span>}
      <span className="cal-chip-name">{o.name}</span>
    </button>
  );
}

function weekdayNames(lang: Lang): string[] {
  // 2024-01-07 é domingo.
  return Array.from({ length: 7 }, (_, i) => new Intl.DateTimeFormat(lang, { weekday: 'short' }).format(new Date(2024, 0, 7 + i)));
}

function MonthView({ anchor, from, days, selected, onSelect }: { anchor: Date; from: Date; days: Record<string, Occurrence[]>; selected: string | null; onSelect(k: string | null): void }) {
  const { t, lang } = useI18n();
  const today = dayKey(new Date());
  const cells = daysBetween(from, new Date(from.getFullYear(), from.getMonth(), from.getDate() + 41));
  return (
    <>
      <div className="cal-month" role="grid">
        {weekdayNames(lang).map((w) => <div key={w} className="cal-weekday" role="columnheader">{w}</div>)}
        {cells.map((d) => {
          const k = dayKey(d);
          const items = days[k] ?? [];
          const label = new Intl.DateTimeFormat(lang, { dateStyle: 'full' }).format(d);
          return (
            <div key={k} className="cal-day" role="gridcell" data-outside={d.getMonth() !== anchor.getMonth() || undefined} data-today={k === today || undefined} data-selected={k === selected || undefined}>
              <button type="button" className="cal-day-num" aria-label={label} onClick={() => onSelect(k === selected ? null : k)}>{d.getDate()}</button>
              {items.slice(0, MONTH_CHIPS).map((o, i) => <Chip key={i} o={o} />)}
              {items.length > MONTH_CHIPS && (
                <button type="button" className="cal-more" onClick={() => onSelect(k)}>{t('calendar.more', { n: items.length - MONTH_CHIPS })}</button>
              )}
            </div>
          );
        })}
      </div>
      {selected && (
        <Card title={new Intl.DateTimeFormat(lang, { dateStyle: 'full' }).format(new Date(`${selected}T12:00:00`))} icon={CalendarDays}>
          <DayList items={days[selected] ?? []} />
        </Card>
      )}
    </>
  );
}

function DayList({ items }: { items: Occurrence[] }) {
  const { t, lang } = useI18n();
  if (items.length === 0) return <p className="cal-summary">{t('calendar.dayEmpty')}</p>;
  return (
    <ul className="cal-list">
      {items.map((o, i) => (
        <li key={i}>
          <span className="cal-list-time mono">{timeOf(lang, o.at)}</span>
          <span className="cal-list-kind">{t(`calendar.kinds.${o.kind}`)}</span>
          <Chip o={o} withTime={false} />
          <span className="cal-list-meta">
            {t(`calendar.states.${o.state}`)}
            {!o.enabled && ` · ${t('calendar.disabledTag')}`}
            {o.durationMs != null && ` · ${formatDuration(o.durationMs)}`}
            {o.cron && <> · <span className="mono">{o.cron}</span></>}
            {o.message && ` · ${o.message}`}
          </span>
        </li>
      ))}
    </ul>
  );
}

function WeekView({ from, to, days }: { from: Date; to: Date; days: Record<string, Occurrence[]> }) {
  const { t, lang } = useI18n();
  const cols = daysBetween(from, to);
  // Só as horas que têm algo: 24 linhas quase vazias escondiam o que importa.
  const hours = [...new Set(cols.flatMap((d) => (days[dayKey(d)] ?? []).map((o) => new Date(o.at).getHours())))].sort((a, b) => a - b);
  if (hours.length === 0) return <EmptyState icon={CalendarDays} title={t('calendar.empty')} />;
  const today = dayKey(new Date());
  return (
    <div className="cal-week" role="grid">
      <div className="cal-week-corner" />
      {cols.map((d) => (
        <div key={dayKey(d)} className="cal-weekday" role="columnheader" data-today={dayKey(d) === today || undefined}>
          {new Intl.DateTimeFormat(lang, { weekday: 'short', day: 'numeric' }).format(d)}
        </div>
      ))}
      {hours.map((h) => (
        <WeekRow key={h} hour={h} cols={cols} days={days} />
      ))}
    </div>
  );
}

function WeekRow({ hour, cols, days }: { hour: number; cols: Date[]; days: Record<string, Occurrence[]> }) {
  return (
    <>
      <div className="cal-week-hour mono">{String(hour).padStart(2, '0')}h</div>
      {cols.map((d) => (
        <div key={dayKey(d)} className="cal-week-cell" role="gridcell">
          {(days[dayKey(d)] ?? []).filter((o) => new Date(o.at).getHours() === hour).map((o, i) => <Chip key={i} o={o} />)}
        </div>
      ))}
    </>
  );
}

function AgendaView({ from, to, days }: { from: Date; to: Date; days: Record<string, Occurrence[]> }) {
  const { t, lang } = useI18n();
  const list = daysBetween(from, to).filter((d) => days[dayKey(d)]);
  if (list.length === 0) return <EmptyState icon={CalendarDays} title={t('calendar.empty')} />;
  return (
    <>
      {list.map((d) => (
        <Card key={dayKey(d)} title={new Intl.DateTimeFormat(lang, { dateStyle: 'full' }).format(d)}>
          <DayList items={days[dayKey(d)]} />
        </Card>
      ))}
    </>
  );
}

function LoadView({ days }: { days: Record<string, Occurrence[]> }) {
  const { t } = useI18n();
  // Recontado no cliente para respeitar o filtro de tipo.
  const hours = new Array<number>(24).fill(0);
  for (const list of Object.values(days)) for (const o of list) hours[new Date(o.at).getHours()]++;
  const max = Math.max(1, ...hours);
  return (
    <Card title={t('calendar.loadTitle')} icon={CalendarDays}>
      <p className="cal-summary">{t('calendar.loadHint')}</p>
      <div className="cal-load" role="list">
        {hours.map((n, h) => (
          <div key={h} className="cal-load-col" role="listitem" aria-label={t('calendar.hourBar', { h, n })} title={t('calendar.hourBar', { h, n })}>
            <span className="cal-load-n">{n || ''}</span>
            <div className="cal-load-bar" data-peak={n === max && n > 0 || undefined} style={{ height: `${(n / max) * 100}%` }} />
            <span className="cal-load-h mono">{String(h).padStart(2, '0')}</span>
          </div>
        ))}
      </div>
    </Card>
  );
}
