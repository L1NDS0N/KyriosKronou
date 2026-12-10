import type { ptBR } from './pt-BR';

/** Mesmo formato do pt-BR, com qualquer texto nas folhas. */
type Shape<T> = { [K in keyof T]: T[K] extends string ? string : Shape<T[K]> };
export type Messages = Shape<typeof ptBR>;

/** 'nav.tasks' | 'tasks.new' | ... — só caminhos que existem. */
type Paths<T, P extends string = ''> = {
  [K in keyof T & string]: T[K] extends string ? `${P}${K}` : Paths<T[K], `${P}${K}.`>;
}[keyof T & string];
export type MessageKey = Paths<Messages>;

export type Lang = 'pt-BR' | 'en';
