import { useMemo, useState } from 'react';
import { ArrowRight, CalendarClock, Eye, Radar, FolderOpen, FolderSync, History, Link2, Pencil, Play, Plus, Trash2 } from 'lucide-react';
import { api, EVENTS } from '../../api/client';
import type { SyncPreview, SyncProfile, SyncProgressEvent, SyncRun } from '../../api/types';
import { Badge, Button, Callout, Card, DataTable, EmptyState, Modal, SearchInput, Toggle, Toolbar, type Column } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useEvent } from '../../hooks/useEvent';
import { useI18n } from '../../i18n';
import { errorText, formatBytes, formatDateTime, formatDuration, maybeKey } from '../../lib/format';
import { StatusBadge } from '../history/StatusBadge';
import { SyncFormModal } from './SyncFormModal';
import { RunningBadge } from '../runs/RunningBadge';
import { refreshRuns } from '../runs/store';

import { SyncPreviewView } from './SyncPreviewView';

type Editing = { profile?: SyncProfile } | null;

export function destLabel(p: SyncProfile): string {
  const d = p.dest;
  if (d.engine === 'local' || d.engine === 'smb') return d.path;
  return `${d.engine}://${d.host}${d.port ? `:${d.port}` : ''}${d.path.startsWith('/') ? '' : '/'}${d.path}`;
}

