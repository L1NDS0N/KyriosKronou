import { useState, type FormEvent } from 'react';
import { DatabaseBackup, Pencil, PlugZap, RefreshCw } from 'lucide-react';
import { api } from '../../api/client';
import { ALL_DATABASES, type BackupProfile, type BackupProfileInput, type BackupTools, type Compression, type Engine, type SqlServerFormat } from '../../api/types';
import { Button, Callout, CheckList, Field, Input, Modal, PathInput, Select, Textarea, Toggle } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';
import { CronField } from '../tasks/CronField';
import { TargetsEditor, toTargetForm, toTargetInput, type TargetForm } from './TargetsEditor';

const MYSQL_ARGS = ['--single-transaction', '--routines', '--triggers', '--events'];
const DEFAULT_TIMEOUT_MIN = 360;

type Form = Omit<BackupProfileInput, 'password' | 'targets'> & { password: string; clearPassword: boolean; targets: TargetForm[] };

function toForm(p?: BackupProfile): Form {
  if (!p) {
    return {
      name: '', description: '', engine: 'mysql', host: 'localhost', port: 3306, user: 'root', password: '', clearPassword: false,
      databases: [], backupPath: '', namingPattern: '{database}_{date}_{time}', compression: 'zip', compressionLevel: 6,
      extraArgs: MYSQL_ARGS, sqlserverFormat: 'bak', encrypt: true, cronExpression: '0 2 * * *', enabled: true, timeoutSecs: DEFAULT_TIMEOUT_MIN * 60,
      targets: [], keepLocal: true,
    };
  }
  const { hasPassword: _h, id: _i, createdAt: _c, updatedAt: _up, lastRun: _l, lastStatus: _s, targets, ...rest } = p;
  return { ...rest, password: '', clearPassword: false, targets: targets.map(toTargetForm) };
}

/** Senha é só-escrita: campo vazio na edição = manter a salva. */
function toInput(f: Form, editing: boolean): BackupProfileInput {
  const { password, clearPassword, targets, ...rest } = f;
  const pw = clearPassword ? '' : password !== '' ? password : editing ? undefined : '';
  return { ...rest, password: pw, targets: targets.map(toTargetInput), databases: f.databases.map((d) => d.trim()).filter(Boolean), extraArgs: (f.extraArgs ?? []).map((a) => a.trim()).filter(Boolean) };
}

export function missingTool(f: Pick<BackupProfileInput, 'engine' | 'sqlserverFormat' | 'compression'>, tools: BackupTools): string | null {
  if (f.engine === 'mysql' && !tools.mysqldump) return 'mysqldump';
  if (f.engine === 'sqlserver' && f.sqlserverFormat === 'bacpac' && !tools.sqlpackage) return 'SqlPackage';
  if (f.compression === '7z' && !tools.sevenZip) return '7-Zip';
  return null;
}

