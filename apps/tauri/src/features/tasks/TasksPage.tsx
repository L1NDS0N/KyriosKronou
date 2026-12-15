import { useMemo, useState } from 'react';
import { CalendarClock, Clock3, Download, FileCode, ListPlus, Pencil, Play, Plus, Trash2, Upload } from 'lucide-react';
import { api, isWeb } from '../../api/client';
import type { Task } from '../../api/types';
import { Badge, Button, Callout, EmptyState, SearchInput, Toggle, Toolbar } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';
import { TaskFormModal } from './TaskFormModal';
import { RunningBadge } from '../runs/RunningBadge';
import { refreshRuns } from '../runs/store';

import { QuickCreateModal } from './QuickCreateModal';
import { exportedText, taskImportLines, transferErrorText } from '../transfer/messages';

type Editing = { task?: Task } | null;

export function TasksPage() {
  const { t } = useI18n();
  const tasks = useAsync(() => api.tasks.list());
  const [query, setQuery] = useState('');
  const [editing, setEditing] = useState<Editing>(null);
  const [running, setRunning] = useState<Set<string>>(new Set());
  const [actionError, setActionError] = useState<string | null>(null);
  const [quick, setQuick] = useState(false);
  const [notice, setNotice] = useState<{ ok: boolean; lines: string[] } | null>(null);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (tasks.data ?? []).filter((x) => !q || x.name.toLowerCase().includes(q) || x.scriptPath.toLowerCase().includes(q));
  }, [tasks.data, query]);

  const act = async (fn: () => Promise<unknown>) => {
    setActionError(null);
    try { await fn(); await tasks.reload(); } catch (e) { setActionError(errorText(t, e)); }
  };

  const runNow = (task: Task) => {
    setRunning((s) => new Set(s).add(task.id));
    window.setTimeout(refreshRuns, 300);
    void act(() => api.tasks.runNow(task.id)).finally(() =>
      setRunning((s) => { const n = new Set(s); n.delete(task.id); return n; }));
  };

  // Exporta o que a busca mostra: filtrar e exportar é o jeito de levar só algumas.
  const exportVisible = async () => {
    setNotice(null);
    try {
      const r = await api.transfer.exportTasks(query.trim() ? visible.map((x) => x.id) : undefined);
      if (r) setNotice({ ok: true, lines: [exportedText(t, r)] });
    } catch (e) { setNotice({ ok: false, lines: [transferErrorText(t, e)] }); }
  };

  const importFile = async () => {
    setNotice(null);
    try {
      const r = await api.transfer.importTasks();
      if (!r) return;
      setNotice(taskImportLines(t, r));
      await tasks.reload();
    } catch (e) { setNotice({ ok: false, lines: [transferErrorText(t, e)] }); }
  };

  const remove = (task: Task) => {
    if (window.confirm(t('common.confirmDelete', { name: task.name }))) void act(() => api.tasks.remove(task.id));
  };

  return (
    <>
      <Toolbar
        left={<SearchInput value={query} onChange={setQuery} placeholder={t('common.search')} />}
        right={
          <>
            {/* Importar/exportar escolhem arquivo num diálogo nativo da máquina. */}
            {!isWeb && <Button icon={Upload} onClick={() => void importFile()}>{t('transfer.import')}</Button>}
            {!isWeb && <Button icon={Download} disabled={!visible.length} onClick={() => void exportVisible()}>{t('transfer.export')}</Button>}
            <Button icon={ListPlus} onClick={() => setQuick(true)}>{t('quick.open')}</Button>
            <Button variant="primary" icon={Plus} onClick={() => setEditing({})}>{t('tasks.new')}</Button>
          </>
        }
      />
      {notice && <Callout tone={notice.ok ? undefined : 'red'}>{notice.lines.map((l, i) => <div key={i}>{l}</div>)}</Callout>}
      {(tasks.error || actionError) && <Callout tone="red">{actionError ?? errorText(t, tasks.error)}</Callout>}

      {tasks.data && visible.length === 0 && <EmptyState icon={Clock3} title={t('tasks.emptyTitle')} text={t('tasks.emptyText')} />}

      {visible.map((task) => (
        <article key={task.id} className="list-item">
          <div className="list-item-main">
            <div className="list-item-title">
              {task.name}
              <Badge tone={task.enabled ? 'green' : 'red'}>{task.enabled ? t('common.enabled') : t('common.disabled')}</Badge>
              <RunningBadge targetId={task.id} />
            </div>
            <div className="list-item-meta">
              <span><CalendarClock aria-hidden />{task.cronExpression}</span>
              <span><FileCode aria-hidden />{task.scriptPath}</span>
            </div>
          </div>
          <div className="list-item-actions">
            <Toggle label={t('tasks.enabledLabel')} checked={task.enabled} onChange={(v) => void act(() => api.tasks.setEnabled(task.id, v))} />
            <Button size="sm" icon={Play} disabled={running.has(task.id)} onClick={() => runNow(task)}>
              {running.has(task.id) ? t('tasks.running') : t('tasks.runNow')}
            </Button>
            <Button size="sm" icon={Pencil} aria-label={t('common.edit')} title={t('common.edit')} onClick={() => setEditing({ task })} />
            <Button size="sm" variant="danger" icon={Trash2} aria-label={t('common.delete')} title={t('common.delete')} onClick={() => remove(task)} />
          </div>
        </article>
      ))}

      {quick && <QuickCreateModal onClose={() => setQuick(false)} onCreated={() => void tasks.reload()} />}

      {editing && (
        <TaskFormModal task={editing.task} onClose={() => setEditing(null)} onSaved={() => { setEditing(null); void tasks.reload(); }} />
      )}
    </>
  );
}
