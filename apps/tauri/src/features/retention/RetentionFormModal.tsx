import { useState, type FormEvent } from 'react';
import { Eye, Pencil, ScanSearch, Trash2 } from 'lucide-react';
import { api } from '../../api/client';
import type { DateSource, RetentionInput, RetentionPlan, RetentionPolicy, RetentionProfile } from '../../api/types';
import { Button, Callout, Field, Input, Modal, Select, Textarea, Toggle } from '../../components/ui';
import { useI18n } from '../../i18n';
import { errorText, formatBytes } from '../../lib/format';
import { CronField } from '../tasks/CronField';
import { PlanView } from './PlanView';

/** Perfil novo começa conservador: só idade, e sempre 3 cópias de reserva. */
export const NEW_POLICY: RetentionPolicy = {
  enabled: true, dateSource: 'metadata', datePattern: '', extensions: null,
  byAge: true, keepDays: 30, byCount: false, keepCount: 10, bySize: false, freeGb: 0,
  byWeekly: false, weeklyKeepWeeks: 8, byBiweekly: false, biweeklyKeepPeriods: 12, byMonthly: false, monthlyKeepMonths: 12, minKeep: 3,
};

type Form = RetentionInput & { extText: string };

function toForm(p?: RetentionProfile): Form {
  const base: RetentionInput = p
    ? { name: p.name, description: p.description, folderPath: p.folderPath, policy: p.policy, cronExpression: p.cronExpression, enabled: p.enabled }
    : { name: '', description: '', folderPath: '', policy: NEW_POLICY, cronExpression: '0 4 * * *', enabled: true };
  return { ...base, extText: (base.policy.extensions ?? []).join(', ') };
}

/** `[]` quer dizer "todos os formatos" no backend; campo em branco com o
 *  interruptor desligado volta ao padrão (null), nunca a `[]` sem querer. */
export function toPolicy(f: Form): RetentionPolicy {
  if (f.policy.extensions !== null && f.policy.extensions.length === 0) return f.policy;
  const list = f.extText.split(/[,\s;]+/).map((e) => e.trim()).filter(Boolean);
  return { ...f.policy, extensions: list.length ? list : null };
}

type NumKey = 'keepDays' | 'keepCount' | 'freeGb' | 'weeklyKeepWeeks' | 'biweeklyKeepPeriods' | 'monthlyKeepMonths';
type FlagKey = 'byAge' | 'byCount' | 'bySize' | 'byWeekly' | 'byBiweekly' | 'byMonthly';
const RULES: [FlagKey, NumKey][] = [
  ['byAge', 'keepDays'], ['byCount', 'keepCount'], ['bySize', 'freeGb'],
  ['byWeekly', 'weeklyKeepWeeks'], ['byBiweekly', 'biweeklyKeepPeriods'], ['byMonthly', 'monthlyKeepMonths'],
];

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
  const allFormats = form.policy.extensions !== null && form.policy.extensions.length === 0;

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

  const sourceOptions = (['metadata', 'names'] as const).map((v) => ({ value: v, label: t(`retention.dateSources.${v}`) }));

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
        <Field label={t('retention.policyEnabled')} hint={t('retention.policyEnabledHint')}>
          {() => <Toggle label={t('retention.policyEnabled')} checked={form.policy.enabled} onChange={(v) => setP('enabled', v)} />}
        </Field>
        <div className="form-row">
          <Field label={t('retention.dateSource')}>{(id) => <Select id={id} value={form.policy.dateSource} options={sourceOptions} onChange={(v: DateSource) => setP('dateSource', v)} />}</Field>
          <Field label={t('retention.minKeep')} hint={t('retention.minKeepHint')}>
            {(id, d) => <Input id={id} aria-describedby={d} type="number" min={0} value={form.policy.minKeep} onChange={(e) => setP('minKeep', Number(e.target.value))} />}
          </Field>
        </div>
        {form.policy.dateSource === 'names' && (
          <Field label={t('retention.datePattern')} hint={t('retention.datePatternHint')}>
            {(id, d) => <Input id={id} aria-describedby={d} className="input mono" value={form.policy.datePattern} onChange={(e) => setP('datePattern', e.target.value)} />}
          </Field>
        )}
        <Field label={t('retention.allFormats')}>
          {() => <Toggle label={t('retention.allFormats')} checked={allFormats} onChange={(v) => setP('extensions', v ? [] : null)} />}
        </Field>
        {!allFormats && (
          <Field label={t('retention.extensions')} hint={t('retention.extensionsHint')}>
            {(id, d) => <Input id={id} aria-describedby={d} className="input mono" placeholder=".7z, .zip" value={form.extText} onChange={(e) => { setPlan(null); set('extText', e.target.value); }} />}
          </Field>
        )}
        {RULES.map(([flag, num]) => (
          <div className="form-row" key={flag}>
            <Field label={t(`retention.${flag}`)}>{() => <Toggle label={t(`retention.${flag}`)} checked={form.policy[flag]} onChange={(v) => setP(flag, v)} />}</Field>
            {form.policy[flag] && (
              <Field label={t(`retention.${num}`)}>
                {(id) => <Input id={id} type="number" min={num === 'freeGb' ? 0 : 1} step={num === 'freeGb' ? 0.5 : 1} value={form.policy[num]} onChange={(e) => setP(num, Number(e.target.value))} />}
              </Field>
            )}
          </div>
        ))}

        <h4 className="form-section">{t('retention.sectionSchedule')}</h4>
        <CronField value={form.cronExpression} onChange={(v) => set('cronExpression', v)} />
        <Field label={t('retention.enabledLabel')}>{() => <Toggle label={t('retention.enabledLabel')} checked={form.enabled} onChange={(v) => set('enabled', v)} />}</Field>
        <Field label={t('retention.description')}>{(id) => <Textarea id={id} rows={2} value={form.description} onChange={(e) => set('description', e.target.value)} />}</Field>
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}
