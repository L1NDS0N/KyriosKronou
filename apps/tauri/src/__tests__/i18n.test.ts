import { describe, expect, it } from 'vitest';
import { en } from '../i18n/en';
import { ptBR } from '../i18n/pt-BR';
import { translate, type MessageKey } from '../i18n';
import { describeCron } from '../lib/format';

const keys = (o: object, p = ''): string[] =>
  Object.entries(o).flatMap(([k, v]) => (typeof v === 'string' ? [p + k] : keys(v, `${p}${k}.`)));

describe('i18n', () => {
  it('os dois idiomas têm exatamente as mesmas chaves', () => {
    expect(keys(en).sort()).toEqual(keys(ptBR).sort());
  });

  it('nenhum texto vazio', () => {
    for (const dict of [en, ptBR]) {
      for (const k of keys(dict)) expect(translate(dict === en ? 'en' : 'pt-BR', k as never), k).not.toBe('');
    }
  });

  it('interpola variáveis e mantém as que faltam visíveis', () => {
    expect(translate('pt-BR', 'cron.everyNMinutes', { n: 5 })).toBe('A cada 5 minutos');
    expect(translate('en', 'cron.everyNMinutes')).toBe('Every {n} minutes');
  });

  it('o nome do app é sempre grego', () => {
    expect(translate('en', 'app.name')).toBe('Κύριος Χρόνος');
    expect(translate('pt-BR', 'app.name')).toBe('Κύριος Χρόνος');
  });
});

describe('describeCron', () => {
  const t = (k: MessageKey, v?: Record<string, string | number>) => translate('pt-BR', k, v);
  it('dias da semana e hora com zero à esquerda', () => {
    expect(describeCron(t, { kind: 'weeklyAt', hour: 8, minute: 5, days: [1, 5] })).toBe('seg, sex às 08:05');
  });
});
