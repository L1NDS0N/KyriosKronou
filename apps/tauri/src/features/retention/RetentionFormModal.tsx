import { useState, type FormEvent } from 'react';
import { Eye, Pencil, ScanSearch, Trash2 } from 'lucide-react';
import { api } from '../../api/client';
import type { RetentionInput, RetentionPlan, RetentionPolicy, RetentionProfile } from '../../api/types';
import { Button, Callout, Field, Input, Modal, Textarea, Toggle } from '../../components/ui';
import { useI18n } from '../../i18n';
import { errorText, formatBytes } from '../../lib/format';
import { CronField } from '../tasks/CronField';
import { PlanView } from './PlanView';
import { NEW_POLICY, PolicyFields, withExtensions } from './PolicyFields';

export { NEW_POLICY };

type Form = RetentionInput & { extText: string };

function toForm(p?: RetentionProfile): Form {
  const base: RetentionInput = p
    ? { name: p.name, description: p.description, folderPath: p.folderPath, policy: p.policy, cronExpression: p.cronExpression, enabled: p.enabled }
    : { name: '', description: '', folderPath: '', policy: NEW_POLICY, cronExpression: '0 4 * * *', enabled: true };
  return { ...base, extText: (base.policy.extensions ?? []).join(', ') };
}

export const toPolicy = (f: Form): RetentionPolicy => withExtensions(f.policy, f.extText);

export function RetentionFormModal({ profile, onClose, onSaved }: { profile?: RetentionProfile; onClose(): void; onSaved(): void }) {
  const { t } = useI18n();
  const [form, setForm] = useState<Form>(() => toForm(profile));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [plan, setPlan] = useState<RetentionPlan | null>(null);
  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }));
  const setP = <K extends keyof RetentionPolicy>(k: K, v: RetentionPolicy[K]) => { setPlan(null); setForm((f) => ({ ...f, policy: { ...f.policy, [k]: v } })); };

  async function probe(kind: 'analyze' | 'preview') {
    setBusy(true); setError(null); setNote(null); setPlan(null);
    try {
      if (kind === 'preview') {
        setPlan(await api.retention.preview(form.folderPath, toPolicy(form)));
      } else {
        const a = await api.retention.analyze(form.folderPath, toPolicy(form));
        // Formatos, fonte e padrão são escolhas da pessoa; a análise só
        // sugere os números e as regras.
        setForm((f) => ({ ...f, policy: { ...a.suggested, dateSource: f.policy.dateSource, datePattern: f.policy.datePattern, extensions: f.policy.extensions } }));
        const dated = a.folders.map((x) => `${x.rel || '.'}: ${t(`retention.patterns.${x.pattern}`)}`).join(', ');
        setNote(t('retention.analyzed', { files: a.totalFiles, size: formatBytes(a.totalBytes), dated: dated || '—' }));
      }
    } catch (e) {
      setError(errorText(t, e));
    } finally {
      setBusy(false);
    }
  }

  async function submit(e?: FormEvent) {
    e?.preventDefault();
    setSaving(true); setError(null);
    try {
      const { extText: _x, ...rest } = form;
      const input: RetentionInput = { ...rest, policy: toPolicy(form) };
      if (profile) await api.retention.update(profile.id, input); else await api.retention.create(input);
      onSaved();
    } catch (err) {
      setError(errorText(t, err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <Modal
      title={profile ? t('retention.editTitle') : t('retention.new')}
      icon={profile ? Pencil : Trash2}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t('common.cancel')}</Button>
          <Button variant="primary" disabled={saving} onClick={() => submit()}>{profile ? t('common.save') : t('common.create')}</Button>
        </>
      }
    >
      <form onSubmit={submit}>
        {error && <Callout tone="red">{error}</Callout>}
        <Field label={t('retention.name')}>{(id) => <Input id={id} value={form.name} onChange={(e) => set('name', e.target.value)} />}</Field>
        <Field label={t('retention.folder')}>
          {(id) => <Input id={id} className="input mono" placeholder="D:\Backups" value={form.folderPath} onChange={(e) => { setPlan(null); set('folderPath', e.target.value); }} />}
        </Field>
        <div className="inline-actions">
          <Button size="sm" icon={ScanSearch} disabled={busy || !form.folderPath.trim()} onClick={() => void probe('analyze')}>{t('retention.analyze')}</Button>
          <Button size="sm" icon={Eye} disabled={busy || !form.folderPath.trim()} onClick={() => void probe('preview')}>{t('retention.preview')}</Button>
        </div>
        {note && <Callout>{note}</Callout>}
        {plan && <PlanView plan={plan} />}

        <h4 className="form-section">{t('retention.sectionPolicy')}</h4>
        <PolicyFields policy={form.policy} extText={form.extText} onChange={setP} onExtText={(v) => { setPlan(null); set('extText', v); }} />
        <h4 className="form-section">{t('retention.sectionSchedule')}</h4>
        <CronField value={form.cronExpression} onChange={(v) => set('cronExpression', v)} exclude={profile && { kind: 'retention', id: profile.id }} />
        <Field label={t('retention.enabledLabel')}>{() => <Toggle label={t('retention.enabledLabel')} checked={form.enabled} onChange={(v) => set('enabled', v)} />}</Field>
        <Field label={t('retention.description')}>{(id) => <Textarea id={id} rows={2} value={form.description} onChange={(e) => set('description', e.target.value)} />}</Field>
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}
