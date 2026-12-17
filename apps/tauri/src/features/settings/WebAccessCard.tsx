import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { Globe, Plus, Save, Trash2, TriangleAlert } from 'lucide-react';
import { api } from '../../api/client';
import type { WebAccessView, WebSession } from '../../api/types';
import { Badge, Button, Callout, Card, DataTable, Field, Input, Toggle, type Column } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n, type MessageKey } from '../../i18n';
import { errorText, formatDateTime } from '../../lib/format';
import { expandScopes, scopesToSave } from './webScopes';

const STATUS_POLL_MS = 5000;

/** Configuração do painel web: ligar, porta, interfaces, quem entra e o que
 *  cada conta faz. Quem hospeda (serviço ou esta janela) relê sozinho. */
export function WebAccessCard() {
  const { t, lang } = useI18n();
  const view = useAsync(() => api.webAccess.get());
  const [data, setData] = useState<WebAccessView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [port, setPort] = useState('');
  const [newLogin, setNewLogin] = useState('');
  const [selected, setSelected] = useState<string | null>(null);
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [all, setAll] = useState(false);

  useEffect(() => { if (view.data) setData(view.data); }, [view.data]);
  useEffect(() => { if (view.data) setPort(String(view.data.access.port)); }, [view.data?.access.port]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    const h = window.setInterval(() => void view.reload(), STATUS_POLL_MS);
    return () => window.clearInterval(h);
  }, [view.reload]); // eslint-disable-line react-hooks/exhaustive-deps

  const users = data?.access.users ?? [];
  const user = users.find((u) => u.login === selected) ?? users[0] ?? null;
  // Grade recarregada só ao trocar de conta, não a cada leitura de estado.
  useEffect(() => {
    if (!user || !data) return;
    setChecked(expandScopes(user.scopes, data.screens, data.actions));
    setAll(user.scopes.includes('*'));
  }, [user?.login, user?.scopes.join(','), data?.screens.length]); // eslint-disable-line react-hooks/exhaustive-deps

  const apply = async (f: () => Promise<WebAccessView>, ok?: string) => {
    setError(null);
    setNotice(null);
    try { setData(await f()); if (ok) setNotice(ok); } catch (e) { setError(errorText(t, e)); }
  };

  const status = useMemo(() => {
    if (!data?.access.enabled) return t('web.access.statusOff');
    const s = data.status;
    if (s?.listening) return t('web.access.statusListening', { addr: s.listening, host: t(`web.access.host.${s.role}` as MessageKey) });
    if (s?.error) return t(s.error as MessageKey);
    return t('web.access.statusWaiting');
  }, [data, t]);

  if (!data) return <Card title={t('web.access.title')} icon={Globe}>{view.error ? <Callout tone="red">{errorText(t, view.error)}</Callout> : <p className="field-hint">{t('common.loading')}</p>}</Card>;
  const a = data.access;
  const setServer = (enabled: boolean, bindAll: boolean) => apply(() => api.webAccess.setServer(enabled, Number(port) || 0, bindAll));
  const add = (e: FormEvent) => {
    e.preventDefault();
    const login = newLogin.trim();
    if (!login) return;
    void apply(async () => { const v = await api.webAccess.addUser(login); setNewLogin(''); setSelected(v.access.users[v.access.users.length - 1]?.login ?? null); return v; });
  };
  const toggle = (scope: string, on: boolean) => {
    const next = new Set(checked);
    if (on) next.add(scope); else next.delete(scope);
    setChecked(next);
    setAll(false);
  };
  const sessionCols: Column<WebSession>[] = [
    { key: 'login', header: 'GitHub', render: (s) => <code>{s.login}</code> },
    { key: 'ip', header: t('web.access.ip'), render: (s) => s.ip },
    { key: 'since', header: t('web.access.since'), render: (s) => formatDateTime(lang, s.createdAt) },
    { key: 'last', header: t('web.access.lastSeen'), render: (s) => formatDateTime(lang, s.lastSeen) },
  ];

  return (
    <Card title={t('web.access.title')} icon={Globe}>
      <p className="field-hint">{t('web.access.intro')}</p>
      {error && <Callout tone="red">{error}</Callout>}
      {notice && <Callout>{notice}</Callout>}

      <div className="setting-row">
        <div><div className="setting-label">{t('web.access.enabled')}</div><div className="field-hint" role="status">{status}</div></div>
        <Toggle label={t('web.access.enabled')} checked={a.enabled} onChange={(v) => void setServer(v, a.bindAll)} />
      </div>
      <div className="setting-row">
        <div><div className="setting-label">{t('web.access.bindAll')}</div><div className="field-hint">{t('web.access.bindAllWarn')}</div></div>
        <Toggle label={t('web.access.bindAll')} checked={a.bindAll} onChange={(v) => void setServer(a.enabled, v)} />
      </div>
      {a.bindAll && <Callout tone="red">{t('web.access.bindAllWarn')}</Callout>}
      <form className="inline-form" onSubmit={(e) => { e.preventDefault(); void setServer(a.enabled, a.bindAll); }}>
        <Field label={t('web.access.port')}>{(id) => <Input id={id} type="number" min={1024} max={65535} value={port} onChange={(e) => setPort(e.target.value)} />}</Field>
        <Button type="submit" icon={Save} disabled={String(a.port) === port}>{t('common.save')}</Button>
      </form>

      <h4 className="setting-label">{t('web.access.users')}</h4>
      {users.length === 0 && <Callout>{t('web.access.noUsers')}</Callout>}
      {users.map((u) => (
        <div key={u.login} className="web-user-row" aria-current={u.login === user?.login}>
          <button type="button" className="web-user-login" onClick={() => setSelected(u.login)}>
            <code>{u.login}</code> {u.githubId ? <Badge>#{u.githubId}</Badge> : <Badge tone="amber">{t('web.access.pendingId')}</Badge>}
          </button>
          <Button size="sm" variant="danger" icon={Trash2} aria-label={t('web.access.remove')} title={t('web.access.remove')}
            onClick={() => { if (window.confirm(t('web.access.confirmRemove', { login: u.login }))) void apply(() => api.webAccess.removeUser(u.login)); }} />
        </div>
      ))}
      <form className="inline-form" onSubmit={add}>
        <Input aria-label={t('web.access.loginPlaceholder')} placeholder={t('web.access.loginPlaceholder')} value={newLogin} onChange={(e) => setNewLogin(e.target.value)} />
        <Button type="submit" icon={Plus} disabled={!newLogin.trim()}>{t('web.access.addUser')}</Button>
      </form>

      {user && (
        <>
          <h4 className="setting-label">{t('web.access.permissions', { login: user.login })}</h4>
          <p className="field-hint"><TriangleAlert aria-hidden size={14} /> {t('web.access.writeWarn')}</p>
          <label className="checklist-item"><input type="checkbox" checked={all} onChange={(e) => setAll(e.target.checked)} /><span>{t('web.access.all')}</span></label>
          <div className="perm-grid" role="group" aria-label={t('web.access.permissions', { login: user.login })}>
            {data.screens.map((s) => (
              <div key={s} className="perm-screen">
                <div className="perm-screen-name">{t(`web.screen.${s}` as MessageKey)}</div>
                {data.actions.map((act) => (
                  <label key={act} className="checklist-item">
                    <input type="checkbox" disabled={all} checked={all || checked.has(`${s}:${act}`)} onChange={(e) => toggle(`${s}:${act}`, e.target.checked)} />
                    <span>{t(`web.action.${act}` as MessageKey)}</span>
                  </label>
                ))}
              </div>
            ))}
          </div>
          <Button variant="primary" icon={Save} onClick={() => void apply(() => api.webAccess.setScopes(user.login, scopesToSave(all, checked, data.screens, data.actions)), t('web.access.saved'))}>{t('common.save')}</Button>
        </>
      )}

      <h4 className="setting-label">{t('web.access.sessions')}</h4>
      <DataTable columns={sessionCols} rows={data.status?.sessions ?? []} rowKey={(s) => `${s.githubId}-${s.createdAt}`} empty={<p className="field-hint">{t('web.access.noSessions')}</p>} />
    </Card>
  );
}
