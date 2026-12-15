import { useMemo, useState } from 'react';
import { CalendarClock, Database, DatabaseBackup, Download, FileSearch, FileUp, FolderOpen, History, Pencil, Play, Plus, Trash2, Upload } from 'lucide-react';
import { api, EVENTS, isWeb } from '../../api/client';
import { ALL_DATABASES, type BackupProfile, type BackupRun, type BackupStepEvent } from '../../api/types';
import { Badge, Button, Callout, Card, DataTable, EmptyState, SearchInput, Toggle, Toolbar, type Column } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useEvent } from '../../hooks/useEvent';
import { useI18n } from '../../i18n';
import { errorText, formatBytes, formatDateTime, formatDuration, maybeKey } from '../../lib/format';
import { StatusBadge } from '../history/StatusBadge';
import { BackupFormModal } from './BackupFormModal';
import { RunningBadge } from '../runs/RunningBadge';
import { refreshRuns } from '../runs/store';

/** Nome do arquivo no caminho gravado no histórico. Só o NOME vai ao
 *  backend, que refaz o caminho pela pasta do perfil. */
export const fileName = (path: string) => path.split(/[\\/]/).pop() ?? '';
import { backupImportText, exportedText, transferErrorText } from '../transfer/messages';

type Editing = { profile?: BackupProfile } | null;