export function BackupFormModal({ profile, onClose, onSaved }: { profile?: BackupProfile; onClose(): void; onSaved(): void }) {
  const { t } = useI18n();
  const [form, setForm] = useState<Form>(() => toForm(profile));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [probe, setProbe] = useState<{ busy?: boolean; ok?: string; error?: string }>({});
  const [available, setAvailable] = useState<string[] | null>(null);
  const tools = useAsync(() => api.backups.tools());
  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }));

  const mysql = form.engine === 'mysql';
  const allDbs = form.databases.includes(ALL_DATABASES);
  const missing = tools.data ? missingTool(form, tools.data) : null;

  const changeEngine = (engine: Engine) =>
    setForm((f) => ({
      ...f, engine, port: engine === 'mysql' ? 3306 : 1433, user: engine === 'mysql' ? 'root' : 'sa',
      extraArgs: engine === 'mysql' ? MYSQL_ARGS : [], databases: f.databases.filter((d) => d !== ALL_DATABASES),
    }));

  const conn = () => ({
    profileId: profile?.id, engine: form.engine, host: form.host, port: form.port, user: form.user, encrypt: form.encrypt,
    password: form.password !== '' ? form.password : profile?.hasPassword && !form.clearPassword ? undefined : '',
  });

  async function runProbe(kind: 'test' | 'list') {
    setProbe({ busy: true });
    try {
      if (kind === 'test') {
        setProbe({ ok: t('backup.testOk', { version: await api.backups.testConnection(conn()) }) });
      } else {
        setAvailable(await api.backups.listDatabases(conn()));
        setProbe({});
      }
    } catch (e) {
      setProbe({ error: errorText(t, e) });
    }
  }

  async function submit(e?: FormEvent) {
    e?.preventDefault();
    if (!mysql && form.databases.length === 0) return setError(t('backup.sqlserverNeedsDatabases'));
    setSaving(true);
    setError(null);
    try {
      const input = toInput(form, !!profile);
      if (profile) await api.backups.update(profile.id, input); else await api.backups.create(input);
      onSaved();
    } catch (err) {
      setError(errorText(t, err));
    } finally {
      setSaving(false);
    }
  }

  const engineOptions = (['mysql', 'sqlserver'] as const).map((v) => ({ value: v, label: t(`backup.engines.${v}`) }));
  const formatOptions = (['bak', 'bacpac'] as const).map((v) => ({ value: v, label: t(`backup.formats.${v}`) }));
  const compressionOptions = (['none', 'zip', '7z'] as const).map((v) => ({ value: v, label: t(`backup.compressions.${v}`) }));

  return (
    <Modal
      title={profile ? t('backup.editTitle') : t('backup.new')}
      icon={profile ? Pencil : DatabaseBackup}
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
        {missing && <Callout tone="red">{t('backup.toolMissing', { tool: missing })}</Callout>}

        <div className="form-row">
          <Field label={t('backup.name')}>{(id) => <Input id={id} value={form.name} onChange={(e) => set('name', e.target.value)} />}</Field>
          <Field label={t('backup.engine')}>{(id) => <Select id={id} value={form.engine} options={engineOptions} onChange={changeEngine} />}</Field>
        </div>

        <h4 className="form-section">{t('backup.sectionConnection')}</h4>
        <div className="form-row">
          <Field label={t('backup.host')}>{(id) => <Input id={id} className="input mono" value={form.host} onChange={(e) => set('host', e.target.value)} />}</Field>
          <Field label={t('backup.port')}>{(id) => <Input id={id} type="number" min={1} max={65535} value={form.port ?? ''} onChange={(e) => set('port', Number(e.target.value) || undefined)} />}</Field>
        </div>
        <div className="form-row">
          <Field label={t('backup.user')}>{(id) => <Input id={id} value={form.user} autoComplete="off" onChange={(e) => set('user', e.target.value)} />}</Field>
          <Field label={t('backup.password')} hint={profile?.hasPassword && !form.clearPassword ? t('backup.passwordKeep') : undefined}>
            {(id, d) => (
              <Input id={id} aria-describedby={d} type="password" autoComplete="new-password" disabled={form.clearPassword}
                placeholder={profile?.hasPassword && !form.clearPassword ? '••••••••' : ''} value={form.password} onChange={(e) => set('password', e.target.value)} />
            )}
          </Field>
        </div>
        {!mysql && <Field label={t('backup.encrypt')}>{() => <Toggle label={t('backup.encrypt')} checked={form.encrypt} onChange={(v) => set('encrypt', v)} />}</Field>}
        <div className="inline-actions">
          <Button size="sm" icon={PlugZap} disabled={probe.busy} onClick={() => void runProbe('test')}>{t('backup.testConnection')}</Button>
          <Button size="sm" icon={RefreshCw} disabled={probe.busy} onClick={() => void runProbe('list')}>{t('backup.loadDatabases')}</Button>
          {profile?.hasPassword && (
            <label className="checklist-item">
              <input type="checkbox" checked={form.clearPassword} onChange={(e) => set('clearPassword', e.target.checked)} />
              <span>{t('backup.passwordClear')}</span>
            </label>
          )}
          {probe.ok && <span className="ok" role="status">{probe.ok}</span>}
        </div>
        {probe.error && <Callout tone="red">{probe.error}</Callout>}

        <h4 className="form-section">{t('backup.sectionDatabases')}</h4>
        {mysql && (
          <Field label={t('backup.allDatabases')}>
            {() => <Toggle label={t('backup.allDatabases')} checked={allDbs} onChange={(v) => set('databases', v ? [ALL_DATABASES] : [])} />}
          </Field>
        )}
        {!allDbs && (available
          ? <CheckList label={t('backup.databases')} items={[...new Set([...available, ...form.databases])]} selected={form.databases} onChange={(v) => set('databases', v)} />
          : (
            <Field label={t('backup.databases')} hint={t('backup.databasesHint')}>
              {(id, d) => <Textarea id={id} aria-describedby={d} className="input mono" rows={3} value={form.databases.join('\n')} onChange={(e) => set('databases', e.target.value.split('\n'))} />}
            </Field>
          ))}

        <h4 className="form-section">{t('backup.sectionOutput')}</h4>
        {!mysql && (
          <Field label={t('backup.format')} hint={form.sqlserverFormat === 'bak' ? t('backup.bakRemoteHint') : undefined}>
            {(id, d) => <Select id={id} aria-describedby={d} value={form.sqlserverFormat} options={formatOptions} onChange={(v: SqlServerFormat) => set('sqlserverFormat', v)} />}
          </Field>
        )}
        <Field label={t('backup.path')}>{(id) => <PathInput id={id} kind="directory" mustExist={false} placeholder="D:\Backups" value={form.backupPath} onChange={(v) => set('backupPath', v)} />}</Field>
        <div className="form-row">
          <Field label={t('backup.naming')} hint={t('backup.namingHint')}>
            {(id, d) => <Input id={id} aria-describedby={d} className="input mono" value={form.namingPattern ?? ''} onChange={(e) => set('namingPattern', e.target.value)} />}
          </Field>
          <Field label={t('backup.compression')}>{(id) => <Select id={id} value={form.compression} options={compressionOptions} onChange={(v: Compression) => set('compression', v)} />}</Field>
          {form.compression !== 'none' && (
            <Field label={t('backup.level')}>{(id) => <Input id={id} type="number" min={1} max={9} value={form.compressionLevel ?? 6} onChange={(e) => set('compressionLevel', Number(e.target.value))} />}</Field>
          )}
        </div>
        {mysql && (
          <Field label={t('backup.extraArgs')} hint={t('backup.extraArgsHint')}>
            {(id, d) => <Textarea id={id} aria-describedby={d} className="input mono" rows={3} value={(form.extraArgs ?? []).join('\n')} onChange={(e) => set('extraArgs', e.target.value.split('\n'))} />}
          </Field>
        )}

        <h4 className="form-section">{t('backup.sectionUploads')}</h4>
        <TargetsEditor value={form.targets} onChange={(v) => set('targets', v)} profileId={profile?.id} />
        {form.targets.length > 0 && (
          <Field label={t('backup.keepLocal')} hint={t('backup.keepLocalHint')}>
            {() => <Toggle label={t('backup.keepLocal')} checked={form.keepLocal} onChange={(v) => set('keepLocal', v)} />}
          </Field>
        )}

        <h4 className="form-section">{t('backup.sectionSchedule')}</h4>
        <CronField value={form.cronExpression} onChange={(v) => set('cronExpression', v)} exclude={profile && { kind: 'backup', id: profile.id }} />
        <div className="form-row">
          <Field label={t('backup.timeout')}>
            {(id) => <Input id={id} type="number" min={1} value={Math.round((form.timeoutSecs ?? DEFAULT_TIMEOUT_MIN * 60) / 60)} onChange={(e) => set('timeoutSecs', Number(e.target.value) * 60)} />}
          </Field>
          <Field label={t('backup.enabledLabel')}>{() => <Toggle label={t('backup.enabledLabel')} checked={form.enabled} onChange={(v) => set('enabled', v)} />}</Field>
        </div>
        <Field label={t('backup.description')}>{(id) => <Textarea id={id} rows={2} value={form.description} onChange={(e) => set('description', e.target.value)} />}</Field>
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}
