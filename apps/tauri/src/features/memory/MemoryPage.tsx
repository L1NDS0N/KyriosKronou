import { useEffect, useState, type FormEvent } from 'react';
import { Gauge, History, MemoryStick, Save, Sparkles } from 'lucide-react';
import { api } from '../../api/client';
import type { MemoryConfig, MemoryRun, MemoryTrigger } from '../../api/types';
import { Button, Callout, Card, DataTable, EmptyState, Field, Input, Select, StatCard, StatsGrid, Textarea, Toggle, Toolbar, type Column } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText, formatBytes, formatDateTime, formatDuration, maybeKey } from '../../lib/format';
import { StatusBadge } from '../history/StatusBadge';
import { CronField } from '../tasks/CronField';

/** Leitura periódica: o uso muda sozinho e a limpeza roda no serviço, que
 *  não avisa a janela (só o banco é comum aos dois). */
const POLL_MS = 10_000;
const POLL_PENDING_MS = 2_000;

export const parseExcluded = (text: string) => text.split(/[\n,;]/).map((s) => s.trim()).filter(Boolean);

export function MemoryPage() {
  const { t, lang } = useI18n();
  const status = useAsync(() => api.memory.status());
  const runs = useAsync(() => api.memory.history(50));
  const config = useAsync(() => api.memory.config());
  const [form, setForm] = useState<MemoryConfig | null>(null);
  const [excludedText, setExcludedText] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (config.data && !form) { setForm(config.data); setExcludedText(config.data.excludedProcesses.join('\n')); }
  }, [config.data, form]);

  const pending = status.data?.pending ?? null;
  useEffect(() => {
    const id = setInterval(() => { void status.reload(); void runs.reload(); }, pending ? POLL_PENDING_MS : POLL_MS);
    return () => clearInterval(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pending?.id]);

  const set = <K extends keyof MemoryConfig>(k: K, v: MemoryConfig[K]) => setForm((f) => (f ? { ...f, [k]: v } : f));

  async function save(e?: FormEvent) {
    e?.preventDefault();
    if (!form) return;
    setSaving(true); setError(null); setNote(null);
    try {
      const saved = await api.memory.save({ ...form, excludedProcesses: parseExcluded(excludedText) });
      setForm(saved); setExcludedText(saved.excludedProcesses.join('\n'));
      setNote(t('memory.saved'));
    } catch (err) {
      setError(errorText(t, err));
    } finally {
      setSaving(false);
    }
  }

  async function runNow() {
    setError(null); setNote(null);
    try { await api.memory.requestRun(); setNote(t('memory.requested')); await status.reload(); } catch (err) { setError(errorText(t, err)); }
  }

  const cur = status.data?.current;
  const last = status.data?.lastRun;
  const num = (k: 'thresholdPercent' | 'hysteresisPercent' | 'sustainSecs' | 'cooldownMinutes', label: string, hint?: string) => (
    <Field label={label} hint={hint}>
      {(id, d) => <Input id={id} aria-describedby={d} type="number" value={form?.[k] ?? 0} onChange={(e) => set(k, Number(e.target.value))} />}
    </Field>
  );
  const check = (k: 'emptyWorkingSets' | 'flushModified' | 'purgeStandby' | 'combinePages', label: string) => (
    <div className="memory-action">
      <Toggle label={label} checked={!!form?.[k]} onChange={(v) => set(k, v)} />
      <span aria-hidden>{label}</span>
    </div>
  );

  const columns: Column<MemoryRun>[] = [
    { key: 'when', header: t('history.when'), width: '140px', render: (r) => formatDateTime(lang, r.startedAt) },
    { key: 'trigger', header: t('memory.triggerCol'), width: '110px', render: (r) => t(`memory.runTriggers.${r.trigger}`) },
    { key: 'status', header: t('history.status'), width: '110px', render: (r) => <StatusBadge status={r.status} /> },
    { key: 'before', header: t('memory.before'), width: '120px', render: (r) => (r.before ? `${formatBytes(r.before.available)} · ${r.before.loadPercent}%` : '—') },
    { key: 'after', header: t('memory.after'), width: '120px', render: (r) => (r.after ? `${formatBytes(r.after.available)} · ${r.after.loadPercent}%` : '—') },
    { key: 'freed', header: t('memory.freed'), width: '100px', render: (r) => (r.freed > 0 ? formatBytes(r.freed) : '0 B') },
    {
      key: 'result', header: t('memory.result'),
      render: (r) => (
        <div className="list-item-meta">
          <span>{t('memory.trimmed', { n: r.report.trimmed })}</span>
          <span>{t('memory.skipped', { n: r.report.excluded, m: r.report.inaccessible })}</span>
          {r.report.errors.map((e) => <span key={e} className="memory-error">{maybeKey(t, e)}</span>)}
        </div>
      ),
    },
    { key: 'dur', header: t('history.duration'), width: '80px', render: (r) => formatDuration(r.durationMs) },
  ];

  return (
    <>
      <Toolbar
        right={<Button variant="primary" icon={Sparkles} disabled={!!pending} onClick={() => void runNow()}>{t('memory.runNow')}</Button>}
      />
      <Callout>{t('memory.intro')}</Callout>
      {status.data && !status.data.serviceActive && <Callout>{t('memory.serviceMissing')}</Callout>}
      {pending && <Callout>{status.data?.serviceActive ? t('memory.requested') : t('memory.pendingNoService')}</Callout>}
      {(error || status.error || config.error) && <Callout tone="red">{error ?? errorText(t, status.error ?? config.error)}</Callout>}
      {note && !error && !pending && <Callout>{note}</Callout>}

      <StatsGrid>
        <StatCard label={t('memory.available')} icon={MemoryStick} tone="green" value={cur ? formatBytes(cur.available) : '—'} />
        <StatCard label={t('memory.used')} icon={Gauge} tone={cur && form && cur.loadPercent >= form.thresholdPercent ? 'red' : 'primary'} value={cur ? `${cur.loadPercent}%` : '—'} />
        <StatCard label={t('memory.total')} icon={MemoryStick} value={cur ? formatBytes(cur.total) : '—'} />
        <StatCard label={last ? t('memory.lastRun', { when: formatDateTime(lang, last.startedAt) }) : t('memory.never')} icon={Sparkles} tone="amber" value={last && last.freed > 0 ? `+${formatBytes(last.freed)}` : '—'} />
      </StatsGrid>

      {form && (
        <Card title={t('memory.config')} icon={MemoryStick} actions={<Button size="sm" variant="primary" icon={Save} disabled={saving} onClick={() => void save()}>{t('common.save')}</Button>}>
          <form onSubmit={save} className="memory-form">
            <Field label={t('memory.enabled')} hint={t('memory.enabledHint')}>{() => <Toggle label={t('memory.enabled')} checked={form.enabled} onChange={(v) => set('enabled', v)} />}</Field>
            <Field label={t('memory.trigger')}>
              {(id) => (
                <Select<MemoryTrigger> id={id} value={form.trigger} onChange={(v) => set('trigger', v)}
                  options={[{ value: 'schedule', label: t('memory.triggers.schedule') }, { value: 'usage', label: t('memory.triggers.usage') }]} />
              )}
            </Field>
            {form.trigger === 'schedule'
              ? <CronField value={form.cronExpression} onChange={(v) => set('cronExpression', v)} />
              : (
                <div className="memory-grid">
                  {num('thresholdPercent', t('memory.threshold'))}
                  {num('hysteresisPercent', t('memory.hysteresis'), t('memory.hysteresisHint', { n: Math.max(0, form.thresholdPercent - form.hysteresisPercent) }))}
                  {num('sustainSecs', t('memory.sustain'), t('memory.sustainHint'))}
                  {num('cooldownMinutes', t('memory.cooldown'))}
                </div>
              )}
            <h4 className="form-section">{t('memory.actions')}</h4>
            <div className="memory-actions">
              {check('emptyWorkingSets', t('memory.emptyWorkingSets'))}
              {check('flushModified', t('memory.flushModified'))}
              {check('purgeStandby', t('memory.purgeStandby'))}
              {check('combinePages', t('memory.combinePages'))}
            </div>
            {form.purgeStandby && <p className="field-hint">{t('memory.standbyHint')}</p>}
            <Field label={t('memory.excluded')} hint={t('memory.excludedHint')}>
              {(id, d) => <Textarea id={id} aria-describedby={d} rows={3} value={excludedText} onChange={(e) => setExcludedText(e.target.value)} />}
            </Field>
            <button type="submit" hidden />
          </form>
        </Card>
      )}

      <Card title={t('memory.history')} icon={History} flush>
        <DataTable columns={columns} rows={runs.data ?? []} rowKey={(r) => r.id} empty={<EmptyState icon={History} title={t('memory.historyEmpty')} />} />
      </Card>
    </>
  );
}
