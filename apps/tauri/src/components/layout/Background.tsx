import { memo } from 'react';

// Estrelas com posição determinística (sementes fixas): mesmo céu toda vez,
// sem o bloco de 20 radial-gradients escritos à mão do style.css antigo.
const STARS = Array.from({ length: 24 }, (_, i) => {
  const x = (i * 37 + 11) % 97;
  const y = (i * 53 + 7) % 93;
  const size = i % 7 === 0 ? 1.5 : 1;
  const alpha = 0.05 + ((i * 13) % 8) / 100;
  return `radial-gradient(${size}px ${size}px at ${x}% ${y}%, rgba(200,200,212,${alpha.toFixed(2)}) 0%, transparent 100%)`;
}).join(',');

export const Background = memo(function Background() {
  return (
    <div className="bg-effects" aria-hidden>
      <div className="bg-moon" />
      <div className="bg-dots" style={{ backgroundImage: STARS }} />
      <div className="bg-grid" />
    </div>
  );
});
