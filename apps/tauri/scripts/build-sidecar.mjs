// Compila o kyrios-chronos-service e o coloca onde o Tauri espera um sidecar
// (src-tauri/binaries/<nome>-<target-triple>[.exe]). O bundle copia para o
// lado do app, sem o sufixo — é lá que src-tauri/src/service.rs o procura.
//
//   node scripts/build-sidecar.mjs            debug
//   node scripts/build-sidecar.mjs --release  release (usado pelo `tauri build`)
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const release = process.argv.includes('--release');
const triple = execFileSync('rustc', ['-vV'], { encoding: 'utf8' }).match(/^host: (.+)$/m)[1];
const ext = process.platform === 'win32' ? '.exe' : '';
const name = 'kyrios-chronos-service';

execFileSync('cargo', ['build', '-p', 'kyrios-service', '--bin', name, ...(release ? ['--release'] : [])], { cwd: root, stdio: 'inherit' });
const out = join(root, 'src-tauri', 'binaries');
mkdirSync(out, { recursive: true });
copyFileSync(join(root, 'target', release ? 'release' : 'debug', name + ext), join(out, `${name}-${triple}${ext}`));
console.log(`sidecar: ${name}-${triple}${ext}`);
