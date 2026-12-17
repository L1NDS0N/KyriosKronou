import { useMemo, useState } from 'react';
import { CalendarClock, FolderOpen, History, Pencil, Play, Plus, ShieldCheck, Trash2 } from 'lucide-react';
import { api, EVENTS } from '../../api/client';
import type { RetentionProfile, RetentionRun } from '../../api/types';
import { RunningBadge } from '../runs/RunningBadge';
import { Badge, Button, Callout, Card, DataTable, EmptyState, SearchInput, Toggle, Toolbar, type Column } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useEvent } from '../../hooks/useEvent';
import { useI18n } from '../../i18n';
import { errorText, formatBytes, formatDateTime, formatDuration, maybeKey } from '../../lib/format';
import { StatusBadge } from '../history/StatusBadge';
import { RetentionFormModal } from './RetentionFormModal';

type Editing = { profile?: RetentionProfile } | null;

export function RetentionPage() {
  const { t, lang } = useI18n();
  const profiles = useAsync(() => api.retention.list());
  const runs = useAsync(() => api.retention.history(50));
  const [query, setQuery] = useState('');
  const [editing, setEditing] = useState<Editing>(null);
  const [running, setRunning] = useState<Set<string>>(new Set());
  const [actionError, setActionError] = useState<string | null>(null);

  const reloadAll = () => { void profiles.reload(); void runs.reload(); };
  useEvent<RetentionRun>(EVENTS.retentionFinished, reloadAll);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (profiles.data ?? []).filter((p) => !q || p.name.toLowerCase().includes(q) || p.folderPath.toLowerCase().includes(q));
  }, [profiles.data, query]);

  const act = async (fn: () => Promise<unknown>) => {
    setActionError(null);
    try { await fn(); reloadAll(); } catch (e) { setActionError(errorText(t, e)); }
  };

  // Apagar é irreversível: mostra a conta exata da prévia antes de executar.
  const runNow = (p: RetentionProfile) => {
    const mark = (on: boolean) => setRunning((s) => { const n = new Set(s); if (on) n.add(p.id); else n.delete(p.id); return n; });
    mark(true);
    void act(async () => {
      const plan = await api.retention.preview(p.folderPath, p.policy);
      if (plan.delete.length === 0) { window.alert(t('retention.confirmNothing', { name: p.name })); return; }
      if (!window.confirm(t('retention.confirmRun', { name: p.name, n: plan.delete.length, size: formatBytes(plan.deleteBytes), folder: p.folderPath }))) return;
      await api.retention.runNow(p.id);
    }).finally(() => mark(false));
  };

  const remove = (p: RetentionProfile) => {
    if (window.confirm(t('common.confirmDelete', { name: p.name }))) void act(() => api.retention.remove(p.id));
  };

  const rules = (p: RetentionProfile) => {
    const x = p.policy;
    return [
      x.byAge && `${t('retention.byAge')} ${x.keepDays}d`, x.byCount && `${t('retention.byCount')} ${x.keepCount}`, x.bySize && `${t('retention.bySize')} ${x.freeGb} GB`,
      x.byWeekly && `${t('retention.weeklyKeepWeeks')} ${x.weeklyKeepWeeks}`, x.byBiweekly && `${t('retention.biweeklyKeepPeriods')} ${x.biweeklyKeepPeriods}`, x.byMonthly && `${t('retention.monthlyKeepMonths')} ${x.monthlyKeepMonths}`,
    ].filter(Boolean).join(' · ');
  };

  const columns: Column<RetentionRun>[] = [
    { key: 'when', header: t('history.when'), width: '140px', render: (r) => formatDateTime(lang, r.startedAt) },
    { key: 'profile', header: t('retention.profile'), render: (r) => r.profileName },
    { key: 'status', header: t('history.status'), width: '120px', render: (r) => <StatusBadge status={r.status} /> },
    {
      key: 'result', header: t('retention.result'),
      render: (r) => r.error
        ? <span style={{ color: 'var(--red)' }}>{maybeKey(t, r.error)}</span>
        : (
          <div className="list-item-meta">
            <span>{t('retention.deleted')}: {r.deleted}/{r.planned}</span>
            {r.failed.length > 0 && <span style={{ color: 'var(--red)' }} title={r.failed.map((f) => `${f.rel}: ${maybeKey(t, f.message)}`).join('\n')}>{t('retention.failed', { n: r.failed.length })}</span>}
          </div>
        ),
    },
    { key: 'freed', header: t('retention.freed'), width: '100px', render: (r) => formatBytes(r.freed) },
    { key: 'dur', header: t('history.duration'), width: '90px', render: (r) => formatDuration(r.durationMs) },
  ];

  return (
    <>
      <Toolbar
        left={<SearchInput value={query} onChange={setQuery} placeholder={t('common.search')} />}
        right={<Button variant="primary" icon={Plus} onClick={() => setEditing({})}>{t('retention.new')}</Button>}
      />
      {(profiles.error || actionError) && <Callout tone="red">{actionError ?? errorText(t, profiles.error)}</Callout>}
      {profiles.data && visible.length === 0 && <EmptyState icon={Trash2} title={t('retention.emptyTitle')} text={t('retention.emptyText')} />}

      {visible.map((p) => {
        const busy = running.has(p.id);
        return (
          <article key={p.id} className="list-item">
            <div className="list-item-main">
              <div className="list-item-title">
                {p.name}
                <Badge tone={p.enabled ? 'green' : 'red'}>{p.enabled ? t('common.enabled') : t('common.disabled')}</Badge>
                {p.lastStatus && <StatusBadge status={p.lastStatus} />}
                <RunningBadge targetId={p.id} />
              </div>
              <div className="list-item-meta">
                <span><FolderOpen aria-hidden />{p.folderPath}</span>
                <span><ShieldCheck aria-hidden />{p.policy.enabled ? rules(p) : t('retention.policyEnabledHint')}</span>
                <span><CalendarClock aria-hidden />{p.cronExpression}</span>
                <span><History aria-hidden />{p.lastRun ? t('retention.lastRun', { when: formatDateTime(lang, p.lastRun) }) : t('retention.never')}</span>
              </div>
            </div>
            <div className="list-item-actions">
              <Toggle label={t('retention.enabledLabel')} checked={p.enabled} onChange={(v) => void act(() => api.retention.setEnabled(p.id, v))} />
              <Button size="sm" icon={Play} disabled={busy} onClick={() => runNow(p)}>{busy ? t('retention.running') : t('retention.runNow')}</Button>
              <Button size="sm" icon={Pencil} aria-label={t('common.edit')} title={t('common.edit')} onClick={() => setEditing({ profile: p })} />
              <Button size="sm" variant="danger" icon={Trash2} aria-label={t('common.delete')} title={t('common.delete')} onClick={() => remove(p)} />
            </div>
          </article>
        );
      })}

      <Card title={t('retention.history')} icon={History} flush>
        <DataTable columns={columns} rows={runs.data ?? []} rowKey={(r) => r.id} empty={<EmptyState icon={History} title={t('retention.historyEmpty')} />} />
      </Card>

      {editing && <RetentionFormModal profile={editing.profile} onClose={() => setEditing(null)} onSaved={() => { setEditing(null); reloadAll(); }} />}
    </>
  );
}
