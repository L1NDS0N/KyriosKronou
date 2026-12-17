import { useEffect, useState } from 'react';
import { FolderSync } from 'lucide-react';
import { api } from '../../api/client';
import type { DeviceView, FolderHooks, FolderType, FolderView, StFolder, Task, VersioningType } from '../../api/types';
import { Button, Callout, Field, Input, Modal, PathInput, Select, Textarea } from '../../components/ui';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';
import { shortId } from './NetworkPage';
import { emptyHooks, FolderHooksSection, outcomeText } from './FolderHooksSection';

const TYPES: FolderType[] = ['sendreceive', 'sendonly', 'receiveonly', 'receiveencrypted'];
const VERSIONING: VersioningType[] = ['', 'trashcan', 'simple', 'staggered'];

export function newFolder(selfId: string): StFolder {
  return {
    id: Math.random().toString(36).slice(2, 7) + '-' + Math.random().toString(36).slice(2, 7),
    label: '', path: '', type: 'sendreceive', devices: [{ deviceID: selfId }],
    fsWatcherEnabled: true, rescanIntervalS: 3600,
    ignorePerms: false, syncOwnership: false, sendOwnership: false, syncXattrs: false, sendXattrs: false,
    versioning: { type: '', params: {} },
  };
}

interface Props {
  view?: FolderView;
  selfId: string;
  devices: DeviceView[];
  onClose(): void;
  onSaved(): void;
}

