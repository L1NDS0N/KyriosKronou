import { useState, type FormEvent } from 'react';
import { FolderSync, KeyRound, Pencil, PlugZap } from 'lucide-react';
import { api } from '../../api/client';
import type { RetentionPolicy, SyncEngine, SyncInput, SyncMode, SyncProfile } from '../../api/types';
import { Button, Callout, Field, Input, Modal, PathInput, Select, Textarea, Toggle } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';
import { NEW_POLICY, PolicyFields, withExtensions } from '../retention/PolicyFields';
import { CronField } from '../tasks/CronField';

const PORTS: Record<SyncEngine, number | null> = { local: null, smb: null, ftp: 21, sftp: 22 };

export type Form = Omit<SyncInput, 'password' | 'excludes'> & { password: string; clearPassword: boolean; excludesText: string; extText: string };

export function toForm(p?: SyncProfile): Form {
  if (!p) {
    return {
      name: '', description: '', sourcePath: '', dest: { engine: 'local', path: '', host: '', port: null, user: '', tls: false, hostKey: null },
      mode: 'incremental', mirror: false, excludesText: '', retention: { ...NEW_POLICY, enabled: false }, extText: '',
      cronExpression: '0 * * * *', triggerTaskId: null, triggerOnFailure: false, watchEnabled: false, watchDebounceMs: 1500, enabled: true, password: '', clearPassword: false,
    };
  }
  const { id: _i, hasPassword: _h, createdAt: _c, updatedAt: _u, lastRun: _l, lastStatus: _s, excludes, ...rest } = p;
  return { ...rest, excludesText: excludes.join('\n'), extText: (p.retention.extensions ?? []).join(', '), password: '', clearPassword: false };
}

/** Senha é só-escrita: campo vazio na edição = manter a salva. */
export function toInput(f: Form, editing: boolean): SyncInput {
  const { password, clearPassword, excludesText, extText, ...rest } = f;
  return {
    ...rest,
    excludes: excludesText.split('\n').map((x) => x.trim()).filter(Boolean),
    retention: withExtensions(f.retention, extText),
    password: clearPassword ? '' : password !== '' ? password : editing ? undefined : '',
  };
}

