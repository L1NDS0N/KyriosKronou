import { useEffect, useState } from 'react';
import { ListPlus } from 'lucide-react';
import { api } from '../../api/client';
import type { PendingSchedule, ScheduleConflict } from '../../api/types';
import { Button, Callout, Field, Modal, Textarea } from '../../components/ui';
import { useI18n } from '../../i18n';
import { errorText, formatDateTime } from '../../lib/format';
import { parseQuickText, toTaskInput, type QuickError, type QuickLine } from './quickCreate';

/** Colisão é conferida nas primeiras N linhas válidas; uma colagem enorme
 *  não vira centenas de consultas. */
const CONFLICT_CHECK_LIMIT = 50;

interface Checked {
  line: QuickLine;
  /** Erro de texto ou de cron (já traduzido). */
  error: string | null;
  nextRun: string | null;
  conflicts: ScheduleConflict[] | null;
}

export function QuickCreateModal({ onClose, onCreated }: { onClose(): void; onCreated(): void }) {
  const { t, lang } = useI18n();
  const [text, setText] = useState('');
  const [checked, setChecked] = useState<Checked[]>([]);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ created: number; failed: string[] } | null>(null);

  const lineError = (e: QuickError) => (e.key === 'ext' ? t('quick.errors.ext', { ext: e.ext }) : t(`quick.errors.${e.key}`));

  useEffect(() => {
    let alive = true;
    const timer = setTimeout(async () => {
      const lines = parseQuickText(text);
      // O cron passa pelo parser do agendador: o que a prévia aceita é o que roda.
      const out: Checked[] = await Promise.all(lines.map(async (line) => {
        if (line.error) return { line, error: lineError(line.error), nextRun: null, conflicts: null };
        try {
          const p = await api.cron.preview(line.cron, 1);
          return { line, error: null, nextRun: p.nextRuns[0] ?? null, conflicts: null };
        } catch (e) {
          return { line, error: errorText(t, e), nextRun: null, conflicts: null };
        }
      }));
      // As linhas anteriores do lote contam como agendadas: duas linhas
      // iguais (ou `0 2` e `*/30 2`) colidem entre si.
      const pending: PendingSchedule[] = [];
      let n = 0;
      for (const c of out) {
        if (c.error) continue;
        if (n++ < CONFLICT_CHECK_LIMIT) {
          try { c.conflicts = (await api.schedule.conflicts(c.line.cron, undefined, [...pending])).conflicts; } catch { c.conflicts = null; }
        }
        pending.push({ name: c.line.name, cron: c.line.cron });
      }
      if (alive) setChecked(out);
    }, 300);
    return () => { alive = false; clearTimeout(timer); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [text, t]);

  const valid = checked.filter((c) => !c.error);
  const invalid = checked.length - valid.length;

  async function create() {
    setBusy(true);
    const failed: string[] = [];
    let created = 0;
    for (const c of valid) {
      try { await api.tasks.create(toTaskInput(c.line)); created++; } catch (e) { failed.push(`${c.line.name} (${errorText(t, e)})`); }
    }
    setBusy(false);
    setResult({ created, failed });
    if (created) onCreated();
    if (!failed.length) onClose();
  }

  return (
    <Modal
      title={t('quick.title')}
      icon={ListPlus}
      size="wide"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t('common.cancel')}</Button>
          <Button variant="primary" disabled={busy || valid.length === 0} onClick={() => void create()}>{t('quick.create', { n: valid.length })}</Button>
        </>
      }
    >
      {result && result.failed.length > 0 && (
        <Callout tone="red">{t('quick.created', { n: result.created })} {t('quick.createFailed', { names: result.failed.join('; ') })}</Callout>
      )}
      <Field label={t('quick.linesLabel')} hint={t('quick.hint')}>
        {(id, d) => (
          <Textarea id={id} aria-describedby={d} className="input mono" rows={6} value={text} spellCheck={false}
            placeholder={'0 2 * * * | Backup ERP | C:\\Scripts\\backup.ps1 | -Full "D:\\Meus Dumps"\ndaily | Limpeza | C:\\Scripts\\limpa.bat'}
            onChange={(e) => setText(e.target.value)} />
        )}
      </Field>
      {checked.length > 0 && (
        <>
          <p className="cal-summary">
            {t('quick.validCount', { n: valid.length })}{invalid > 0 && ` · ${t('quick.invalidCount', { n: invalid })}`}
          </p>
          <ul className="quick-lines" aria-label={t('quick.title')}>
            {checked.map((c) => <Line key={c.line.lineNum} c={c} lang={lang} />)}
          </ul>
        </>
      )}
    </Modal>
  );
}

function Line({ c, lang }: { c: Checked; lang: Parameters<typeof formatDateTime>[0] }) {
  const { t } = useI18n();
  const { line } = c;
  const conflicts = c.conflicts ?? [];
  return (
    <li className="quick-line" data-invalid={c.error ? true : undefined}>
      <div className="quick-line-main">
        <span className="quick-line-num">{line.lineNum}</span>
        <span className="mono">{line.cron || '—'}</span>
        <strong>{line.name || '—'}</strong>
        <span className="mono">{line.script}</span>
        {line.args.length > 0 && <span className="mono">{line.args.map((a) => (/\s/.test(a) ? `"${a}"` : a)).join(' ')}</span>}
        {c.error && <span className="quick-line-error">{c.error}</span>}
      </div>
      {!c.error && (
        <div className="quick-line-meta" data-warn={conflicts.length > 0 || undefined}>
          {c.nextRun && t('quick.nextRun', { when: formatDateTime(lang, c.nextRun) })}
          {conflicts.length > 0 && ` · ${t('quick.conflictsWith', { who: conflicts.slice(0, 3).map((x) => (x.pending ? `${x.name} (${t('cron.pending')})` : x.name)).join(', ') + (conflicts.length > 3 ? ` +${conflicts.length - 3}` : '') })}`}
          {c.conflicts === null && ` · ${t('quick.notChecked')}`}
        </div>
      )}
    </li>
  );
}