export function FolderModal({ view, selfId, devices, onClose, onSaved }: Props) {
  const { t } = useI18n();
  const [f, setF] = useState<StFolder>(() => view ? structuredClone(view.folder) : newFolder(selfId));
  const [ignores, setIgnores] = useState<string | null>(view ? null : '');
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [hooks, setHooks] = useState<FolderHooks>(emptyHooks);
  // Só grava gatilhos depois de lê-los: salvar antes (ou com a leitura
  // falhando) gravaria o formulário vazio por cima dos que existem.
  const [hooksReady, setHooksReady] = useState(!view);
  const [tasks, setTasks] = useState<Task[]>([]);
  const [result, setResult] = useState<{ error: boolean; text: string } | null>(null);
  const set = (patch: Partial<StFolder>) => setF((x) => ({ ...x, ...patch }));
  const param = (k: string) => f.versioning.params[k] ?? '';
  const setParam = (k: string, v: string) => setF((x) => ({ ...x, versioning: { ...x.versioning, params: { ...x.versioning.params, [k]: v } } }));

  useEffect(() => {
    if (view) api.network.ignores(view.folder.id).then((l) => setIgnores(l.join('\n')), () => setIgnores(''));
    api.tasks.list().then(setTasks, () => setTasks([]));
    if (view) api.network.folderHooks().then((all) => { if (all[view.folder.id]) setHooks(all[view.folder.id]); setHooksReady(true); }, () => setHooksReady(false));
  }, [view]);

  const shared = new Set(f.devices.map((d) => d.deviceID));
  const toggleDevice = (id: string, on: boolean) => set({ devices: on ? [...f.devices, { deviceID: id }] : f.devices.filter((d) => d.deviceID !== id) });
  const receiveOnly = f.type === 'receiveonly';

  const save = async () => {
    setError(null);
    setSaving(true);
    try {
      await api.network.saveFolder(f);
      if (hooksReady) await api.network.saveFolderHooks(f.id, hooks);
      if (ignores !== null) await api.network.saveIgnores(f.id, ignores.split('\n').map((l) => l.trimEnd()).filter(Boolean));
      onSaved();
    } catch (e) { setError(errorText(t, e)); } finally { setSaving(false); }
  };

  // Compactar/restaurar usam a política GRAVADA: grava antes, para o manual
  // e o automático nunca divergirem.
  const runCompression = async (restore: boolean) => {
    if (!view) return;
    const name = f.label || f.id;
    if (!window.confirm(restore ? t('network.confirmRestore') : t('network.confirmCompress', { name }))) return;
    setResult(null);
    setSaving(true);
    try {
      await api.network.saveFolderHooks(f.id, hooks);
      const o = restore ? await api.network.restoreFolder(f.id) : await api.network.compressFolder(f.id);
      setResult({ error: !o.ok, text: outcomeText(t, o, restore) });
    } catch (e) { setResult({ error: true, text: errorText(t, e) }); } finally { setSaving(false); }
  };

  return (
    <Modal title={t('network.folderEditor')} icon={FolderSync} size="wide" onClose={onClose}
      footer={<><Button onClick={onClose}>{t('common.cancel')}</Button><Button variant="primary" disabled={saving} onClick={() => void save()}>{t('common.save')}</Button></>}>
      {error && <Callout tone="red">{error}</Callout>}
      <Field label={t('network.folderLabel')}>{(id) => <Input id={id} value={f.label} onChange={(e) => set({ label: e.target.value })} />}</Field>
      <Field label={t('network.folderId')} hint={t('network.folderIdHint')}>{(id) => <Input id={id} value={f.id} disabled={!!view} onChange={(e) => set({ id: e.target.value })} />}</Field>
      <Field label={t('network.folderPath')} hint={t('network.folderPathHint')}>{(id) => <PathInput id={id} kind="directory" value={f.path} placeholder="D:\Dados\Pasta" onChange={(v) => set({ path: v })} />}</Field>
      <Field label={t('network.folderType')}>{(id) => <Select id={id} value={f.type} options={TYPES.map((v) => ({ value: v, label: t(`network.folderTypes.${v}`) }))} onChange={(type) => set({ type })} />}</Field>

      <div className="form-section-title">{t('network.shareWith')}</div>
      {devices.length === 0 && <p className="field-hint">{t('network.noDevices')}</p>}
      <div className="checklist" role="group" aria-label={t('network.shareWith')}>
        {devices.map((d) => (
          <label key={d.device.deviceID} className="checklist-item">
            <input type="checkbox" checked={shared.has(d.device.deviceID)} disabled={!d.authorized && !shared.has(d.device.deviceID)} onChange={(e) => toggleDevice(d.device.deviceID, e.target.checked)} />
            <span>{d.device.name || d.auth?.name || shortId(d.device.deviceID)} {!d.authorized && `(${t('network.notAuthorized')})`}</span>
          </label>
        ))}
      </div>

      <div className="form-section-title">{t('network.folderTabAdvanced')}</div>
      <label className="checklist-item"><input type="checkbox" checked={f.fsWatcherEnabled} onChange={(e) => set({ fsWatcherEnabled: e.target.checked })} /><span>{t('network.watchChanges')}</span></label>
      <Field label={t('network.rescanInterval')}>{(id) => <Input id={id} type="number" min={1} value={f.rescanIntervalS} onChange={(e) => set({ rescanIntervalS: Number(e.target.value) })} />}</Field>
      <label className="checklist-item"><input type="checkbox" checked={f.ignorePerms} onChange={(e) => set({ ignorePerms: e.target.checked })} /><span>{t('network.ignorePerms')}</span></label>
      <label className="checklist-item"><input type="checkbox" checked={f.syncOwnership} onChange={(e) => set({ syncOwnership: e.target.checked })} /><span>{t('network.syncOwnership')}</span></label>
      <label className="checklist-item"><input type="checkbox" checked={f.syncXattrs} onChange={(e) => set({ syncXattrs: e.target.checked })} /><span>{t('network.syncXattrs')}</span></label>
      {receiveOnly && (f.syncOwnership || f.syncXattrs) && <p className="field-hint">{t('network.receiveOnlyMetadata')}</p>}

      <div className="form-section-title">{t('network.versioning')}</div>
      <Field label={t('network.versioning')}>{(id) => <Select id={id} value={f.versioning.type} options={VERSIONING.map((v) => ({ value: v, label: t(`network.versioningTypes.${v || 'off'}`) }))} onChange={(type) => setF((x) => ({ ...x, versioning: { ...x.versioning, type } }))} />}</Field>
      {f.versioning.type === 'simple' && <Field label={t('network.keep')}>{(id) => <Input id={id} type="number" min={1} value={param('keep') || '5'} onChange={(e) => setParam('keep', e.target.value)} />}</Field>}
      {f.versioning.type === 'trashcan' && <Field label={t('network.cleanoutDays')}>{(id) => <Input id={id} type="number" min={1} value={param('cleanoutDays') || '30'} onChange={(e) => setParam('cleanoutDays', e.target.value)} />}</Field>}
      {f.versioning.type === 'staggered' && <Field label={t('network.maxAgeDays')}>{(id) => <Input id={id} type="number" min={1} value={Math.round(Number(param('maxAge') || 31_536_000) / 86400)} onChange={(e) => setParam('maxAge', String(Number(e.target.value) * 86400))} />}</Field>}

      {hooksReady && <FolderHooksSection hooks={hooks} tasks={tasks} onChange={setHooks} busy={saving} result={result}
        onCompress={view ? () => void runCompression(false) : undefined} onRestore={view ? () => void runCompression(true) : undefined} />}

      <div className="form-section-title">{t('network.folderTabIgnores')}</div>
      <Field label={t('network.ignorePatterns')}>{(id) => <Textarea id={id} rows={4} value={ignores ?? ''} disabled={ignores === null} onChange={(e) => setIgnores(e.target.value)} />}</Field>
    </Modal>
  );
}
