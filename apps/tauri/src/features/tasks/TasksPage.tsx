import { useMemo, useState } from 'react';
import { CalendarClock, Clock3, FileCode, Pencil, Play, Plus, Trash2 } from 'lucide-react';
import { api } from '../../api/client';
import type { Task } from '../../api/types';
import { Badge, Button, Callout, EmptyState, SearchInput, Toggle, Toolbar } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';
import { TaskFormModal } from './TaskFormModal';
import { RunningBadge } from '../runs/RunningBadge';
import { refreshRuns } from '../runs/store';


type Editing = { task?: Task } | null;

export function TasksPage() {
  const { t } = useI18n();
  const tasks = useAsync(() => api.tasks.list());
  const [query, setQuery] = useState('');
  const [editing, setEditing] = useState<Editing>(null);
  const [running, setRunning] = useState<Set<string>>(new Set());
  const [actionError, setActionError] = useState<string | null>(null);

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

  const remove = (task: Task) => {
    if (window.confirm(t('common.confirmDelete', { name: task.name }))) void act(() => api.tasks.remove(task.id));
  };

  return (
    <>
      <Toolbar
        left={<SearchInput value={query} onChange={setQuery} placeholder={t('common.search')} />}
        right={<Button variant="primary" icon={Plus} onClick={() => setEditing({})}>{t('tasks.new')}</Button>}
      />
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

      {editing && (
        <TaskFormModal task={editing.task} onClose={() => setEditing(null)} onSaved={() => { setEditing(null); void tasks.reload(); }} />
      )}
    </>
  );
}
