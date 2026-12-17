import { useEffect, useState } from 'react';
import { useAsync } from '../../hooks/useAsync';
import { FolderSync } from 'lucide-react';
import { api } from '../../api/client';
import type { DeviceView, FolderType, FolderView, StFolder, VersioningType, FolderHooks } from '../../api/types';
import { Button, Callout, Field, Input, Modal, Select, Textarea } from '../../components/ui';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';
import { shortId } from './NetworkPage';

const TYPES: FolderType[] = ['sendreceive', 'sendonly', 'receiveonly', 'receiveencrypted'];
const VERSIONING: VersioningType[] = ['', 'trashcan', 'simple', 'staggered'];

const COMPRESSION = ['none', 'perFile', 'archive'] as const;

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
  const [hooks, setHooks] = useState<FolderHooks>({ folderId: '', preTaskId: null, postTaskId: null, preBlocks: false, compression: { mode: 'none', level: 5, archivePath: '', extensions: [], excludes: [], minSizeBytes: 0 } });
  const [note, setNote] = useState<string | null>(null);
  // Pasta nova não tem o que carregar. Na existente, os campos esperam a resposta:
  // senão ela chegaria depois e apagaria o que a pessoa já escolheu.
  const [hooksLoaded, setHooksLoaded] = useState(!view);
  const comp = hooks.compression;
  const setComp = (patch: Partial<FolderHooks['compression']>) => setHooks((h) => ({ ...h, compression: { ...h.compression, ...patch } }));
  const lines = (v: string) => v.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  const runNow = async (fn: () => Promise<string>) => {
    setError(null);
    setNote(null);
    setSaving(true);
    try { setNote(await fn()); } catch (e) { setError(errorText(t, e)); } finally { setSaving(false); }
  };
  const tasks = useAsync(() => api.tasks.list());
  const set = (patch: Partial<StFolder>) => setF((x) => ({ ...x, ...patch }));
  const param = (k: string) => f.versioning.params[k] ?? '';
  const setParam = (k: string, v: string) => setF((x) => ({ ...x, versioning: { ...x.versioning, params: { ...x.versioning.params, [k]: v } } }));

  useEffect(() => {
    if (view) api.network.ignores(view.folder.id).then((l) => setIgnores(l.join('\n')), () => setIgnores(''));
    // Leitura que falha deixa a seção escondida e o salvar não regrava os gatilhos
    // (gravaria os valores padrão por cima dos que existem).
    if (view) api.network.hooks(view.folder.id).then((h) => { setHooks(h); setHooksLoaded(true); }, () => undefined);
  }, [view]);

  const shared = new Set(f.devices.map((d) => d.deviceID));
  const toggleDevice = (id: string, on: boolean) => set({ devices: on ? [...f.devices, { deviceID: id }] : f.devices.filter((d) => d.deviceID !== id) });
  const receiveOnly = f.type === 'receiveonly';
  const taskOptions = [{ value: '', label: t('network.noTask') }, ...(tasks.data ?? []).map((x) => ({ value: x.id, label: x.enabled ? x.name : `${x.name} (${t('network.taskDisabled')})` }))];

  const save = async () => {
    setError(null);
    setSaving(true);
    try {
      await api.network.saveFolder(f);
      if (hooksLoaded) await api.network.saveHooks({ ...hooks, folderId: f.id });
      if (ignores !== null) await api.network.saveIgnores(f.id, ignores.split('\n').map((l) => l.trimEnd()).filter(Boolean));
      onSaved();
    } catch (e) { setError(errorText(t, e)); } finally { setSaving(false); }
  };

  return (
    <Modal title={t('network.folderEditor')} icon={FolderSync} size="wide" onClose={onClose}
      footer={<><Button onClick={onClose}>{t('common.cancel')}</Button><Button variant="primary" disabled={saving} onClick={() => void save()}>{t('common.save')}</Button></>}>
      {error && <Callout tone="red">{error}</Callout>}
      <Field label={t('network.folderLabel')}>{(id) => <Input id={id} value={f.label} onChange={(e) => set({ label: e.target.value })} />}</Field>
      <Field label={t('network.folderId')} hint={t('network.folderIdHint')}>{(id) => <Input id={id} value={f.id} disabled={!!view} onChange={(e) => set({ id: e.target.value })} />}</Field>
      <Field label={t('network.folderPath')} hint={t('network.folderPathHint')}>{(id) => <Input id={id} value={f.path} placeholder="D:\Dados\Pasta" onChange={(e) => set({ path: e.target.value })} />}</Field>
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

      {hooksLoaded && <>
      <div className="form-section-title">{t('network.hooks')}</div>
      <p className="field-hint">{t('network.hooksHint')}</p>
      <Field label={t('network.preTask')}>{(id) => <Select id={id} value={hooks.preTaskId ?? ''} options={taskOptions} onChange={(v) => setHooks((h) => ({ ...h, preTaskId: v || null }))} />}</Field>
      {hooks.preTaskId && <label className="checklist-item"><input type="checkbox" checked={hooks.preBlocks} onChange={(e) => setHooks((h) => ({ ...h, preBlocks: e.target.checked }))} /><span>{t('network.preBlocks')}</span></label>}
      <Field label={t('network.postTask')}>{(id) => <Select id={id} value={hooks.postTaskId ?? ''} options={taskOptions} onChange={(v) => setHooks((h) => ({ ...h, postTaskId: v || null }))} />}</Field>

      <div className="form-section-title">{t('network.compression.title')}</div>
      <p className="field-hint">{t('network.compression.hint')}</p>
      <Field label={t('network.compression.mode')}>{(id) => <Select id={id} value={comp.mode} options={COMPRESSION.map((v) => ({ value: v, label: t(`network.compression.modes.${v}`) }))} onChange={(mode) => setComp({ mode })} />}</Field>
      {comp.mode !== 'none' && (
        <>
          <Field label={t('network.compression.level')}>{(id) => <Input id={id} type="number" min={1} max={9} value={comp.level} onChange={(e) => setComp({ level: Number(e.target.value) })} />}</Field>
          <Field label={t('network.compression.minSizeKb')}>{(id) => <Input id={id} type="number" min={0} value={Math.round(comp.minSizeBytes / 1024)} onChange={(e) => setComp({ minSizeBytes: Math.max(0, Number(e.target.value) || 0) * 1024 })} />}</Field>
          <Field label={t('network.compression.extensions')} hint={t('network.compression.extensionsHint')}>{(id, d) => <Textarea id={id} aria-describedby={d} rows={2} value={comp.extensions.join('\n')} onChange={(e) => setComp({ extensions: lines(e.target.value) })} />}</Field>
          <Field label={t('network.compression.excludes')} hint={t('network.compression.excludesHint')}>{(id, d) => <Textarea id={id} aria-describedby={d} rows={2} value={comp.excludes.join('\n')} onChange={(e) => setComp({ excludes: lines(e.target.value) })} />}</Field>
          {comp.mode === 'archive' && <Field label={t('network.compression.archivePath')} hint={t('network.compression.archivePathHint')}>{(id, d) => <Input id={id} aria-describedby={d} value={comp.archivePath} placeholder={`E:\\Arquivo\\${f.id || 'pasta'}.7z`} onChange={(e) => setComp({ archivePath: e.target.value })} />}</Field>}
          {view && (
            <div className="toolbar-group">
              <Button size="sm" disabled={saving} onClick={() => void runNow(async () => { await api.network.saveHooks({ ...hooks, folderId: f.id }); const o = await api.network.compressNow(f.id); return t('network.compression.done', { added: o.added, updated: o.updated }); })}>{t('network.compression.now')}</Button>
              {comp.mode === 'archive' && <Button size="sm" disabled={saving} onClick={() => void runNow(async () => t('network.compression.restored', { n: await api.network.restoreArchive(f.id) }))}>{t('network.compression.restore')}</Button>}
            </div>
          )}
          {note && <Callout>{note}</Callout>}
        </>
      )}
      </>}

      <div className="form-section-title">{t('network.folderTabIgnores')}</div>
      <Field label={t('network.ignorePatterns')}>{(id) => <Textarea id={id} rows={4} value={ignores ?? ''} disabled={ignores === null} onChange={(e) => setIgnores(e.target.value)} />}</Field>
    </Modal>
  );
}
