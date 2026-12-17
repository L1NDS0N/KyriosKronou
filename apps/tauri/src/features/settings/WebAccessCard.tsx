import { Globe, Plus, Save, Trash2 } from 'lucide-react';
import { useEffect, useState } from 'react';
import { api } from '../../api/client';
import type { WebAccess } from '../../api/types';
import { Button, Callout, Card, Field, Input, Toggle } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';

/** Quem entra no painel web e o que pode fazer. Nega por padrão: lista vazia, ninguém entra. */
export function WebAccessCard() {
  const { t } = useI18n();
  const loaded = useAsync(() => api.webAccess.get());
  const [draft, setDraft] = useState<WebAccess | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  useEffect(() => { if (loaded.data) setDraft(loaded.data); }, [loaded.data]);
  if (!draft) return null;

  const patch = (p: Partial<WebAccess>) => { setSaved(false); setDraft({ ...draft, ...p }); };
  const setUser = (i: number, p: Partial<WebAccess['users'][number]>) => patch({ users: draft.users.map((u, j) => (j === i ? { ...u, ...p } : u)) });
  const save = async () => {
    setError(null);
    if (!Number.isInteger(draft.port) || draft.port < 1024 || draft.port > 65535) return setError(t('settings.web.portInvalid'));
    try {
      setDraft(await api.webAccess.save(draft));
      setSaved(true);
    } catch (e) {
      setError(errorText(t, e));
    }
  };

  return (
    <Card title={t('settings.web.title')} icon={Globe} actions={<Button variant="primary" size="sm" icon={Save} onClick={() => void save()}>{t('common.save')}</Button>}>
      {error && <Callout tone="red">{error}</Callout>}
      {saved && <Callout>{t('settings.web.saved')}</Callout>}
      <div className="setting-row">
        <div><div className="setting-label">{t('settings.web.enabled')}</div><div className="field-hint">{t('settings.web.enabledHint', { url: `http://127.0.0.1:${draft.port}` })}</div></div>
        <Toggle label={t('settings.web.enabled')} checked={draft.enabled} onChange={(v) => patch({ enabled: v })} />
      </div>
      <div className="setting-row">
        <div><div className="setting-label">{t('settings.web.bindAll')}</div><div className="field-hint">{t('settings.web.bindAllHint')}</div></div>
        <Toggle label={t('settings.web.bindAll')} checked={draft.bindAll} onChange={(v) => patch({ bindAll: v })} />
      </div>
      <Field label={t('settings.web.port')}>
        {(id) => <Input id={id} type="number" min={1024} max={65535} value={draft.port} onChange={(e) => patch({ port: Number(e.target.value) || 0 })} />}
      </Field>
      <div className="form-section-title">{t('settings.web.users')}</div>
      <p className="field-hint">{t('settings.web.usersHint')}</p>
      {draft.users.length === 0 && <Callout>{t('settings.web.empty')}</Callout>}
      {draft.users.map((u, i) => (
        <div className="inline-form" key={i}>
          <Field label={t('settings.web.login')} hint={u.githubId ? t('settings.web.pinned', { id: u.githubId }) : t('settings.web.unpinned')}>
            {(id, d) => <Input id={id} aria-describedby={d} value={u.login} onChange={(e) => setUser(i, { login: e.target.value })} />}
          </Field>
          <Field label={t('settings.web.scopes')} hint={t('settings.web.scopesHint')}>
            {(id, d) => <Input id={id} aria-describedby={d} value={u.scopes.join(', ')} onChange={(e) => setUser(i, { scopes: e.target.value.split(/[\s,;]+/).filter(Boolean) })} />}
          </Field>
          <Button variant="danger" size="sm" icon={Trash2} aria-label={t('common.delete')} onClick={() => patch({ users: draft.users.filter((_, j) => j !== i) })} />
        </div>
      ))}
      <Button size="sm" icon={Plus} onClick={() => patch({ users: [...draft.users, { githubId: null, login: '', scopes: ['*:view'] }] })}>{t('settings.web.add')}</Button>
      <p className="field-hint">{t('settings.web.restartHint')}</p>
    </Card>
  );
}