export function BackupsPage() {
  const { t, lang } = useI18n();
  const profiles = useAsync(() => api.backups.list());
  const runs = useAsync(() => api.backups.history(50));
  const stats = useAsync(() => api.files.backupStats());
  const [query, setQuery] = useState('');
  const [editing, setEditing] = useState<Editing>(null);
  /** perfil → banco em andamento ('' = começando). */
  const [running, setRunning] = useState<Record<string, string>>({});
  const [actionError, setActionError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const reloadAll = () => { void profiles.reload(); void runs.reload(); void stats.reload(); };
  const stop = (id: string) => setRunning((r) => { const n = { ...r }; delete n[id]; return n; });

  // Backups agendados também aparecem aqui, não só os disparados pelo botão.
  useEvent<BackupStepEvent>(EVENTS.backupStep, (e) => setRunning((r) => ({ ...r, [e.profileId]: e.database })));
  useEvent<BackupRun>(EVENTS.backupFinished, (run) => { stop(run.profileId); reloadAll(); });

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (profiles.data ?? []).filter((p) => !q || p.name.toLowerCase().includes(q) || p.host.toLowerCase().includes(q) || p.databases.some((d) => d.toLowerCase().includes(q)));
  }, [profiles.data, query]);

  const act = async (fn: () => Promise<unknown>) => {
    setActionError(null);
    try { await fn(); reloadAll(); } catch (e) { setActionError(errorText(t, e)); }
  };

  const runNow = (p: BackupProfile) => {
    setRunning((r) => ({ ...r, [p.id]: '' }));
    void act(() => api.backups.runNow(p.id)).finally(() => stop(p.id));
    window.setTimeout(refreshRuns, 300);
  };

  const exportProfile = async (p: BackupProfile) => {
    setActionError(null); setNotice(null);
    try { const r = await api.transfer.exportBackupProfile(p.id); if (r) setNotice(exportedText(t, r)); } catch (e) { setActionError(transferErrorText(t, e)); }
  };

  const importProfile = async () => {
    setActionError(null); setNotice(null);
    try { const r = await api.transfer.importBackupProfile(); if (r) { setNotice(backupImportText(t, r)); reloadAll(); } } catch (e) { setActionError(transferErrorText(t, e)); }
  };

  const remove = (p: BackupProfile) => {
    if (window.confirm(t('common.confirmDelete', { name: p.name }))) void act(() => api.backups.remove(p.id));
  };

  const dbLabel = (d: string) => (d === ALL_DATABASES ? t('backup.allDatabases') : d);

  const columns: Column<BackupRun>[] = [
    { key: 'when', header: t('history.when'), width: '140px', render: (r) => formatDateTime(lang, r.startedAt) },
    { key: 'profile', header: t('backup.profile'), render: (r) => r.profileName },
    { key: 'status', header: t('history.status'), width: '120px', render: (r) => <StatusBadge status={r.status} /> },
    {
      key: 'dbs', header: t('backup.databasesCol'),
      render: (r) => (
        <div className="list-item-meta">
          {r.results.map((x, i) => (
            <span key={i} title={x.filePath ?? undefined} style={{ color: x.success ? undefined : 'var(--red)' }}>
              {dbLabel(x.database) || '—'}: {x.remoteOnly ? t('backup.remoteOnly') : x.success ? formatBytes(x.size) : maybeKey(t, x.message)}
              {!isWeb && x.success && !x.remoteOnly && x.filePath && (
                <Button size="sm" icon={FileSearch} aria-label={t('artifact.show')} title={t('artifact.show')}
                  onClick={() => void act(() => api.files.revealBackup(r.profileId, fileName(x.filePath!)))} />
              )}
            </span>
          ))}
        </div>
      ),
    },
    {
      key: 'uploads', header: t('backup.uploadsCol'),
      render: (r) => {
        const ups = r.results.flatMap((x) => x.uploads ?? []);
        if (ups.length === 0) return '—';
        return (
          <div className="list-item-meta">
            {ups.map((u, i) => (
              <span key={i} title={u.success ? (u.remotePath ?? u.target) : maybeKey(t, u.message)} style={{ color: u.success ? 'var(--green)' : 'var(--red)' }}>
                {u.target}{u.success ? '' : `: ${maybeKey(t, u.message)}`}
              </span>
            ))}
          </div>
        );
      },
    },
    { key: 'size', header: t('backup.size'), width: '90px', render: (r) => formatBytes(r.totalSize) },
    { key: 'dur', header: t('history.duration'), width: '90px', render: (r) => formatDuration(r.durationMs) },
  ];

  return (
    <>
      <Toolbar
        left={<SearchInput value={query} onChange={setQuery} placeholder={t('common.search')} />}
        right={
          <>
            {!isWeb && <Button icon={FileUp} onClick={() => void importProfile()}>{t('transfer.importProfile')}</Button>}
            <Button variant="primary" icon={Plus} onClick={() => setEditing({})}>{t('backup.new')}</Button>
          </>
        }
      />
      {notice && <Callout>{notice}</Callout>}
      {(profiles.error || actionError) && <Callout tone="red">{actionError ?? errorText(t, profiles.error)}</Callout>}
      {profiles.data && visible.length === 0 && <EmptyState icon={DatabaseBackup} title={t('backup.emptyTitle')} text={t('backup.emptyText')} />}

      {visible.map((p) => {
        const busy = p.id in running;
        return (
          <article key={p.id} className="list-item">
            <div className="list-item-main">
              <div className="list-item-title">
                {p.name}
                <Badge tone={p.enabled ? 'green' : 'red'}>{p.enabled ? t('common.enabled') : t('common.disabled')}</Badge>
                <Badge>{t(`backup.engines.${p.engine}`)}</Badge>
                {p.lastStatus && <StatusBadge status={p.lastStatus} />}
                <RunningBadge targetId={p.id} />
                {p.targets.length > 0 && <Badge icon={Upload}>{p.targets.filter((x) => x.enabled).map((x) => t(`backup.targets.kinds.${x.kind}`)).join(' · ') || 0}</Badge>}
              </div>
              <div className="list-item-meta">
                <span><Database aria-hidden />{p.user}@{p.host}:{p.port} · {p.databases.map(dbLabel).join(', ')}</span>
                <span><FolderOpen aria-hidden />{p.backupPath}</span>
                <span><CalendarClock aria-hidden />{p.cronExpression}</span>
                <span><History aria-hidden />{p.lastRun ? t('backup.lastRun', { when: formatDateTime(lang, p.lastRun) }) : t('backup.never')}</span>
              </div>
            </div>
            <div className="list-item-actions">
              <Toggle label={t('backup.enabledLabel')} checked={p.enabled} onChange={(v) => void act(() => api.backups.setEnabled(p.id, v))} />
              <Button size="sm" icon={Play} disabled={busy} onClick={() => runNow(p)}>
                {busy ? t('backup.running', { database: dbLabel(running[p.id]) }) : t('backup.runNow')}
              </Button>
              {/* Explorer e diálogo nativo abririam na máquina do servidor. */}
              {!isWeb && <Button size="sm" icon={FolderOpen} aria-label={t('artifact.openFolder')} title={t('artifact.openFolder')} onClick={() => void act(() => api.files.openBackupFolder(p.id))} />}
              {!isWeb && <Button size="sm" icon={Download} aria-label={t('transfer.exportProfile')} title={t('transfer.exportProfile')} onClick={() => void exportProfile(p)} />}
              <Button size="sm" icon={Pencil} aria-label={t('common.edit')} title={t('common.edit')} onClick={() => setEditing({ profile: p })} />
              <Button size="sm" variant="danger" icon={Trash2} aria-label={t('common.delete')} title={t('common.delete')} onClick={() => remove(p)} />
            </div>
          </article>
        );
      })}

      <Card title={t('backup.history')} icon={History} flush actions={stats.data && stats.data.total > 0 ? <span className="card-note">{t('artifact.stats', { total: stats.data.total, success: stats.data.success, failed: stats.data.failed })}</span> : undefined}>
        <DataTable columns={columns} rows={runs.data ?? []} rowKey={(r) => r.id} empty={<EmptyState icon={History} title={t('backup.historyEmpty')} />} />
      </Card>

      {editing && <BackupFormModal profile={editing.profile} onClose={() => setEditing(null)} onSaved={() => { setEditing(null); reloadAll(); }} />}
    </>
  );
}
