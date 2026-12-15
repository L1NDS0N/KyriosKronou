import { useEffect, useId, useRef, useState, type KeyboardEvent } from 'react';
import { File, Folder, FolderOpen } from 'lucide-react';
import { api, isWeb } from '../../api/client';
import type { FileFilter, PathKind, PathSuggestion, PathValidation, SuggestResult } from '../../api/types';
import { useI18n } from '../../i18n';
import { maybeKey } from '../../lib/format';

const DEBOUNCE_MS = 120;

interface Props {
  id?: string;
  value: string;
  onChange(v: string): void;
  /** O que o campo pede: arquivo, pasta ou tanto faz. */
  kind?: PathKind;
  /** Só estes tipos de arquivo nas sugestões e na validação (`.ps1`). */
  extensions?: string[];
  /** Filtro do diálogo "Procurar" para arquivos. */
  filter?: FileFilter;
  placeholder?: string;
  'aria-describedby'?: string;
  /** Sem botão "Procurar" (caminho remoto, por exemplo). */
  noBrowse?: boolean;
  /** `false` para caminho que o próprio app cria (pasta de backup, log):
   *  "não existe" ali não é erro. */
  mustExist?: boolean;
}

/** Campo de caminho. Na web é texto simples: o diálogo nativo abriria na
 *  máquina do servidor, e autocompletar/validar listariam as pastas do
 *  servidor para qualquer conta com escrita (o caminho é conferido de novo
 *  ao salvar e ao executar). */
export function PathInput(props: Props) {
  return isWeb ? <PlainPathInput {...props} /> : <DiskPathInput {...props} />;
}

function PlainPathInput({ id, value, onChange, placeholder, ...rest }: Props) {
  return (
    <div className="path-input">
      <input id={id} className="input mono" value={value} placeholder={placeholder} autoComplete="off" spellCheck={false}
        aria-describedby={rest['aria-describedby']} onChange={(e) => onChange(e.target.value)} />
    </div>
  );
}

/** Na janela: completa pelo disco de verdade enquanto se digita, avisa
 *  quando o caminho não existe e abre o seletor nativo. Digitar o caminho
 *  inteiro à mão era a parte mais lenta e mais sujeita a erro de criar uma
 *  tarefa — e o erro só aparecia depois, como execução falha. */
function DiskPathInput({ id, value, onChange, kind = 'any', extensions, filter = 'any', placeholder, noBrowse, mustExist = true, ...rest }: Props) {
  const { t } = useI18n();
  const listId = useId();
  const [open, setOpen] = useState(false);
  const [result, setResult] = useState<SuggestResult | null>(null);
  const [index, setIndex] = useState(-1);
  const [check, setCheck] = useState<PathValidation | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const blurTimer = useRef<number | undefined>(undefined);
  const seq = useRef(0);
  const opts = { kind, extensions };

  useEffect(() => () => { window.clearTimeout(timer.current); window.clearTimeout(blurTimer.current); }, []);

  async function query(text: string) {
    const mine = ++seq.current;
    try {
      const r = await api.files.suggest(text, opts);
      // Resposta velha (o usuário já digitou mais) não sobrescreve a nova.
      if (mine === seq.current) { setResult(r); setIndex(-1); }
    } catch { /* sem sugestão: o campo continua funcionando */ }
  }

  async function validate(text: string) {
    if (!text.trim()) { setCheck(null); return; }
    try { setCheck(await api.files.validate(text, opts)); } catch { setCheck(null); }
  }

  // Valida o valor inicial (edição de um perfil existente).
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => { if (value) void validate(value); }, []);

  function change(v: string, keepOpen = true) {
    onChange(v);
    // Meio digitado não está "errado": tira o veredito até sair do campo.
    setCheck(null);
    window.clearTimeout(timer.current);
    if (keepOpen) {
      setOpen(true);
      timer.current = window.setTimeout(() => void query(v), DEBOUNCE_MS);
    }
  }

  function choose(s: PathSuggestion) {
    if (s.directory) {
      change(s.full);
    } else {
      // Arquivo escolhido é resposta final.
      change(s.full, false);
      setOpen(false);
      void validate(s.full);
    }
  }

  async function browse() {
    try {
      const picked = kind === 'directory'
        ? await api.files.browseFolder(t('path.browseFolder'), value || undefined)
        : await api.files.browseFile(filter, t('path.browseFile'), value || undefined);
      if (picked) { change(picked, false); setOpen(false); void validate(picked); }
    } catch { /* cancelado ou indisponível */ }
  }

  const items = result?.suggestions ?? [];
  const onKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (!open) return;
    if (e.key === 'ArrowDown' && items.length) { e.preventDefault(); setIndex((i) => (i + 1) % items.length); }
    else if (e.key === 'ArrowUp' && items.length) { e.preventDefault(); setIndex((i) => (i - 1 + items.length) % items.length); }
    else if ((e.key === 'Enter' || e.key === 'Tab') && index >= 0 && items[index]) { e.preventDefault(); choose(items[index]); }
    else if (e.key === 'Escape') { e.stopPropagation(); setOpen(false); }
  };

  const bad = check && check.messageKey && !check.valid && (mustExist || check.exists);
  return (
    <div className="path-input">
      <div className="path-input-row">
        <input
          id={id}
          className="input mono"
          value={value}
          placeholder={placeholder}
          autoComplete="off"
          spellCheck={false}
          role="combobox"
          aria-expanded={open}
          aria-controls={listId}
          aria-autocomplete="list"
          aria-invalid={bad || undefined}
          aria-describedby={rest['aria-describedby']}
          aria-activedescendant={open && index >= 0 ? `${listId}-${index}` : undefined}
          onChange={(e) => change(e.target.value)}
          // Clique, não foco: o modal foca o primeiro campo ao abrir e a lista
          // cobria o formulário antes de a pessoa tocar em algo.
          onClick={() => { if (!open) { setOpen(true); void query(value); } }}
          onKeyDown={onKey}
          onBlur={() => { blurTimer.current = window.setTimeout(() => { setOpen(false); void validate(value); }, 150); }}
        />
        {!noBrowse && (
          <button type="button" className="btn" data-size="sm" onClick={() => void browse()} title={kind === 'directory' ? t('path.browseFolder') : t('path.browseFile')}>
            <FolderOpen aria-hidden />{t('path.browse')}
          </button>
        )}
      </div>
      {open && result && (
        <ul id={listId} className="path-ac-list" role="listbox" aria-label={t('path.suggestions')}>
          {items.length === 0 && <li className="path-ac-empty">{maybeKey(t, result.error ?? 'path.nothingFound')}</li>}
          {items.map((s, i) => (
            <li
              key={s.full}
              id={`${listId}-${i}`}
              role="option"
              aria-selected={i === index}
              className="path-ac-item"
              // mousedown, não click: o blur do campo fecharia a lista antes.
              onMouseDown={(e) => { e.preventDefault(); choose(s); }}
            >
              {s.directory ? <Folder aria-hidden /> : <File aria-hidden />}
              <span className="path-ac-name">{s.name}</span>
              {s.hint && <span className="path-ac-hint">{s.hint}</span>}
            </li>
          ))}
          {result.truncated && <li className="path-ac-empty">{t('path.truncated')}</li>}
        </ul>
      )}
      {bad && <div className="path-status" role="status">{maybeKey(t, check.messageKey)}</div>}
    </div>
  );
}
