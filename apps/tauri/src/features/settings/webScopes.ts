/** Mesma expansão do servidor (`kyrios-web/perms.rs`): `*`, `tela`, `*:ação`. */
export function expandScopes(list: readonly string[], screens: readonly string[], actions: readonly string[]): Set<string> {
  const out = new Set<string>();
  for (const raw of list) {
    const item = raw.trim().toLowerCase();
    const [screen, action] = item.includes(':') ? item.split(':', 2) : [item, undefined];
    const ss = screen === '*' ? screens : screens.filter((s) => s === screen);
    const aa = action === undefined || action === '*' ? actions : actions.filter((a) => a === action);
    for (const s of ss) for (const a of aa) out.add(`${s}:${a}`);
  }
  return out;
}

/** O que gravar a partir da grade: tudo marcado vira `*` (inclui telas futuras
 *  só se o administrador quis "tudo" — por isso a grade cheia não basta). */
export function scopesToSave(all: boolean, checked: Set<string>, screens: readonly string[], actions: readonly string[]): string[] {
  if (all) return ['*'];
  return screens.flatMap((s) => actions.map((a) => `${s}:${a}`)).filter((x) => checked.has(x));
}
