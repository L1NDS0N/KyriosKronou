import { useEffect, useState } from 'react';
import { api } from '../../api/client';
import type { CronPreview } from '../../api/types';
import { Field, Input } from '../../components/ui';
import { useI18n } from '../../i18n';
import { describeCron, errorText, formatDateTime } from '../../lib/format';

/** Campo cron com descrição e próximas execuções calculadas pelo Rust
 *  (mesmo parser que o agendador usa — a prévia não pode divergir). */
export function CronField({ value, onChange }: { value: string; onChange(v: string): void }) {
  const { t, lang } = useI18n();
  const [preview, setPreview] = useState<CronPreview | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    const timer = setTimeout(() => {
      api.cron.preview(value, 3).then(
        (p) => alive && (setPreview(p), setError(null)),
        (e) => alive && (setPreview(null), setError(errorText(t, e))),
      );
    }, 200);
    return () => { alive = false; clearTimeout(timer); };
  }, [value, t]);

  const hint = preview && (
    <>
      <strong>{describeCron(t, preview.description)}</strong>
      <br />
      {t('cron.nextRuns')}: <span className="mono">{preview.nextRuns.map((r) => formatDateTime(lang, r)).join(' · ')}</span>
    </>
  );

  return (
    <Field label={t('tasks.cron')} hint={hint} error={value.trim() ? error : null}>
      {(id, describedBy) => (
        <Input id={id} className="input mono" aria-describedby={describedBy} invalid={!!error} value={value} placeholder="0 3 * * *" onChange={(e) => onChange(e.target.value)} />
      )}
    </Field>
  );
}
