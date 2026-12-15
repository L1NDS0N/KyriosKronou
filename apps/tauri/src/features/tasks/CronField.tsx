import { useEffect, useState } from 'react';
import { CircleCheck, TriangleAlert } from 'lucide-react';
import { api } from '../../api/client';
import type { CronPreview, ScheduleAdvice, ScheduleExclude } from '../../api/types';
import { Button, Field, Input } from '../../components/ui';
import { useI18n } from '../../i18n';
import { describeCron, errorText, formatDateTime } from '../../lib/format';

/** Quantas colisões listar; a contagem total aparece no título. */
const CONFLICTS_SHOWN = 6;

/** Campo cron com descrição e próximas execuções calculadas pelo Rust
 *  (mesmo parser que o agendador usa — a prévia não pode divergir), e o aviso
 *  do que mais dispara no mesmo minuto. `exclude` é o item em edição, que não
 *  colide consigo mesmo. */
export function CronField({ value, onChange, exclude }: { value: string; onChange(v: string): void; exclude?: ScheduleExclude }) {
  const { t, lang } = useI18n();
  const [preview, setPreview] = useState<CronPreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [advice, setAdvice] = useState<ScheduleAdvice | null>(null);
  const excludeKey = exclude ? `${exclude.kind}:${exclude.id}` : '';

  useEffect(() => {
    let alive = true;
    const timer = setTimeout(() => {
      api.cron.preview(value, 3).then(
        (p) => alive && (setPreview(p), setError(null)),
        (e) => alive && (setPreview(null), setError(errorText(t, e)), setAdvice(null)),
      );
    }, 200);
    return () => { alive = false; clearTimeout(timer); };
  }, [value, t]);

  // Mais lento que a prévia: cada consulta percorre uma semana de disparos
  // de todos os itens agendados.
  useEffect(() => {
    if (!preview) return;
    let alive = true;
    const timer = setTimeout(() => {
      api.schedule.conflicts(value, exclude).then((a) => alive && setAdvice(a), () => alive && setAdvice(null));
    }, 350);
    return () => { alive = false; clearTimeout(timer); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [preview, value, excludeKey]);

  const hint = preview && (
    <>
      <strong>{describeCron(t, preview.description)}</strong>
      <br />
      {t('cron.nextRuns')}: <span className="mono">{preview.nextRuns.map((r) => formatDateTime(lang, r)).join(' · ')}</span>
    </>
  );

  return (
    <>
      <Field label={t('tasks.cron')} hint={hint} error={value.trim() ? error : null}>
        {(id, describedBy) => (
          <Input id={id} className="input mono" aria-describedby={describedBy} invalid={!!error} value={value} placeholder="0 3 * * *" onChange={(e) => onChange(e.target.value)} />
        )}
      </Field>
      {preview && advice && <Conflicts advice={advice} onApply={onChange} />}
    </>
  );
}

function Conflicts({ advice, onApply }: { advice: ScheduleAdvice; onApply(expression: string): void }) {
  const { t, lang } = useI18n();
  if (advice.conflicts.length === 0) {
    if (advice.totalScheduled === 0) return null;
    return <div className="cron-conflicts" data-ok role="status"><CircleCheck aria-hidden /> {t('cron.conflictFree')}</div>;
  }
  const s = advice.suggestion;
  return (
    <div className="cron-conflicts" role="status">
      <div className="cron-conflicts-head">
        <TriangleAlert aria-hidden />
        <span>{advice.totalConflicts === 1 ? t('cron.conflictsOne') : t('cron.conflictsMany', { n: advice.totalConflicts })}</span>
        {s && (
          <Button size="sm" title={t('cron.suggestHint', { n: s.movedBy })} onClick={() => onApply(s.expression)}>
            {t('cron.suggest', { expression: s.expression })}
          </Button>
        )}
      </div>
      <ul>
        {advice.conflicts.slice(0, CONFLICTS_SHOWN).map((c, i) => (
          <li key={i}>
            {t(`calendar.kinds.${c.kind}`)}: <strong>{c.name}</strong>{c.pending && ` (${t('cron.pending')})`} · <span className="mono">{c.cron}</span>
            {' · '}{t('cron.firstAt', { when: formatDateTime(lang, c.at) })} · {t('cron.sharedTimes', { n: c.sharedCount })}
          </li>
        ))}
      </ul>
    </div>
  );
}
