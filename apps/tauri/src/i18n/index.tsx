import { createContext, useCallback, useContext, useMemo, useState, type ReactNode } from 'react';
import { en } from './en';
import { ptBR } from './pt-BR';
import type { Lang, MessageKey, Messages } from './types';

export type { Lang, MessageKey } from './types';

const DICTS: Record<Lang, Messages> = { 'pt-BR': ptBR, en };
const STORAGE_KEY = 'kyrios.lang';

export function translate(lang: Lang, key: MessageKey, vars?: Record<string, string | number>): string {
  const raw = key.split('.').reduce<unknown>((node, part) => (node as Record<string, unknown>)?.[part], DICTS[lang]);
  const text = typeof raw === 'string' ? raw : key;
  return vars ? text.replace(/\{(\w+)\}/g, (_, v) => String(vars[v] ?? `{${v}}`)) : text;
}

function initialLang(): Lang {
  const saved = localStorage.getItem(STORAGE_KEY);
  if (saved === 'pt-BR' || saved === 'en') return saved;
  return navigator.language.toLowerCase().startsWith('pt') ? 'pt-BR' : 'en';
}

interface I18n {
  lang: Lang;
  setLang(lang: Lang): void;
  t(key: MessageKey, vars?: Record<string, string | number>): string;
}

const Ctx = createContext<I18n | null>(null);

export function I18nProvider({ children }: { children: ReactNode }) {
  const [lang, setLangState] = useState<Lang>(initialLang);
  const setLang = useCallback((l: Lang) => {
    localStorage.setItem(STORAGE_KEY, l);
    setLangState(l);
  }, []);
  const t = useCallback((key: MessageKey, vars?: Record<string, string | number>) => translate(lang, key, vars), [lang]);
  const value = useMemo(() => ({ lang, setLang, t }), [lang, setLang, t]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useI18n(): I18n {
  const ctx = useContext(Ctx);
  if (!ctx) throw new Error('useI18n fora do I18nProvider');
  return ctx;
}
