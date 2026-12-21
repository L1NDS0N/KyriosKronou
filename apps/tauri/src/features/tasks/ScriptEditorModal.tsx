import { useEffect, useState, type KeyboardEvent } from 'react';
import { Code2 } from 'lucide-react';
import { api } from '../../api/client';
import type { ScriptType } from '../../api/types';
import { Button, Callout, Modal } from '../../components/ui';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';

const EDITABLE = /\.(ps1|bat|cmd)$/i;

/** Nome do arquivo na pasta de scripts. Script que já mora lá mantém o nome
 *  (salvar regrava o mesmo arquivo); de fora, vira cópia com nome novo. */
export function scriptName(currentPath: string, scriptsDir: string, taskName: string, taskId?: string): string {
  const sep = /[\\/]/;
  const dir = currentPath.split(sep).slice(0, -1).join('/').toLowerCase();
  if (scriptsDir && dir === scriptsDir.split(sep).join('/').toLowerCase()) {
    const file = currentPath.split(sep).pop() ?? '';
    return file.replace(/\.[^.]+$/, '');
  }
  const suffix = (taskId ?? crypto.randomUUID()).replace(/-/g, '').slice(0, 8);
  return `${taskName.trim() || 'script'}_${suffix}`;
}

interface Props {
  scriptPath: string;
  taskName: string;
  taskId?: string;
  onClose(): void;
  /** Caminho do arquivo salvo, para o campo da tarefa. */
  onApply(path: string): void;
}

export function ScriptEditorModal({ scriptPath, taskName, taskId, onClose, onApply }: Props) {
  const { t } = useI18n();
  const [content, setContent] = useState('');
  const [type, setType] = useState<ScriptType>(/\.(bat|cmd)$/i.test(scriptPath) ? 'bat' : 'ps1');
  const [dir, setDir] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [loaded, setLoaded] = useState(!EDITABLE.test(scriptPath.trim()));

  useEffect(() => {
    void api.files.scriptsDir().then(setDir).catch(() => undefined);
    const path = scriptPath.trim();
    if (!EDITABLE.test(path)) return;
    api.files.readScript(path)
      .then((f) => { setContent(f.content); setType(f.scriptType); })
      .catch((e) => setError(errorText(t, e)))
      .finally(() => setLoaded(true));
  }, [scriptPath, t]);

  async function apply() {
    if (!content.trim()) { setError(t('script.empty')); return; }
    setSaving(true);
    setError(null);
    try {
      onApply(await api.files.saveScript(scriptName(scriptPath.trim(), dir, taskName, taskId), type, content));
    } catch (e) {
      setError(errorText(t, e));
    } finally {
      setSaving(false);
    }
  }

  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    // Tab indenta em vez de sair do editor.
    if (e.key === 'Tab' && !e.shiftKey) {
      e.preventDefault();
      const el = e.currentTarget;
      const { selectionStart: a, selectionEnd: b } = el;
      setContent(el.value.slice(0, a) + '  ' + el.value.slice(b));
      requestAnimationFrame(() => { el.selectionStart = el.selectionEnd = a + 2; });
    }
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) { e.preventDefault(); void apply(); }
  };

  const bytes = new TextEncoder().encode(content).length;
  return (
    <Modal
      title={t('script.title')}
      icon={Code2}
      size="wide"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t('common.cancel')}</Button>
          <Button variant="primary" disabled={saving || !loaded} onClick={() => void apply()}>{t('script.apply')}</Button>
        </>
      }
    >
      {error && <Callout tone="red">{error}</Callout>}
      <div className="script-toolbar">
        <div role="group" aria-label={t('script.language')} className="script-types">
          {(['ps1', 'bat'] as const).map((k) => (
            <button key={k} type="button" className="btn" data-size="sm" aria-pressed={type === k} data-variant={type === k ? 'primary' : undefined} onClick={() => setType(k)}>
              {k === 'ps1' ? 'PowerShell' : 'Batch'}
            </button>
          ))}
        </div>
        <Button size="sm" onClick={() => { if (!content || window.confirm(t('script.clearConfirm'))) setContent(''); }}>{t('script.clear')}</Button>
      </div>
      <textarea
        className="input mono script-editor"
        aria-label={t('script.content')}
        spellCheck={false}
        autoCapitalize="off"
        autoComplete="off"
        value={content}
        disabled={!loaded}
        onChange={(e) => setContent(e.target.value)}
        onKeyDown={onKey}
      />
      <div className="script-status">
        <span>{type === 'ps1' ? 'PowerShell' : 'Batch'}</span>
        <span>{t('script.bytes', { n: bytes })}</span>
      </div>
      {dir && <p className="field-hint">{t('script.savedTo', { dir })}</p>}
    </Modal>
  );
}
