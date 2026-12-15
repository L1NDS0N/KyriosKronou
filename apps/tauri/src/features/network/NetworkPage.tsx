import { useEffect, useState } from 'react';
import { Activity, Download, HardDriveDownload, UserCheck, ArrowDownToLine, ArrowUpFromLine, Clock, Compass, Database, FolderSync, HardDrive, LogOut, MonitorSmartphone, Pencil, Play, Plus, Radio, RefreshCw, ShieldCheck, Square, Trash2, Unplug } from 'lucide-react';
import { api, isWeb } from '../../api/client';
import type { DeviceFlow, DeviceView, FolderView, NetworkInstance, NetworkOverview } from '../../api/types';
import { Badge, Button, Callout, Card, DataTable, EmptyState, Field, Input, Modal, StatCard, StatsGrid, type Column } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText, formatBytes, formatDateTime } from '../../lib/format';
import { FolderModal } from './FolderModal';

/** Intervalo da atualização das métricas com o daemon de pé. */
const POLL_MS = 3000;

export function formatUptime(secs: number): string {
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  return d > 0 ? `${d}d ${h}h ${m}m` : h > 0 ? `${h}h ${m}m` : `${m}m`;
}

export const shortId = (id: string) => id.slice(0, 7);

export function NetworkPage() {
  const { t, lang } = useI18n();
  const status = useAsync(() => api.network.status());
  const running = status.data?.running ?? false;
  const devices = useAsync(() => api.network.devices(), [running]);
  const folders = useAsync(() => (running ? api.network.folders() : Promise.resolve([] as FolderView[])), [running]);
  const identity = useAsync(() => api.network.identity());
  const [overview, setOverview] = useState<NetworkOverview | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [login, setLogin] = useState<DeviceFlow | null>(null);
  const [loginMsg, setLoginMsg] = useState<string | null>(null);
  const [editing, setEditing] = useState<{ folder?: FolderView } | null>(null);
  const [newDevice, setNewDevice] = useState({ id: '', name: '' });
  const instances = useAsync(() => api.network.instances(), [running]);
  const [newInstance, setNewInstance] = useState('');

  useEffect(() => {
    if (!running) { setOverview(null); return; }
    let alive = true;
    const tick = () => api.network.overview().then((o) => { if (alive) setOverview(o); }, () => undefined);
    void tick();
    const h = window.setInterval(tick, POLL_MS);
    return () => { alive = false; window.clearInterval(h); };
  }, [running]);

  // Device Flow: a tela só repete o pedido; quem confirma a identidade é o backend.
  useEffect(() => {
    if (!login) return;
    let alive = true;
    let timer = 0;
    const deadline = Date.now() + login.expiresIn * 1000;
    const poll = async (wait: number) => {
      timer = window.setTimeout(async () => {
        if (!alive) return;
        if (Date.now() > deadline) { setLoginMsg(t('network.loginExpired')); return; }
        try {
          const r = await api.network.loginPoll(login.deviceCode);
          if (!alive) return;
          if (r.status === 'pending') void poll(r.interval);
          else if (r.status === 'done') { setLogin(null); void identity.reload(); }
          else setLoginMsg(t(r.status === 'expired' ? 'network.loginExpired' : 'network.loginDenied'));
        } catch (e) { if (alive) setLoginMsg(errorText(t, e)); }
      }, wait * 1000);
    };
    void poll(login.interval);
    return () => { alive = false; window.clearTimeout(timer); };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [login]);

  const act = async (fn: () => Promise<unknown>) => {
    setError(null);
    setBusy(true);
    try { await fn(); } catch (e) { setError(errorText(t, e)); } finally {
      setBusy(false);
      void status.reload(); void devices.reload(); void folders.reload(); void instances.reload();
    }
  };

  const startLogin = () => act(async () => { setLoginMsg(null); setLogin(await api.network.loginStart()); });
  const actor = identity.data;
  const st = status.data;

  const deviceCols: Column<DeviceView>[] = [
    { key: 'name', header: t('network.colName'), render: (d) => <>{d.device.name || d.auth?.name || '—'} {d.isSelf && <Badge>{t('network.thisMachine')}</Badge>}</> },
    { key: 'id', header: t('network.colDeviceId'), render: (d) => <code title={d.device.deviceID}>{shortId(d.device.deviceID)}</code> },
    {
      key: 'state', header: t('network.colState'), width: '150px',
      render: (d) => d.isSelf ? null : (
        <>
          <Badge tone={d.connected ? 'green' : undefined}>{d.connected ? t('network.connected') : t('network.disconnected')}</Badge>
          {d.lastSeen && !d.connected && <div className="field-hint">{formatDateTime(lang, d.lastSeen)}</div>}
        </>
      ),
    },
    { key: 'gh', header: t('network.colGitHub'), render: (d) => d.isSelf ? null : d.auth ? `@${d.auth.githubLogin}` : <Badge tone="red">{t('network.notAuthorized')}</Badge> },
    {
      key: 'act', header: '', width: '200px',
      render: (d) => d.isSelf ? null : (
        <div className="list-item-actions">
          {!d.authorized && <Button size="sm" icon={ShieldCheck} disabled={!actor || busy} title={actor ? undefined : t('network.loginRequired')} onClick={() => void act(() => api.network.authorize(d.device.deviceID, d.device.name ?? ''))}>{t('network.authorize')}</Button>}
          <Button size="sm" variant="danger" icon={Trash2} disabled={busy} onClick={() => { if (window.confirm(t('network.confirmRevoke', { name: d.device.name || shortId(d.device.deviceID) }))) void act(() => api.network.revoke(d.device.deviceID)); }}>{t('network.revoke')}</Button>
        </div>
      ),
    },
  ];

  const folderCols: Column<FolderView>[] = [
    { key: 'label', header: t('network.colLabel'), render: (f) => <>{f.folder.label || f.folder.id} {!f.authorized && <Badge tone="red">{t('network.notAuthorized')}</Badge>}</> },
    { key: 'path', header: t('network.colPath'), render: (f) => <code>{f.folder.path}</code> },
    { key: 'type', header: t('network.colType'), width: '150px', render: (f) => t(`network.folderTypes.${f.folder.type}`) },
    { key: 'devs', header: t('network.colDevices'), width: '90px', render: (f) => f.folder.devices.filter((d) => d.deviceID !== st?.deviceId).length },
    { key: 'state', header: t('network.colState'), width: '130px', render: (f) => f.folder.paused === true ? <Badge tone="amber">{t('network.paused')}</Badge> : f.completion === null ? f.state : `${Math.floor(f.completion)}%` },
    {
      key: 'act', header: '', width: '190px',
      render: (f) => (
        <div className="list-item-actions">
          {f.folder.paused === true && <Button size="sm" icon={Play} aria-label={t('network.resume')} title={t('network.resume')} onClick={() => void act(() => api.network.resumeFolder(f.folder.id))} />}
          <Button size="sm" icon={RefreshCw} aria-label={t('network.rescan')} title={t('network.rescan')} onClick={() => void act(() => api.network.rescan(f.folder.id))} />
          <Button size="sm" icon={Pencil} aria-label={t('common.edit')} title={t('common.edit')} onClick={() => setEditing({ folder: f })} />
          <Button size="sm" variant="danger" icon={Trash2} aria-label={t('common.delete')} title={t('common.delete')} onClick={() => { if (window.confirm(t('network.confirmDeleteFolder', { name: f.folder.label || f.folder.id }))) void act(() => api.network.deleteFolder(f.folder.id)); }} />
        </div>
      ),
    },
  ];

  const instanceCols: Column<NetworkInstance>[] = [
    { key: 'name', header: t('network.colName'), render: (i) => i.name },
    { key: 'id', header: t('network.colDeviceId'), render: (i) => i.deviceId ? <code title={i.deviceId}>{shortId(i.deviceId)}</code> : '—' },
    { key: 'state', header: t('network.colState'), width: '150px', render: (i) => <Badge tone={i.running ? 'green' : undefined}>{i.running ? t('network.running') : t('network.stopped')}</Badge> },
    { key: 'home', header: t('network.home'), render: (i) => <code>{i.home}</code> },
    {
      key: 'act', header: '', width: '150px',
      render: (i) => (
        <div className="list-item-actions">
          {i.running
            ? <Button size="sm" icon={Square} aria-label={t('network.instanceStop')} title={t('network.instanceStop')} disabled={busy} onClick={() => void act(() => api.network.stopInstance(i.id))} />
            : <Button size="sm" icon={Play} aria-label={t('network.instanceStart')} title={t('network.instanceStart')} disabled={busy} onClick={() => void act(() => api.network.startInstance(i.id))} />}
          <Button size="sm" variant="danger" icon={Trash2} aria-label={t('common.delete')} title={t('common.delete')} disabled={busy} onClick={() => { if (window.confirm(t('network.confirmRemoveInstance', { name: i.name }))) void act(() => api.network.removeInstance(i.id)); }} />
        </div>
      ),
    },
  ];
  const extraInstances = (instances.data ?? []).filter((i) => !i.isDefault);

  const unauthorizedFolders = (folders.data ?? []).filter((f) => !f.authorized).length;

  return (
    <>
      {(error || status.error) && <Callout tone="red">{error ?? errorText(t, status.error)}</Callout>}

      <Card title={t('network.daemon')} icon={Radio} actions={st?.installed && (running
        ? <Button icon={Square} disabled={busy} onClick={() => void act(() => api.network.stop())}>{t('network.stop')}</Button>
        : <Button variant="primary" icon={Play} disabled={busy} onClick={() => void act(() => api.network.start())}>{busy ? t('network.starting') : t('network.start')}</Button>)}>
        {st && !st.installed && (
          <>
            <EmptyState icon={Unplug} title={t('network.installTitle')} text={t('network.installDesc')} />
            {/* Instalar pede UAC na máquina: na web só o aviso. */}
            {!isWeb && <div className="list-item-actions">
              <Button variant="primary" icon={Download} disabled={busy} onClick={() => { if (window.confirm(t('network.confirmInstall'))) void act(() => api.network.install()); }}>{busy ? t('network.installing') : t('network.install')}</Button>
            </div>}
            <p className="field-hint">{isWeb ? t('web.desktopOnly') : t('network.installUac')}</p>
          </>
        )}
        {st?.installed && (
          <div className="list-item-meta">
            <span><Badge tone={running ? 'green' : 'amber'}>{running ? t('network.running') : t('network.stopped')}</Badge></span>
            {st.version && <span>{t('network.detectedVersion', { v: st.version.text })}</span>}
            {st.port && <span>{t('network.port', { port: st.port })}</span>}
            <span>{t('network.home')}: <code>{st.home}</code></span>
            {!running && <span>{t('network.startDesc')}</span>}
          </div>
        )}
      </Card>

      {overview && (
        <StatsGrid>
          <StatCard icon={ArrowDownToLine} label={t('network.metricReceive')} value={`${formatBytes(overview.inRate)}/s`} />
          <StatCard icon={ArrowUpFromLine} label={t('network.metricSend')} value={`${formatBytes(overview.outRate)}/s`} />
          <StatCard icon={HardDrive} label={t('network.metricLocalState')} value={`${overview.localFiles} · ${formatBytes(overview.localBytes)}`} />
          <StatCard icon={Activity} label={t('network.metricListeners')} value={`${overview.listenersOk}/${overview.listenersTotal}`} tone={overview.listenersOk < overview.listenersTotal ? 'amber' : 'green'} />
          <StatCard icon={Compass} label={t('network.metricDiscovery')} value={overview.discoveryEnabled ? `${overview.discoveryOk}/${overview.discoveryTotal}` : t('network.off')} />
          <StatCard icon={Clock} label={t('network.metricUptime')} value={formatUptime(overview.uptimeSecs)} />
          <StatCard icon={MonitorSmartphone} label={t('network.connections')} value={overview.connections} />
          <StatCard icon={Database} label={t('network.metricVersion')} value={overview.version} />
        </StatsGrid>
      )}
      {overview && <p className="field-hint">{t('network.metricIdentity')}: <code>{overview.deviceID}</code></p>}

      {/* Na web a identidade é a conta que entrou no painel: não há login à parte. */}
      <Card title={t('network.identity')} icon={UserCheck} actions={isWeb ? undefined : actor
        ? <Button icon={LogOut} onClick={() => void act(async () => { await api.network.logout(); await identity.reload(); })}>{t('network.logout')}</Button>
        : <Button variant="primary" icon={UserCheck} disabled={busy} onClick={() => void startLogin()}>{t('network.loginGitHub')}</Button>}>
        <p>{actor ? t('network.loggedInAs', { login: actor.githubLogin, id: actor.githubId }) : t('network.loginRequiredDesc')}</p>
      </Card>

      <Card title={t('network.devices')} icon={MonitorSmartphone} flush>
        <DataTable columns={deviceCols} rows={devices.data ?? []} rowKey={(d) => d.device.deviceID} empty={<EmptyState icon={MonitorSmartphone} title={t('network.noDevices')} />} />
        <form className="inline-form" onSubmit={(e) => { e.preventDefault(); void act(async () => { await api.network.authorize(newDevice.id, newDevice.name); setNewDevice({ id: '', name: '' }); }); }}>
          <Field label={t('network.colDeviceId')}>{(id) => <Input id={id} value={newDevice.id} placeholder="XXXXXXX-XXXXXXX-…" onChange={(e) => setNewDevice({ ...newDevice, id: e.target.value })} />}</Field>
          <Field label={t('network.colName')}>{(id) => <Input id={id} value={newDevice.name} onChange={(e) => setNewDevice({ ...newDevice, name: e.target.value })} />}</Field>
          <Button type="submit" variant="primary" icon={Plus} disabled={!actor || busy || !newDevice.id.trim()} title={actor ? undefined : t('network.loginRequired')}>{t('network.addDevice')}</Button>
        </form>
      </Card>

      {st?.installed && (
        <Card title={t('network.instances')} icon={HardDriveDownload} flush>
          <p className="field-hint">{t('network.instancesDesc')}</p>
          <DataTable columns={instanceCols} rows={extraInstances} rowKey={(i) => i.id} empty={<EmptyState icon={HardDriveDownload} title={t('network.noInstances')} />} />
          <form className="inline-form" onSubmit={(e) => { e.preventDefault(); void act(async () => { await api.network.createInstance(newInstance); setNewInstance(''); }); }}>
            <Field label={t('network.instanceName')}>{(id) => <Input id={id} value={newInstance} placeholder="HD Externo" onChange={(e) => setNewInstance(e.target.value)} />}</Field>
            <Button type="submit" icon={Plus} disabled={busy || !newInstance.trim()}>{t('network.newInstance')}</Button>
          </form>
        </Card>
      )}

      {running && (
        <Card title={t('network.folders')} icon={FolderSync} flush actions={<Button variant="primary" icon={Plus} onClick={() => setEditing({})}>{t('network.newFolder')}</Button>}>
          {unauthorizedFolders > 0 && <Callout tone="red">{t('network.unauthorizedFolders', { n: unauthorizedFolders })}</Callout>}
          <DataTable columns={folderCols} rows={folders.data ?? []} rowKey={(f) => f.folder.id} empty={<EmptyState icon={FolderSync} title={t('network.noFolders')} />} />
        </Card>
      )}

      {login && (
        <Modal title={t('network.loginGitHub')} icon={UserCheck} onClose={() => setLogin(null)} footer={<Button onClick={() => setLogin(null)}>{t('common.cancel')}</Button>}>
          <p>{t('network.loginInstructions')}</p>
          <p><code>{login.verificationUri}</code></p>
          <p className="user-code" data-testid="user-code">{login.userCode}</p>
          {loginMsg ? <Callout tone="red">{loginMsg}</Callout> : <p className="field-hint">{t('network.loginWaiting')}</p>}
        </Modal>
      )}

      {editing && st && (
        <FolderModal
          view={editing.folder}
          selfId={st.deviceId}
          devices={(devices.data ?? []).filter((d) => !d.isSelf)}
          onClose={() => setEditing(null)}
          onSaved={() => { setEditing(null); void folders.reload(); }}
        />
      )}
    </>
  );
}
