import { Archive, Undo2 } from 'lucide-react';
import type { CompressionMode, CompressionOutcome, FolderHooks, Task } from '../../api/types';
import { Button, Callout, Field, Input, Select, Textarea } from '../../components/ui';
import { useI18n, type MessageKey } from '../../i18n';
import { maybeKey } from '../../lib/format';

export const emptyHooks = (): FolderHooks => ({
  preTaskId: '', preBlocks: false, postTaskId: '',
  compression: { mode: 'none', level: 5, archivePath: '', extensions: [], excludes: [], minSizeBytes: 0 },
});

const MODES: CompressionMode[] = ['none', 'perFile', 'archive'];
const lines = (v: string) => v.split('\n').map((l) => l.trim()).filter(Boolean);

/** Resultado da compactação/restauração em texto (o núcleo devolve código + detalhe). */
export function outcomeText(t: (k: MessageKey, v?: Record<string, string | number>) => string, o: CompressionOutcome, restore = false): string {
  if (!o.ok) return maybeKey(t, `${o.reason ?? 'network.compression.failed'}|${o.detail ?? ''}`);
  return restore ? t(o.kept > 0 ? 'network.restoreKept' : 'network.restoreDone', { n: o.added, kept: o.kept }) : t('network.compressDone', { added: o.added, updated: o.updated });
}

interface Props {
  hooks: FolderHooks;
  tasks: Task[];
  onChange(h: FolderHooks): void;
  /** Ausentes enquanto a pasta não foi salva. */
  onCompress?(): void;
  onRestore?(): void;
  busy: boolean;
  result: { error: boolean; text: string } | null;
}

/** Tarefa antes/depois do sincronismo e compactação da pasta. As tarefas são
 *  as do Agendador: a pasta só as referencia. */
export function FolderHooksSection({ hooks, tasks, onChange, onCompress, onRestore, busy, result }: Props) {
  const { t } = useI18n();
  const c = hooks.compression;
  const setC = (patch: Partial<FolderHooks['compression']>) => onChange({ ...hooks, compression: { ...c, ...patch } });
  const taskOptions = [{ value: '', label: t('network.noTask') }, ...tasks.map((x) => ({ value: x.id, label: x.enabled ? x.name : `${x.name} (${t('network.taskDisabled')})` }))];

  return (
    <>
      <div className="form-section-title">{t('network.hooks')}</div>
      <Field label={t('network.preTask')} hint={t('network.preTaskHint')}>{(id) => <Select id={id} value={hooks.preTaskId} options={taskOptions} onChange={(preTaskId) => onChange({ ...hooks, preTaskId })} />}</Field>
      {hooks.preTaskId && <label className="checklist-item"><input type="checkbox" checked={hooks.preBlocks} onChange={(e) => onChange({ ...hooks, preBlocks: e.target.checked })} /><span>{t('network.preBlocks')}</span></label>}
      <Field label={t('network.postTask')} hint={t('network.postTaskHint')}>{(id) => <Select id={id} value={hooks.postTaskId} options={taskOptions} onChange={(postTaskId) => onChange({ ...hooks, postTaskId })} />}</Field>

      <div className="form-section-title">{t('network.compressionTitle')}</div>
      <Field label={t('network.compressionMode')}>{(id) => <Select id={id} value={c.mode} options={MODES.map((m) => ({ value: m, label: t(`network.compressionModes.${m}`) }))} onChange={(mode) => setC({ mode })} />}</Field>
      {c.mode !== 'none' && (
        <>
          <Callout tone="red">{t('network.compressWarning')}</Callout>
          {c.mode === 'archive' && <Field label={t('network.compressionArchivePath')} hint={t('network.archiveOutsideHint')}>{(id) => <Input id={id} value={c.archivePath} placeholder="E:\Arquivo\pasta.7z" onChange={(e) => setC({ archivePath: e.target.value })} />}</Field>}
          <Field label={t('network.compressionLevel')}>{(id) => <Input id={id} type="number" min={1} max={9} value={c.level} onChange={(e) => setC({ level: Math.min(9, Math.max(1, Number(e.target.value) || 5)) })} />}</Field>
          <Field label={t('network.compressionMinSize')}>{(id) => <Input id={id} type="number" min={0} value={Math.round(c.minSizeBytes / 1024)} onChange={(e) => setC({ minSizeBytes: Math.max(0, Math.round(Number(e.target.value) || 0)) * 1024 })} />}</Field>
          <Field label={t('network.compressionExtensions')}>{(id) => <Textarea id={id} rows={2} defaultValue={c.extensions.join('\n')} onChange={(e) => setC({ extensions: lines(e.target.value) })} />}</Field>
          <Field label={t('network.compressionExcludes')}>{(id) => <Textarea id={id} rows={2} defaultValue={c.excludes.join('\n')} onChange={(e) => setC({ excludes: lines(e.target.value) })} />}</Field>
          <div className="list-item-actions">
            <Button icon={Archive} disabled={busy || !onCompress} title={onCompress ? undefined : t('network.saveFirst')} onClick={onCompress}>{t('network.compressNow')}</Button>
            {c.mode === 'archive' && <Button icon={Undo2} disabled={busy || !onRestore || !c.archivePath} onClick={onRestore}>{t('network.restore')}</Button>}
          </div>
        </>
      )}
      {result && <Callout tone={result.error ? 'red' : undefined}>{result.text}</Callout>}
    </>
  );
}
