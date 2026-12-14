// Monta o latest.json do updater do Tauri para a GitHub Release.
//
// Uso: node scripts/updater-manifest.mjs <versão> <instalador.exe> <saída.json> [notas]
//
// O .sig ao lado do instalador é o que o `tauri build` gera com
// TAURI_SIGNING_PRIVATE_KEY e createUpdaterArtifacts; sem ele o script falha
// em vez de publicar um feed que o app recusaria (ou, pior, sem assinatura).
// A URL aponta para a tag da própria versão, nunca para "latest": o feed
// precisa descrever exatamente o arquivo que foi assinado.
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { basename } from 'node:path';

const REPO = 'L1NDS0N/KyriosKronou';

export function manifest({ version, installer, signature, notes = '', pubDate = new Date().toISOString() }) {
  if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(version)) throw new Error(`versão inválida: ${version}`);
  if (!signature.trim()) throw new Error('assinatura vazia');
  const file = encodeURIComponent(basename(installer));
  return {
    version,
    notes,
    pub_date: pubDate,
    platforms: {
      'windows-x86_64': {
        signature: signature.trim(),
        url: `https://github.com/${REPO}/releases/download/v${version}/${file}`,
      },
    },
  };
}

if (import.meta.url === `file://${process.argv[1]}` || process.argv[1]?.endsWith('updater-manifest.mjs')) {
  const [version, installer, out, notes = ''] = process.argv.slice(2);
  if (!version || !installer || !out) {
    console.error('uso: node scripts/updater-manifest.mjs <versão> <instalador.exe> <saída.json> [notas]');
    process.exit(2);
  }
  const sig = `${installer}.sig`;
  if (!existsSync(sig)) {
    console.error(`assinatura ausente: ${sig} (build sem TAURI_SIGNING_PRIVATE_KEY?)`);
    process.exit(1);
  }
  writeFileSync(out, JSON.stringify(manifest({ version, installer, signature: readFileSync(sig, 'utf8'), notes }), null, 2));
  console.log(`latest.json → ${out}`);
}