export function SyncPage() {
  const { t, lang } = useI18n();
  const profiles = useAsync(() => api.sync.list());
  const runs = useAsync(() => api.sync.history(50));
  const tasks = useAsync(() => api.tasks.list());
  const [query, setQuery] = useState('');
  const [editing, setEditing] = useState<Editing>(null);
  const [preview, setPreview] = useState<{ profile: SyncProfile; data?: SyncPreview; error?: string } | null>(null);
  /** perfil → progresso (null = começando). */
  const [running, setRunning] = useState<Record<string, SyncProgressEvent | null>>({});
  const [actionError, setActionError] = useState<string | null>(null);

  const reloadAll = () => { void profiles.reload(); void runs.reload(); };
  const stop = (id: string) => setRunning((r) => { const n = { ...r }; delete n[id]; return n; });
  // Execuções da agenda e de tarefas também aparecem, não só as do botão.
  useEvent<SyncProgressEvent>(EVENTS.syncProgress, (e) => setRunning((r) => ({ ...r, [e.profileId]: e })));
  useEvent<SyncRun>(EVENTS.syncFinished, (run) => { stop(run.profileId); reloadAll(); });

  const taskName = (id: string | null) => (id ? (tasks.data ?? []).find((x) => x.id === id)?.name ?? id : null);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (profiles.data ?? []).filter((p) => !q || p.name.toLowerCase().includes(q) || p.sourcePath.toLowerCase().includes(q) || destLabel(p).toLowerCase().includes(q));
  }, [profiles.data, query]);

  const act = async (fn: () => Promise<unknown>) => {
    setActionError(null);
    try { await fn(); reloadAll(); } catch (e) { setActionError(errorText(t, e)); }
  };

  const simulate = async (p: SyncProfile) => {
    setPreview({ profile: p });
    try { setPreview({ profile: p, data: await api.sync.preview(p.id) }); } catch (e) { setPreview({ profile: p, error: errorText(t, e) }); }
  };

  // Só pergunta quando a execução vai APAGAR algo no destino (espelho ou
  // limpeza); copiar não destrói nada e não merece um diálogo a mais.
  const runNow = (p: SyncProfile) => {
    setRunning((r) => ({ ...r, [p.id]: null }));
    void act(async () => {
      if (p.mirror || p.retention.enabled) {
        const pv = await api.sync.preview(p.id);
        const n = pv.plan.delete.length + pv.retention.length;
        if (n > 0 && !window.confirm(t('sync.confirmRun', { name: p.name, n, dest: destLabel(p) }))) return;
      }
      window.setTimeout(refreshRuns, 300);
      await api.sync.runNow(p.id);
    }).finally(() => stop(p.id));
  };

  const remove = (p: SyncProfile) => {
    if (window.confirm(t('common.confirmDelete', { name: p.name }))) void act(() => api.sync.remove(p.id));
  };

  const columns: Column<SyncRun>[] = [
    { key: 'when', header: t('history.when'), width: '140px', render: (r) => formatDateTime(lang, r.startedAt) },
    { key: 'profile', header: t('sync.profile'), render: (r) => r.profileName },
    { key: 'trigger', header: t('sync.trigger'), width: '90px', render: (r) => t(`sync.triggers.${r.trigger}`) },
    { key: 'status', header: t('history.status'), width: '120px', render: (r) => <StatusBadge status={r.status} /> },
    {
      key: 'result', header: t('sync.result'),
      render: (r) => r.error
        ? <span style={{ color: 'var(--red)' }}>{maybeKey(t, r.error)}</span>
        : (
          <div className="list-item-meta">
            <span>{t('sync.copied')}: {r.copied} ({formatBytes(r.copiedBytes)})</span>
            {r.deleted > 0 && <span>{r.deleted} {t('sync.deleted')}</span>}
            {r.retentionDeleted > 0 && <span>{r.retentionDeleted} {t('sync.cleaned')} ({formatBytes(r.retentionFreed)})</span>}
            {r.retentionError && <span style={{ color: 'var(--red)' }}>{maybeKey(t, r.retentionError)}</span>}
            {r.failed.length > 0 && <span style={{ color: 'var(--red)' }} title={r.failed.map((f) => `${f.rel}: ${maybeKey(t, f.message)}`).join('\n')}>{t('sync.failed', { n: r.failed.length })}</span>}
          </div>
        ),
    },
    { key: 'dur', header: t('history.duration'), width: '90px', render: (r) => formatDuration(r.durationMs) },
  ];

  return (
    <>
      <Toolbar
        left={<SearchInput value={query} onChange={setQuery} placeholder={t('common.search')} />}
        right={<Button variant="primary" icon={Plus} onClick={() => setEditing({})}>{t('sync.new')}</Button>}
      />
      {(profiles.error || actionError) && <Callout tone="red">{actionError ?? errorText(t, profiles.error)}</Callout>}
      {profiles.data && visible.length === 0 && <EmptyState icon={FolderSync} title={t('sync.emptyTitle')} text={t('sync.emptyText')} />}

      {visible.map((p) => {
        const busy = p.id in running;
        const prog = running[p.id];
        const trigger = taskName(p.triggerTaskId);
        return (
          <article key={p.id} className="list-item">
            <div className="list-item-main">
              <div className="list-item-title">
                {p.name}
                <Badge tone={p.enabled ? 'green' : 'red'}>{p.enabled ? t('common.enabled') : t('common.disabled')}</Badge>
                <Badge>{t(`sync.engines.${p.dest.engine}`)}</Badge>
                {p.lastStatus && <StatusBadge status={p.lastStatus} />}
                <RunningBadge targetId={p.id} />
              </div>
              <div className="list-item-meta">
                <span><FolderOpen aria-hidden />{p.sourcePath}<ArrowRight aria-hidden />{destLabel(p)}</span>
                <span><CalendarClock aria-hidden />{p.cronExpression || t('sync.cronOff')}</span>
                {p.watchEnabled && <span><Radar aria-hidden />{t('sync.watching')}</span>}
                {trigger && <span><Link2 aria-hidden />{t('sync.triggerTask')}: {trigger}</span>}
                <span><History aria-hidden />{p.lastRun ? t('sync.lastRun', { when: formatDateTime(lang, p.lastRun) }) : t('sync.never')}</span>
              </div>
            </div>
            <div className="list-item-actions">
              <Toggle label={t('sync.enabledLabel')} checked={p.enabled} onChange={(v) => void act(() => api.sync.setEnabled(p.id, v))} />
              <Button size="sm" icon={Eye} onClick={() => void simulate(p)}>{t('sync.preview')}</Button>
              <Button size="sm" icon={Play} disabled={busy} onClick={() => runNow(p)}>
                {busy ? (prog ? t('sync.running', { done: prog.done, total: prog.total }) : t('sync.starting')) : t('sync.runNow')}
              </Button>
              <Button size="sm" icon={Pencil} aria-label={t('common.edit')} title={t('common.edit')} onClick={() => setEditing({ profile: p })} />
              <Button size="sm" variant="danger" icon={Trash2} aria-label={t('common.delete')} title={t('common.delete')} onClick={() => remove(p)} />
            </div>
          </article>
        );
      })}

      <Card title={t('sync.history')} icon={History} flush>
        <DataTable columns={columns} rows={runs.data ?? []} rowKey={(r) => r.id} empty={<EmptyState icon={History} title={t('sync.historyEmpty')} />} />
      </Card>

      {editing && <SyncFormModal profile={editing.profile} onClose={() => setEditing(null)} onSaved={() => { setEditing(null); reloadAll(); }} />}
      {preview && (
        <Modal title={t('sync.previewTitle', { name: preview.profile.name })} icon={Eye} onClose={() => setPreview(null)} footer={<Button onClick={() => setPreview(null)}>{t('common.cancel')}</Button>}>
          {preview.error && <Callout tone="red">{preview.error}</Callout>}
          {!preview.data && !preview.error && <p>{t('common.loading')}</p>}
          {preview.data && <SyncPreviewView preview={preview.data} />}
        </Modal>
      )}
    </>
  );
}
