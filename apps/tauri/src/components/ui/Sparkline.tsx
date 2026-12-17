/** Série no tempo em SVG puro (sem biblioteca de gráfico: o CSP não deixa
 *  nada de fora e o painel tem de funcionar offline). Uma ou duas linhas. */
export function Sparkline({ series, max, label }: { series: { values: number[]; tone?: 'green' | 'amber' | 'cyan' | 'red' }[]; max?: number; label: string }) {
  const W = 300;
  const H = 60;
  const top = max ?? Math.max(1, ...series.flatMap((s) => s.values));
  const points = (values: number[]) => {
    const n = Math.max(values.length - 1, 1);
    return values.map((v, i) => `${((i / n) * W).toFixed(1)},${(H - (Math.min(v, top) / top) * (H - 2) - 1).toFixed(1)}`).join(' ');
  };
  return (
    <svg className="sparkline" viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-label={label}>
      {series.map((s, i) => s.values.length > 1 && <polyline key={i} className="sparkline-line" data-tone={s.tone} points={points(s.values)} />)}
    </svg>
  );
}
