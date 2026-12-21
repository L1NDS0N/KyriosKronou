import { useState, type FormEvent } from 'react';
import { Clock3, Code2, Pencil } from 'lucide-react';
import { api, isWeb } from '../../api/client';
import type { Task, TaskInput } from '../../api/types';
import { Button, Callout, Field, Input, Modal, PathInput, Textarea, Toggle } from '../../components/ui';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';
import { CronField } from './CronField';
import { ScriptEditorModal } from './ScriptEditorModal';

const SCRIPT_EXT = ['.ps1', '.bat', '.cmd', '.exe'];

const EMPTY: TaskInput = { name: '', cronExpression: '0 3 * * *', scriptPath: '', arguments: [], workingDirectory: '', description: '', enabled: true, timeoutSecs: 300 };

function toInput(task?: Task): TaskInput {
  if (!task) return EMPTY;
  const { name, cronExpression, scriptPath, arguments: args, workingDirectory, description, enabled, timeoutSecs } = task;
  return { name, cronExpression, scriptPath, arguments: args, workingDirectory: workingDirectory ?? '', description, enabled, timeoutSecs };
}

export function TaskFormModal({ task, onClose, onSaved }: { task?: Task; onClose(): void; onSaved(t: Task): void }) {
  const { t } = useI18n();
  const [form, setForm] = useState<TaskInput>(() => toInput(task));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [editingScript, setEditingScript] = useState(false);
  const set = <K extends keyof TaskInput>(k: K, v: TaskInput[K]) => setForm((f) => ({ ...f, [k]: v }));

  async function submit(e?: FormEvent) {
    e?.preventDefault();
    setSaving(true);
    setError(null);
    try {
      const saved = task ? await api.tasks.update(task.id, form) : await api.tasks.create(form);
      onSaved(saved);
    } catch (err) {
      setError(errorText(t, err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <Modal
      title={task ? t('tasks.editTitle') : t('tasks.new')}
      icon={task ? Pencil : Clock3}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t('common.cancel')}</Button>
          <Button variant="primary" disabled={saving} onClick={() => submit()}>{task ? t('common.save') : t('common.create')}</Button>
        </>
      }
    >
      <form onSubmit={submit}>
        {error && <Callout tone="red">{error}</Callout>}
        <Field label={t('tasks.name')}>{(id) => <Input id={id} value={form.name} onChange={(e) => set('name', e.target.value)} />}</Field>
        <CronField value={form.cronExpression} onChange={(v) => set('cronExpression', v)} exclude={task && { kind: 'task', id: task.id }} />
        <Field label={t('tasks.script')}>
          {(id) => (
            <div className="path-with-action">
              <PathInput id={id} kind="file" extensions={SCRIPT_EXT} filter="script" value={form.scriptPath} placeholder="C:\Scripts\backup.ps1" onChange={(v) => set('scriptPath', v)} />
              {/* O editor grava arquivo que o serviço executa como LocalSystem: só na janela. */}
              {!isWeb && <Button size="sm" icon={Code2} title={t('script.title')} onClick={() => setEditingScript(true)}>{t('script.edit')}</Button>}
            </div>
          )}
        </Field>
        <Field label={t('tasks.args')} hint={t('tasks.argsHint')}>
          {(id, d) => <Textarea id={id} aria-describedby={d} className="input mono" rows={2} value={form.arguments.join('\n')} onChange={(e) => set('arguments', e.target.value.split('\n'))} />}
        </Field>
        <div className="form-row">
          <Field label={t('tasks.workdir')}>{(id) => <PathInput id={id} kind="directory" value={form.workingDirectory ?? ''} onChange={(v) => set('workingDirectory', v)} />}</Field>
          <Field label={t('tasks.timeout')}>{(id) => <Input id={id} type="number" min={1} value={form.timeoutSecs ?? 300} onChange={(e) => set('timeoutSecs', Number(e.target.value))} />}</Field>
        </div>
        <Field label={t('tasks.description')}>{(id) => <Textarea id={id} rows={2} value={form.description} onChange={(e) => set('description', e.target.value)} />}</Field>
        <Field label={t('tasks.enabledLabel')}>{() => <Toggle label={t('tasks.enabledLabel')} checked={form.enabled} onChange={(v) => set('enabled', v)} />}</Field>
        <button type="submit" hidden />
      </form>
      {editingScript && (
        <ScriptEditorModal
          scriptPath={form.scriptPath}
          taskName={form.name}
          taskId={task?.id}
          onClose={() => setEditingScript(false)}
          onApply={(path) => { set('scriptPath', path); setEditingScript(false); }}
        />
      )}
    </Modal>
  );
}
