import { useState } from 'react';
import { KeyRound, Plus, PlugZap, Trash2 } from 'lucide-react';
import { api } from '../../api/client';
import type { TargetInput, TargetKind, UploadTarget } from '../../api/types';
import { Button, Callout, Field, Input, Select, Toggle } from '../../components/ui';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';

/** Estado de um destino no formulário. `pinned` é a chave salva (só leitura);
 *  `hostKey` só vai no envio quando o operador fixou ou esqueceu uma chave. */
export type TargetForm = Omit<TargetInput, 'password'> & { password: string; hasPassword: boolean; pinned: string | null };

const PORTS: Record<TargetKind, number> = { ftp: 21, sftp: 22, smb: 445 };

export function toTargetForm(t: UploadTarget): TargetForm {
  return { id: t.id, kind: t.kind, host: t.host, port: t.port ?? undefined, user: t.user, password: '', hasPassword: t.hasPassword, path: t.path, tls: t.tls, enabled: t.enabled, pinned: t.hostKey };
}

/** Senha só-escrita, como a do banco: vazio num existente = manter. */
export function toTargetInput(f: TargetForm): TargetInput {
  const { password, hasPassword, pinned: _p, ...rest } = f;
  return { ...rest, password: password !== '' ? password : hasPassword ? undefined : '' };
}

const blank = (kind: TargetKind = 'sftp'): TargetForm => ({ kind, host: '', user: '', password: '', hasPassword: false, path: '', tls: kind === 'ftp', enabled: true, pinned: null });

export function TargetsEditor({ value, onChange, profileId }: { value: TargetForm[]; onChange(v: TargetForm[]): void; profileId?: string }) {
  const { t } = useI18n();
  const [probe, setProbe] = useState<Record<number, { busy?: boolean; ok?: string; error?: string; seen?: string | null }>>({});
  const update = (i: number, patch: Partial<TargetForm>) => onChange(value.map((x, j) => (j === i ? { ...x, ...patch } : x)));
  const kinds = (['sftp', 'ftp', 'smb'] as const).map((k) => ({ value: k, label: t(`backup.targets.kinds.${k}`) }));

  async function test(i: number) {
    setProbe((p) => ({ ...p, [i]: { busy: true } }));
    try {
      const r = await api.backups.testTarget(toTargetInput(value[i]), profileId);
      setProbe((p) => ({ ...p, [i]: { ok: t('backup.targets.testOk', { detail: r.detail }), seen: r.hostKey } }));
    } catch (e) {
      setProbe((p) => ({ ...p, [i]: { error: errorText(t, e) } }));
    }
  }

  return (
    <>
      {value.length === 0 && <p className="field-hint">{t('backup.targets.none')}</p>}
      {value.map((tg, i) => {
        const pr = probe[i] ?? {};
        const key = tg.hostKey !== undefined ? tg.hostKey || null : tg.pinned;
        const smb = tg.kind === 'smb';
        return (
          <fieldset key={tg.id ?? `new-${i}`} className="subform">
            <div className="form-row">
              <Field label={t('backup.targets.kind')}>
                {(id) => <Select id={id} value={tg.kind} options={kinds} onChange={(k) => update(i, { kind: k, port: undefined, tls: k === 'ftp', hostKey: undefined })} />}
              </Field>
              {!smb && <Field label={t('backup.targets.host')}>{(id) => <Input id={id} className="input mono" value={tg.host} onChange={(e) => update(i, { host: e.target.value })} />}</Field>}
              {!smb && (
                <Field label={t('backup.targets.port')}>
                  {(id) => <Input id={id} type="number" min={1} max={65535} placeholder={String(PORTS[tg.kind])} value={tg.port ?? ''} onChange={(e) => update(i, { port: Number(e.target.value) || undefined })} />}
                </Field>
              )}
            </div>
            <Field label={smb ? t('backup.targets.smbPath') : t('backup.targets.path')} hint={smb ? t('backup.targets.smbHint') : undefined}>
              {(id, d) => <Input id={id} aria-describedby={d} className="input mono" placeholder={smb ? '\\\\nas\\backups' : '/backups'} value={tg.path} onChange={(e) => update(i, { path: e.target.value })} />}
            </Field>
            <div className="form-row">
              <Field label={t('backup.targets.user')}>{(id) => <Input id={id} autoComplete="off" value={tg.user} onChange={(e) => update(i, { user: e.target.value })} />}</Field>
              <Field label={t('backup.targets.password')} hint={tg.hasPassword ? t('backup.passwordKeep') : undefined}>
                {(id, d) => <Input id={id} aria-describedby={d} type="password" autoComplete="new-password" placeholder={tg.hasPassword ? '••••••••' : ''} value={tg.password} onChange={(e) => update(i, { password: e.target.value })} />}
              </Field>
            </div>
            {tg.kind === 'ftp' && (
              <Field label={t('backup.targets.tls')} hint={t('backup.targets.tlsHint')}>
                {() => <Toggle label={t('backup.targets.tls')} checked={tg.tls} onChange={(v) => update(i, { tls: v })} />}
              </Field>
            )}
            {tg.kind === 'sftp' && (
              <Field label={t('backup.targets.hostKey')} hint={key ? undefined : t('backup.targets.hostKeyPending')}>
                {() => (
                  <div className="inline-actions">
                    {key && <code className="mono">{key}</code>}
                    {key && <Button size="sm" onClick={() => update(i, { hostKey: '' })}>{t('backup.targets.hostKeyForget')}</Button>}
                  </div>
                )}
              </Field>
            )}
            <div className="inline-actions">
              <Button size="sm" icon={PlugZap} disabled={pr.busy} onClick={() => void test(i)}>{t('backup.targets.test')}</Button>
              <Toggle label={t('backup.targets.enabled')} checked={tg.enabled} onChange={(v) => update(i, { enabled: v })} />
              <Button size="sm" variant="danger" icon={Trash2} aria-label={t('backup.targets.remove')} title={t('backup.targets.remove')} onClick={() => onChange(value.filter((_, j) => j !== i))} />
              {pr.ok && <span className="ok" role="status">{pr.ok}</span>}
            </div>
            {pr.error && <Callout tone="red">{pr.error}</Callout>}
            {tg.kind === 'sftp' && pr.seen && pr.seen !== key && (
              <Callout>
                {t('backup.targets.hostKeySeen', { key: pr.seen })}{' '}
                <Button size="sm" icon={KeyRound} onClick={() => update(i, { hostKey: pr.seen! })}>{t('backup.targets.hostKeyAccept')}</Button>
              </Callout>
            )}
          </fieldset>
        );
      })}
      <div className="inline-actions">
        <Button size="sm" icon={Plus} onClick={() => onChange([...value, blank()])}>{t('backup.targets.add')}</Button>
      </div>
    </>
  );
}
