import type { DateSource, RetentionPolicy } from '../../api/types';
import { Field, Input, Select, Toggle } from '../../components/ui';
import { useI18n, type MessageKey } from '../../i18n';

/** Perfil novo começa conservador: só idade, e sempre 3 cópias de reserva. */
export const NEW_POLICY: RetentionPolicy = {
  enabled: true, dateSource: 'metadata', datePattern: '', extensions: null,
  byAge: true, keepDays: 30, byCount: false, keepCount: 10, bySize: false, freeGb: 0,
  byWeekly: false, weeklyKeepWeeks: 8, byBiweekly: false, biweeklyKeepPeriods: 12, byMonthly: false, monthlyKeepMonths: 12, minKeep: 3,
};

/** `[]` quer dizer "todos os formatos" no backend; campo em branco com o
 *  interruptor desligado volta ao padrão (null), nunca a `[]` sem querer. */
export function withExtensions(policy: RetentionPolicy, extText: string): RetentionPolicy {
  if (policy.extensions !== null && policy.extensions.length === 0) return policy;
  const list = extText.split(/[,\s;]+/).map((e) => e.trim()).filter(Boolean);
  return { ...policy, extensions: list.length ? list : null };
}

type NumKey = 'keepDays' | 'keepCount' | 'freeGb' | 'weeklyKeepWeeks' | 'biweeklyKeepPeriods' | 'monthlyKeepMonths';
type FlagKey = 'byAge' | 'byCount' | 'bySize' | 'byWeekly' | 'byBiweekly' | 'byMonthly';
const RULES: [FlagKey, NumKey][] = [
  ['byAge', 'keepDays'], ['byCount', 'keepCount'], ['bySize', 'freeGb'],
  ['byWeekly', 'weeklyKeepWeeks'], ['byBiweekly', 'biweeklyKeepPeriods'], ['byMonthly', 'monthlyKeepMonths'],
];

/** Campos da política de retenção, iguais na tela de Retenção e na
 *  limpeza do destino do Sincronismo. Desligada, só o interruptor aparece. */
export function PolicyFields({ policy, extText, onChange, onExtText, enabledLabel = 'retention.policyEnabled', enabledHint = 'retention.policyEnabledHint' }: {
  policy: RetentionPolicy;
  extText: string;
  onChange<K extends keyof RetentionPolicy>(k: K, v: RetentionPolicy[K]): void;
  onExtText(v: string): void;
  enabledLabel?: MessageKey;
  enabledHint?: MessageKey;
}) {
  const { t } = useI18n();
  const allFormats = policy.extensions !== null && policy.extensions.length === 0;
  const sourceOptions = (['metadata', 'names'] as const).map((v) => ({ value: v, label: t(`retention.dateSources.${v}`) }));
  return (
    <>
      <Field label={t(enabledLabel)} hint={t(enabledHint)}>
        {() => <Toggle label={t(enabledLabel)} checked={policy.enabled} onChange={(v) => onChange('enabled', v)} />}
      </Field>
      {policy.enabled && (
        <>
          <div className="form-row">
            <Field label={t('retention.dateSource')}>{(id) => <Select id={id} value={policy.dateSource} options={sourceOptions} onChange={(v: DateSource) => onChange('dateSource', v)} />}</Field>
            <Field label={t('retention.minKeep')} hint={t('retention.minKeepHint')}>
              {(id, d) => <Input id={id} aria-describedby={d} type="number" min={0} value={policy.minKeep} onChange={(e) => onChange('minKeep', Number(e.target.value))} />}
            </Field>
          </div>
          {policy.dateSource === 'names' && (
            <Field label={t('retention.datePattern')} hint={t('retention.datePatternHint')}>
              {(id, d) => <Input id={id} aria-describedby={d} className="input mono" value={policy.datePattern} onChange={(e) => onChange('datePattern', e.target.value)} />}
            </Field>
          )}
          <Field label={t('retention.allFormats')}>
            {() => <Toggle label={t('retention.allFormats')} checked={allFormats} onChange={(v) => onChange('extensions', v ? [] : null)} />}
          </Field>
          {!allFormats && (
            <Field label={t('retention.extensions')} hint={t('retention.extensionsHint')}>
              {(id, d) => <Input id={id} aria-describedby={d} className="input mono" placeholder=".7z, .zip" value={extText} onChange={(e) => onExtText(e.target.value)} />}
            </Field>
          )}
          {RULES.map(([flag, num]) => (
            <div className="form-row" key={flag}>
              <Field label={t(`retention.${flag}`)}>{() => <Toggle label={t(`retention.${flag}`)} checked={policy[flag]} onChange={(v) => onChange(flag, v)} />}</Field>
              {policy[flag] && (
                <Field label={t(`retention.${num}`)}>
                  {(id) => <Input id={id} type="number" min={num === 'freeGb' ? 0 : 1} step={num === 'freeGb' ? 0.5 : 1} value={policy[num]} onChange={(e) => onChange(num, Number(e.target.value))} />}
                </Field>
              )}
            </div>
          ))}
        </>
      )}
    </>
  );
}