export function SyncFormModal({ profile, onClose, onSaved }: { profile?: SyncProfile; onClose(): void; onSaved(p: SyncProfile): void }) {
  const { t } = useI18n();
  const [form, setForm] = useState<Form>(() => toForm(profile));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [probe, setProbe] = useState<{ busy?: boolean; ok?: string; error?: string; seen?: string | null }>({});
  const tasks = useAsync(() => api.tasks.list());
  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }));
  const setDest = (patch: Partial<Form['dest']>) => setForm((f) => ({ ...f, dest: { ...f.dest, ...patch } }));
  const setPolicy = <K extends keyof RetentionPolicy>(k: K, v: RetentionPolicy[K]) => setForm((f) => ({ ...f, retention: { ...f.retention, [k]: v } }));

  const engine = form.dest.engine;
  const remote = engine === 'ftp' || engine === 'sftp';
  const needsCreds = engine !== 'local';

  const changeEngine = (e: SyncEngine) => setDest({ engine: e, port: null, tls: e === 'ftp', hostKey: null });

  async function test() {
    setProbe({ busy: true });
    try {
      const pw = form.clearPassword ? '' : form.password !== '' ? form.password : profile?.hasPassword ? undefined : '';
      const r = await api.sync.testDestination(form.dest, pw, profile?.id);
      setProbe({ ok: t('sync.testOk', { detail: r.detail }), seen: r.hostKey });
    } catch (e) {
      setProbe({ error: errorText(t, e) });
    }
  }

  async function submit(e?: FormEvent) {
    e?.preventDefault();
    setSaving(true);
    setError(null);
    try {
      const input = toInput(form, !!profile);
      onSaved(profile ? await api.sync.update(profile.id, input) : await api.sync.create(input));
    } catch (err) {
      setError(errorText(t, err));
    } finally {
      setSaving(false);
    }
  }

  const engineOptions = (['local', 'smb', 'ftp', 'sftp'] as const).map((v) => ({ value: v, label: t(`sync.engines.${v}`) }));
  const modeOptions = (['incremental', 'full'] as const).map((v) => ({ value: v, label: t(`sync.modes.${v}`) }));
  const taskOptions = [{ value: '', label: t('sync.triggerNone') }, ...(tasks.data ?? []).map((x) => ({ value: x.id, label: x.name }))];
  const noCron = form.cronExpression === '';

  return (
    <Modal
      title={profile ? t('sync.editTitle') : t('sync.new')}
      icon={profile ? Pencil : FolderSync}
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
        <Field label={t('sync.name')}>{(id) => <Input id={id} value={form.name} onChange={(e) => set('name', e.target.value)} />}</Field>
        <Field label={t('sync.source')}>{(id) => <PathInput id={id} kind="directory" placeholder="D:\Dados" value={form.sourcePath} onChange={(v) => set('sourcePath', v)} />}</Field>

        <h4 className="form-section">{t('sync.sectionDest')}</h4>
        <div className="form-row">
          <Field label={t('sync.engine')}>{(id) => <Select id={id} value={engine} options={engineOptions} onChange={changeEngine} />}</Field>
          {remote && <Field label={t('sync.host')}>{(id) => <Input id={id} className="input mono" value={form.dest.host} onChange={(e) => setDest({ host: e.target.value })} />}</Field>}
          {remote && (
            <Field label={t('sync.port')}>
              {(id) => <Input id={id} type="number" min={1} max={65535} placeholder={String(PORTS[engine])} value={form.dest.port ?? ''} onChange={(e) => setDest({ port: Number(e.target.value) || null })} />}
            </Field>
          )}
        </div>
        <Field label={remote ? t('sync.destPathRemote') : t('sync.destPath')} hint={engine === 'smb' ? t('sync.smbHint') : undefined}>
          {(id, d) => engine === 'local'
            // Só pasta local é completada pelo disco: a de rede pede a senha
            // do perfil, e FTP/SFTP nem são deste computador.
            ? <PathInput id={id} aria-describedby={d} kind="directory" mustExist={false} placeholder="E:\\Copia" value={form.dest.path} onChange={(v) => setDest({ path: v })} />
            : <Input id={id} aria-describedby={d} className="input mono" placeholder={engine === 'smb' ? '\\\\nas\\copia' : '/copia'} value={form.dest.path} onChange={(e) => setDest({ path: e.target.value })} />}
        </Field>
        {needsCreds && (
          <div className="form-row">
            <Field label={t('sync.user')}>{(id) => <Input id={id} autoComplete="off" value={form.dest.user} onChange={(e) => setDest({ user: e.target.value })} />}</Field>
            <Field label={t('sync.password')} hint={profile?.hasPassword && !form.clearPassword ? t('sync.passwordKeep') : undefined}>
              {(id, d) => (
                <Input id={id} aria-describedby={d} type="password" autoComplete="new-password" disabled={form.clearPassword}
                  placeholder={profile?.hasPassword && !form.clearPassword ? '••••••••' : ''} value={form.password} onChange={(e) => set('password', e.target.value)} />
              )}
            </Field>
          </div>
        )}
        {engine === 'ftp' && (
          <Field label={t('sync.tls')} hint={t('sync.tlsHint')}>{() => <Toggle label={t('sync.tls')} checked={form.dest.tls} onChange={(v) => setDest({ tls: v })} />}</Field>
        )}
        {engine === 'sftp' && (
          <Field label={t('sync.hostKey')} hint={form.dest.hostKey ? undefined : t('sync.hostKeyPending')}>
            {() => (
              <div className="inline-actions">
                {form.dest.hostKey && <code className="mono">{form.dest.hostKey}</code>}
                {form.dest.hostKey && <Button size="sm" onClick={() => setDest({ hostKey: null })}>{t('sync.hostKeyForget')}</Button>}
              </div>
            )}
          </Field>
        )}
        <div className="inline-actions">
          <Button size="sm" icon={PlugZap} disabled={probe.busy} onClick={() => void test()}>{t('sync.test')}</Button>
          {profile?.hasPassword && needsCreds && (
            <label className="checklist-item">
              <input type="checkbox" checked={form.clearPassword} onChange={(e) => set('clearPassword', e.target.checked)} />
              <span>{t('sync.passwordClear')}</span>
            </label>
          )}
          {probe.ok && <span className="ok" role="status">{probe.ok}</span>}
        </div>
        {probe.error && <Callout tone="red">{probe.error}</Callout>}
        {engine === 'sftp' && probe.seen && probe.seen !== form.dest.hostKey && (
          <Callout>
            {t('sync.hostKeySeen', { key: probe.seen })}{' '}
            <Button size="sm" icon={KeyRound} onClick={() => setDest({ hostKey: probe.seen! })}>{t('sync.hostKeyAccept')}</Button>
          </Callout>
        )}

        <h4 className="form-section">{t('sync.sectionWhat')}</h4>
        <Field label={t('sync.mode')}>{(id) => <Select id={id} value={form.mode} options={modeOptions} onChange={(v: SyncMode) => set('mode', v)} />}</Field>
        <Field label={t('sync.mirror')} hint={t('sync.mirrorHint')}>{() => <Toggle label={t('sync.mirror')} checked={form.mirror} onChange={(v) => set('mirror', v)} />}</Field>
        <Field label={t('sync.excludes')} hint={t('sync.excludesHint')}>
          {(id, d) => <Textarea id={id} aria-describedby={d} className="input mono" rows={3} value={form.excludesText} onChange={(e) => set('excludesText', e.target.value)} />}
        </Field>

        <h4 className="form-section">{t('sync.sectionCleanup')}</h4>
        <PolicyFields policy={form.retention} extText={form.extText} onChange={setPolicy} onExtText={(v) => set('extText', v)} enabledLabel="sync.cleanupEnabled" enabledHint="sync.cleanupHint" />

        <h4 className="form-section">{t('sync.sectionSchedule')}</h4>
        <Field label={t('sync.cronOff')}>{() => <Toggle label={t('sync.cronOff')} checked={noCron} onChange={(v) => set('cronExpression', v ? '' : '0 * * * *')} />}</Field>
        {!noCron && <CronField value={form.cronExpression} onChange={(v) => set('cronExpression', v)} exclude={profile && { kind: 'sync', id: profile.id }} />}
        <div className="form-row">
          <Field label={t('sync.triggerTask')}>{(id) => <Select id={id} value={form.triggerTaskId ?? ''} options={taskOptions} onChange={(v: string) => set('triggerTaskId', v || null)} />}</Field>
          {form.triggerTaskId && (
            <Field label={t('sync.triggerOnFailure')}>{() => <Toggle label={t('sync.triggerOnFailure')} checked={form.triggerOnFailure} onChange={(v) => set('triggerOnFailure', v)} />}</Field>
          )}
        </div>
        <div className="form-row">
          <Field label={t('sync.watch')} hint={t('sync.watchHint')}>{() => <Toggle label={t('sync.watch')} checked={form.watchEnabled} onChange={(v) => set('watchEnabled', v)} />}</Field>
          {form.watchEnabled && (
            <Field label={t('sync.watchDebounce')}>
              {(id) => <Input id={id} type="number" min={0.25} step={0.25} value={form.watchDebounceMs / 1000} onChange={(e) => set('watchDebounceMs', Math.round(Number(e.target.value) * 1000))} />}
            </Field>
          )}
        </div>
        <Field label={t('sync.enabledLabel')}>{() => <Toggle label={t('sync.enabledLabel')} checked={form.enabled} onChange={(v) => set('enabled', v)} />}</Field>
        <Field label={t('sync.description')}>{(id) => <Textarea id={id} rows={2} value={form.description} onChange={(e) => set('description', e.target.value)} />}</Field>
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}
