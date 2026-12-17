// tests/test-syncthing-compression.js
//
// Compactador das pastas da rede (src/main/syncthing/folderCompressor.js).
//
// Dois bugs de perda de dados vieram daqui, os dois medidos:
//
//  1. Modo container: a 2a passada tirava (`7z d`) do container toda entrada
//     que nao estava no disco. Mas quem apaga o original depois de arquivar e
//     o proprio compactador, entao a 2a passada esvaziava o container. Contra o
//     7-Zip real: 1a passada added: 2, 2a passada removed: 2, container vazio.
//  2. Filtro de extensoes: pastas tambem passavam por ele (pasta nao tem
//     extensao), e com extensoes configuradas nenhuma subpasta era percorrida.
//
// Cada comportamento roda duas vezes quando faz sentido: contra um 7z de
// mentira que guarda o container em memoria (roda sempre) e contra o 7-Zip de
// verdade, que pula limpo quando a maquina nao tem o binario.

const { expect } = require('chai');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFileSync } = require('child_process');

const compressor = require('../src/main/syncthing/folderCompressor');
const { FolderCompressor } = compressor;

function temp() {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'kyrios-comp-'));
}

// O mtime e fixado a cada escrita, com um segundo de diferenca entre elas. A
// regra de atualizacao do container decide por mtime, e deixar isso a cargo do
// relogio tornava o teste instavel: duas escritas no mesmo tick pareciam o
// mesmo arquivo.
let mtimeSeq = 1700000000000;
function arquivo(dir, rel, conteudo, mtimeMs) {
  const full = path.join(dir, rel);
  fs.mkdirSync(path.dirname(full), { recursive: true });
  fs.writeFileSync(full, conteudo);
  const quando = mtimeMs === undefined ? (mtimeSeq += 1000) : mtimeMs;
  fs.utimesSync(full, new Date(quando), new Date(quando));
  return full;
}

function limpar(...dirs) {
  for (const d of dirs) fs.rmSync(d, { recursive: true, force: true });
}

// 7z de mentira com um container de verdade em memoria: `a`/`u` leem o
// arquivo do disco (relativo ao cwd, como o compactador chama) e guardam o
// conteudo sob o nome relativo; `d` remove; `l -ba` lista; `x` extrai. Escreve
// um arquivo no caminho do container para o compactador ver que ele existe -
// sem isso o teste pararia na protecao que confere o container antes de
// apagar o original.
function seteZipFalso() {
  const estado = { entradas: new Map(), chamadas: [] };
  const run = async (args, cwd) => {
    estado.chamadas.push(args);
    const verbo = args[0];
    if (verbo === 'a' || verbo === 'u') {
      const alvo = args[args.length - 2];
      for (const origem of args.slice(args.indexOf(alvo) + 1)) {
        const nome = origem.split(path.sep).join('/');
        estado.entradas.set(nome, fs.readFileSync(path.resolve(cwd || '.', origem)));
      }
      fs.writeFileSync(alvo, `container com ${estado.entradas.size}`);
    } else if (verbo === 'd') {
      for (const nome of args.slice(2)) estado.entradas.delete(nome);
    } else if (verbo === 'l') {
      const linhas = [...estado.entradas.keys()].map((n) => `2026-01-01 00:00:00 ....A 1 1  ${n}`);
      return { stdout: linhas.join('\n'), stderr: '' };
    } else if (verbo === 'x') {
      const destino = args.find((a) => a.startsWith('-o')).slice(2);
      for (const [nome, dado] of estado.entradas) {
        const full = path.join(destino, nome);
        fs.mkdirSync(path.dirname(full), { recursive: true });
        fs.writeFileSync(full, dado);
      }
    }
    return { stdout: '', stderr: '' };
  };
  run.estado = estado;
  return run;
}

function comFalso() {
  const c = new FolderCompressor({ sevenZip: '/falso/7z' });
  c.sevenRun = seteZipFalso();
  return c;
}

// O find7z de producao so procura nos caminhos do Windows; no Linux de CI o
// 7-Zip vem do apt (p7zip-full) e esta no PATH.
function acharSeteZipReal() {
  const doApp = compressor.find7z();
  if (doApp) return doApp;
  for (const nome of ['7z', '7zz', '7za']) {
    for (const dir of String(process.env.PATH || '').split(path.delimiter)) {
      const full = path.join(dir, nome);
      try { fs.accessSync(full, fs.constants.X_OK); return full; } catch (e) { /* segue */ }
    }
  }
  return null;
}

function listarReal(exe, archive) {
  return execFileSync(exe, ['l', '-ba', archive], { encoding: 'utf8', windowsHide: true })
    .split(/\r?\n/).map((l) => l.trim()).filter(Boolean)
    .map((l) => l.split(/\s+/).slice(5).join(' ').split('\\').join('/'))
    .sort();
}

describe('Compactacao: politica', () => {
  it('padrao e nao compactado, nivel 5', () => {
    const p = compressor.normalize({});
    expect(p.mode).to.equal('none');
    expect(p.level).to.equal(5);
  });

  it('reconhece os tres modos e descarta os desconhecidos', () => {
    expect(compressor.normalize({ mode: 'perFile' }).mode).to.equal('perFile');
    expect(compressor.normalize({ mode: 'archive' }).mode).to.equal('archive');
    expect(compressor.normalize({ mode: 'inventado' }).mode).to.equal('none');
  });

  it('mantem o nivel entre 1 e 9 e cai no padrao fora da faixa', () => {
    expect(compressor.normalize({ level: 9 }).level).to.equal(9);
    expect(compressor.normalize({ level: 0 }).level).to.equal(5);
    expect(compressor.normalize({ level: 42 }).level).to.equal(5);
  });

  it('nao pede caminho de container no modo por arquivo', () => {
    expect(compressor.validate({ mode: 'perFile' }, 'C:\\dados').ok).to.equal(true);
  });

  it('exige caminho absoluto de container no modo container', () => {
    expect(compressor.validate({ mode: 'archive' }, 'C:\\dados').reason).to.equal('sync.compression.archivePathRequired');
    expect(compressor.validate({ mode: 'archive', archivePath: 'sub\\tudo.7z' }, 'C:\\dados').reason)
      .to.equal('sync.compression.archivePathNotAbsolute');
  });

  it('recusa o container dentro da propria pasta sincronizada', () => {
    // Ciclo de auto-copia: o container sincronizaria e seria arquivado nele mesmo.
    const dentro = path.join(os.tmpdir(), 'dados', 'tudo.7z');
    const sub = path.join(os.tmpdir(), 'dados', 'sub', 'tudo.7z');
    const pasta = path.join(os.tmpdir(), 'dados');
    expect(compressor.validate({ mode: 'archive', archivePath: dentro }, pasta).reason).to.equal('sync.compression.archiveInsideFolder');
    expect(compressor.validate({ mode: 'archive', archivePath: sub }, pasta).ok).to.equal(false);
    expect(compressor.validate({ mode: 'archive', archivePath: path.join(os.tmpdir(), 'fora', 'tudo.7z') }, pasta).ok).to.equal(true);
  });

  it('nao confunde a propria pasta com uma pasta dentro dela', () => {
    const base = path.join(os.tmpdir(), 'dados');
    expect(compressor.isWithin(base, base)).to.equal(false);
    expect(compressor.isWithin(path.join(base, 'sub'), base)).to.equal(true);
    expect(compressor.isWithin(path.join(os.tmpdir(), 'outro'), base)).to.equal(false);
  });
});

describe('Compactacao: selecao de arquivos', () => {
  it('respeita a lista de extensoes', () => {
    const p = compressor.normalize({ extensions: ['.sql'] });
    expect(compressor.matches('dump.sql', p)).to.equal(true);
    expect(compressor.matches('dump.bak', p)).to.equal(false);
  });

  it('sem lista de extensoes, aceita tudo', () => {
    expect(compressor.matches('qqq.bin', compressor.normalize({}))).to.equal(true);
  });

  it('exclui por segmento inteiro e por caminho relativo', () => {
    const p = compressor.normalize({ excludes: ['temp', 'node_modules', 'a/b'] });
    expect(compressor.matches('temp/a.txt', p)).to.equal(false);
    expect(compressor.matches('x/node_modules/b.txt', p)).to.equal(false);
    expect(compressor.matches('a/b/c.txt', p)).to.equal(false);
    expect(compressor.matches('a/bc/c.txt', p)).to.equal(true);
    expect(compressor.matches('x/b.txt', p)).to.equal(true);
  });

  it('nunca seleciona o proprio manifesto', () => {
    expect(compressor.matches('tudo.7z.kyrios-manifest.json', compressor.normalize({ mode: 'archive' }))).to.equal(false);
  });

  it('ignora arquivo abaixo do tamanho minimo', () => {
    const dir = temp();
    try {
      arquivo(dir, 'pequeno.txt', 'x');
      arquivo(dir, 'grande.txt', 'x'.repeat(2048));
      const p = compressor.normalize({ minSizeBytes: 1024 });
      expect(compressor.walk(dir, p).map((f) => f.rel)).to.deep.equal(['grande.txt']);
    } finally { limpar(dir); }
  });

  it('percorre a pasta inteira em notacao posix, que e o que o 7z usa', () => {
    const dir = temp();
    try {
      arquivo(dir, path.join('sub', 'profundo', 'a.txt'), 'a');
      expect(compressor.walk(dir, compressor.normalize({})).map((f) => f.rel)).to.deep.equal(['sub/profundo/a.txt']);
    } finally { limpar(dir); }
  });

  // Bug 2: a pasta "sub" nao tem extensao, entao o filtro a descartava e
  // nada abaixo dela era visto.
  it('com filtro de extensoes, ainda percorre as subpastas', () => {
    const dir = temp();
    try {
      arquivo(dir, path.join('sub', 'fundo', 'a.log'), 'a');
      arquivo(dir, path.join('sub', 'b.bin'), 'b');
      arquivo(dir, 'c.log', 'c');
      const p = compressor.normalize({ extensions: ['.log'] });
      expect(compressor.walk(dir, p).map((f) => f.rel)).to.deep.equal(['c.log', 'sub/fundo/a.log']);
    } finally { limpar(dir); }
  });

  it('pasta excluida nao e percorrida, mesmo com filtro de extensoes', () => {
    const dir = temp();
    try {
      arquivo(dir, path.join('node_modules', 'x', 'a.log'), 'a');
      arquivo(dir, path.join('logs', 'temp', 'b.log'), 'b');
      arquivo(dir, path.join('logs', 'c.log'), 'c');
      const p = compressor.normalize({ extensions: ['.log'], excludes: ['node_modules', 'logs/temp'] });
      expect(compressor.walk(dir, p).map((f) => f.rel)).to.deep.equal(['logs/c.log']);
    } finally { limpar(dir); }
  });
});

describe('Compactacao: um arquivo por vez', () => {
  it('compacta, apaga o original e nao repete arquivo ja compactado', async () => {
    const dir = temp();
    try {
      arquivo(dir, 'a.txt', 'conteudo de a');
      const c = comFalso();

      const r1 = await c.compressFolder(dir, { mode: 'perFile' });
      expect(r1.ok).to.equal(true);
      expect(r1.added).to.equal(1);
      expect(fs.existsSync(path.join(dir, 'a.txt')), 'o original sai depois do container pronto').to.equal(false);
      expect(fs.existsSync(path.join(dir, 'a.txt.7z'))).to.equal(true);

      const r2 = await c.compressFolder(dir, { mode: 'perFile' });
      expect(r2.added).to.equal(0);
      expect(c.sevenRun.estado.chamadas).to.have.length(1);
    } finally { limpar(dir); }
  });

  it('com filtro de extensoes, compacta tambem dentro das subpastas', async () => {
    const dir = temp();
    try {
      arquivo(dir, path.join('sub', 'a.log'), 'a');
      arquivo(dir, path.join('sub', 'b.bin'), 'b');
      const c = comFalso();
      const r = await c.compressFolder(dir, { mode: 'perFile', extensions: ['.log'] });
      expect(r.added).to.equal(1);
      expect(fs.existsSync(path.join(dir, 'sub', 'a.log.7z'))).to.equal(true);
      expect(fs.existsSync(path.join(dir, 'sub', 'b.bin')), 'fora do filtro fica intocado').to.equal(true);
    } finally { limpar(dir); }
  });

  it('nao apaga o original quando o compressor falha', async () => {
    const dir = temp();
    try {
      arquivo(dir, 'a.txt', 'conteudo');
      const c = new FolderCompressor({ sevenZip: '/falso/7z' });
      c.sevenRun = async () => { throw new Error('disco cheio'); };
      const r = await c.compressFolder(dir, { mode: 'perFile' });
      expect(r.ok).to.equal(false);
      expect(r.detail).to.equal('disco cheio');
      expect(r.file).to.equal('a.txt');
      expect(fs.existsSync(path.join(dir, 'a.txt'))).to.equal(true);
    } finally { limpar(dir); }
  });

  it('nao apaga o original quando o 7z sai com 0 sem criar o container', async () => {
    const dir = temp();
    try {
      arquivo(dir, 'a.txt', 'conteudo');
      const c = new FolderCompressor({ sevenZip: '/falso/7z' });
      c.sevenRun = async () => ({ stdout: '', stderr: '' });
      const r = await c.compressFolder(dir, { mode: 'perFile' });
      expect(r.ok).to.equal(false);
      expect(r.detail).to.contain('container');
      expect(fs.existsSync(path.join(dir, 'a.txt'))).to.equal(true);
    } finally { limpar(dir); }
  });

  it('recusa a pasta que nao existe', async () => {
    const c = comFalso();
    const r = await c.compressFolder(path.join(os.tmpdir(), 'kyrios-nao-existe-' + process.pid), { mode: 'perFile' });
    expect(r.ok).to.equal(false);
    expect(r.reason).to.equal('sync.compression.folderMissing');
  });

  it('avisa quando o 7-Zip nao esta na maquina, em vez de fingir que compactou', async () => {
    const dir = temp();
    try {
      arquivo(dir, 'a.txt', 'conteudo');
      const c = new FolderCompressor({ sevenZip: null, config: { getSetting: () => '' } });
      const r = await c.compressFolder(dir, { mode: 'perFile' });
      expect(r.reason).to.equal('sync.compression.sevenZipMissing');
      expect(fs.existsSync(path.join(dir, 'a.txt'))).to.equal(true);
    } finally { limpar(dir); }
  });
});

describe('Compactacao: container unico (7z de mentira)', () => {
  let dir;
  let fora;
  let archive;
  beforeEach(() => { dir = temp(); fora = temp(); archive = path.join(fora, 'tudo.7z'); });
  afterEach(() => limpar(dir, fora));

  // Bug 1. Antes: 2a passada { removed: 2 } e o container vazio.
  it('1a, 2a e 3a passada: o container so cresce, nunca esvazia', async () => {
    const c = comFalso();
    const politica = { mode: 'archive', archivePath: archive };
    arquivo(dir, 'a.txt', 'A');
    arquivo(dir, path.join('sub', 'b.txt'), 'B');

    const r1 = await c.compressFolder(dir, politica);
    expect(r1).to.include({ ok: true, added: 2, updated: 0 });
    expect(compressor.walk(dir, compressor.normalize(politica)), 'originais saem depois de arquivados').to.have.length(0);

    const r2 = await c.compressFolder(dir, politica);
    expect(r2).to.include({ ok: true, added: 0, updated: 0 });
    expect([...c.sevenRun.estado.entradas.keys()].sort()).to.deep.equal(['a.txt', 'sub/b.txt']);

    arquivo(dir, 'c.txt', 'C');
    const r3 = await c.compressFolder(dir, politica);
    expect(r3).to.include({ ok: true, added: 1, updated: 0 });
    expect([...c.sevenRun.estado.entradas.keys()].sort()).to.deep.equal(['a.txt', 'c.txt', 'sub/b.txt']);
    expect(c.sevenRun.estado.chamadas.some((ch) => ch[0] === 'd'), 'nenhum `d` em passada nenhuma').to.equal(false);
  });

  it('arquivo alterado na origem atualiza a entrada com `u`', async () => {
    const c = comFalso();
    const politica = { mode: 'archive', archivePath: archive };
    arquivo(dir, 'b.txt', 'B');
    await c.compressFolder(dir, politica);

    arquivo(dir, 'b.txt', 'B alterado');
    const r = await c.compressFolder(dir, politica);
    expect(r).to.include({ updated: 1, added: 0 });
    expect(c.sevenRun.estado.chamadas.at(-1)[0]).to.equal('u');
    expect(c.sevenRun.estado.entradas.get('b.txt').toString()).to.equal('B alterado');
    expect(fs.existsSync(path.join(dir, 'b.txt'))).to.equal(false);
  });

  it('manifesto antigo com entrada ausente do disco nao gera remocao', async () => {
    // O estado exato depois da 1a passada de uma versao antiga: manifesto
    // listando o que foi arquivado, nada disso no disco.
    fs.writeFileSync(archive, 'container');
    fs.writeFileSync(compressor.manifestPath(archive), JSON.stringify({ entries: { 'velho.txt': { mtime: 1, size: 1 } } }));
    arquivo(dir, 'novo.txt', 'N');
    const c = comFalso();
    c.sevenRun.estado.entradas.set('velho.txt', Buffer.from('V'));

    const r = await c.compressFolder(dir, { mode: 'archive', archivePath: archive });
    expect(r).to.include({ ok: true, added: 1 });
    expect(c.sevenRun.estado.entradas.has('velho.txt')).to.equal(true);
    const manifest = JSON.parse(fs.readFileSync(compressor.manifestPath(archive), 'utf8'));
    expect(Object.keys(manifest.entries).sort()).to.deep.equal(['novo.txt', 'velho.txt']);
  });

  it('respeita exclusoes e o filtro de extensoes nas subpastas', async () => {
    const c = comFalso();
    arquivo(dir, path.join('docs', 'fundo', 'a.log'), 'a');
    arquivo(dir, path.join('docs', 'b.bin'), 'b');
    arquivo(dir, path.join('cache', 'c.log'), 'c');
    const r = await c.compressFolder(dir, { mode: 'archive', archivePath: archive, extensions: ['.log'], excludes: ['cache'] });
    expect(r.added).to.equal(1);
    expect([...c.sevenRun.estado.entradas.keys()]).to.deep.equal(['docs/fundo/a.log']);
    expect(fs.existsSync(path.join(dir, 'docs', 'b.bin'))).to.equal(true);
    expect(fs.existsSync(path.join(dir, 'cache', 'c.log'))).to.equal(true);
  });

  it('guarda o manifesto com o que esta dentro, para saber reverter', async () => {
    const c = comFalso();
    arquivo(dir, path.join('fotos', 'viagem.jpg'), 'J');
    await c.compressFolder(dir, { mode: 'archive', archivePath: archive });
    const manifest = JSON.parse(fs.readFileSync(compressor.manifestPath(archive), 'utf8'));
    expect(Object.keys(manifest.entries)).to.deep.equal(['fotos/viagem.jpg']);
    expect(manifest.entries['fotos/viagem.jpg'].size).to.equal(1);
  });

  it('grava o manifesto a cada arquivo: uma queda no meio nao perde o progresso', async () => {
    const c = comFalso();
    const falso = c.sevenRun;
    for (let i = 0; i < 3; i++) arquivo(dir, `a${i}.txt`, 'x');
    let n = 0;
    c.sevenRun = async (args, cwd) => {
      if (++n === 3) throw new Error('app caiu');
      return falso(args, cwd);
    };
    const r = await c.compressFolder(dir, { mode: 'archive', archivePath: archive });
    expect(r.ok).to.equal(false);
    expect(r.file).to.equal('a2.txt');
    const manifest = JSON.parse(fs.readFileSync(compressor.manifestPath(archive), 'utf8'));
    expect(Object.keys(manifest.entries).sort()).to.deep.equal(['a0.txt', 'a1.txt']);
    expect(fs.existsSync(path.join(dir, 'a2.txt')), 'o que falhou fica no disco').to.equal(true);
  });

  it('nao apaga o original quando o 7z falha', async () => {
    const c = new FolderCompressor({ sevenZip: '/falso/7z' });
    c.sevenRun = async () => { throw new Error('disco cheio'); };
    arquivo(dir, 'a.txt', 'A');
    const r = await c.compressFolder(dir, { mode: 'archive', archivePath: archive });
    expect(r).to.include({ ok: false, reason: 'sync.compression.failed', detail: 'disco cheio', file: 'a.txt' });
    expect(fs.existsSync(path.join(dir, 'a.txt'))).to.equal(true);
  });

  it('recusa o container dentro da pasta e nao toca em nada', async () => {
    const c = comFalso();
    arquivo(dir, 'a.txt', 'A');
    const r = await c.compressFolder(dir, { mode: 'archive', archivePath: path.join(dir, 'tudo.7z') });
    expect(r.reason).to.equal('sync.compression.archiveInsideFolder');
    expect(c.sevenRun.estado.chamadas).to.have.length(0);
    expect(fs.existsSync(path.join(dir, 'a.txt'))).to.equal(true);
  });

  it('nao faz nada quando o modo esta desligado', async () => {
    const c = comFalso();
    arquivo(dir, 'a.txt', 'A');
    const r = await c.compressFolder(dir, { mode: 'none' });
    expect(r).to.include({ ok: true, skipped: 'modeOff' });
    expect(c.sevenRun.estado.chamadas).to.have.length(0);
  });
});

// Os unicos testes que falam com o binario de verdade. Pulam quando nao ha
// 7-Zip: o resto da suite tem de rodar num servidor sem ele.
describe('Compactacao: contra o 7-Zip de verdade', function () {
  this.timeout(120000);
  const exe = acharSeteZipReal();
  let dir;
  let fora;
  let archive;
  before(function () { if (!exe) this.skip(); });
  beforeEach(() => { dir = temp(); fora = temp(); archive = path.join(fora, 'tudo.7z'); });
  afterEach(() => limpar(dir, fora));

  it('`u` anexa incrementalmente em vez de reescrever tudo', () => {
    arquivo(dir, 'a.txt', 'A'.repeat(4096));
    execFileSync(exe, ['a', '-t7z', '-mx=1', '-bd', archive, 'a.txt'], { cwd: dir, windowsHide: true });
    const antes = fs.statSync(archive).size;
    arquivo(dir, 'b.txt', 'B'.repeat(4096));
    execFileSync(exe, ['u', '-t7z', '-mx=1', '-bd', archive, 'b.txt'], { cwd: dir, windowsHide: true });
    expect(fs.statSync(archive).size - antes).to.be.below(4096 * 2);
    expect(listarReal(exe, archive)).to.deep.equal(['a.txt', 'b.txt']);
  });

  // Bug 1 contra o binario real: era daqui que vinha "removed: 2".
  it('1a, 2a e 3a passada: o container mantem tudo e o conteudo volta intacto', async () => {
    const c = new FolderCompressor({ sevenZip: exe });
    const politica = { mode: 'archive', archivePath: archive };
    arquivo(dir, 'a.txt', 'CONTEUDO A');
    arquivo(dir, path.join('sub', 'b.txt'), 'CONTEUDO B');

    expect(await c.compressFolder(dir, politica)).to.include({ ok: true, added: 2, updated: 0 });
    expect(await c.compressFolder(dir, politica)).to.include({ ok: true, added: 0, updated: 0 });
    expect(listarReal(exe, archive)).to.include.members(['a.txt', 'sub/b.txt']);

    arquivo(dir, 'c.txt', 'CONTEUDO C');
    expect(await c.compressFolder(dir, politica)).to.include({ ok: true, added: 1, updated: 0 });

    const volta = await c.restoreArchive(politica, dir);
    expect(volta).to.include({ ok: true, restored: 3 });
    expect(fs.readFileSync(path.join(dir, 'a.txt'), 'utf8')).to.equal('CONTEUDO A');
    expect(fs.readFileSync(path.join(dir, 'sub', 'b.txt'), 'utf8')).to.equal('CONTEUDO B');
    expect(fs.readFileSync(path.join(dir, 'c.txt'), 'utf8')).to.equal('CONTEUDO C');
  });

  it('arquivo alterado atualiza a entrada e a restauracao traz a versao nova', async () => {
    const c = new FolderCompressor({ sevenZip: exe });
    const politica = { mode: 'archive', archivePath: archive };
    arquivo(dir, 'doc.txt', 'VERSAO 1');
    await c.compressFolder(dir, politica);
    arquivo(dir, 'doc.txt', 'VERSAO 2');
    expect(await c.compressFolder(dir, politica)).to.include({ ok: true, updated: 1, added: 0 });

    await c.restoreArchive(politica, dir);
    expect(fs.readFileSync(path.join(dir, 'doc.txt'), 'utf8')).to.equal('VERSAO 2');
  });

  // Bug 2 contra o binario real.
  it('filtro de extensoes alcanca as subpastas e respeita as exclusoes', async () => {
    const c = new FolderCompressor({ sevenZip: exe });
    arquivo(dir, path.join('sub', 'fundo', 'a.log'), 'a');
    arquivo(dir, path.join('sub', 'b.bin'), 'b');
    arquivo(dir, path.join('tmp', 'c.log'), 'c');
    const r = await c.compressFolder(dir, { mode: 'archive', archivePath: archive, extensions: ['.log'], excludes: ['tmp'] });
    expect(r).to.include({ ok: true, added: 1 });
    expect(listarReal(exe, archive)).to.deep.equal(['sub/fundo/a.log']);
    expect(fs.existsSync(path.join(dir, 'sub', 'b.bin'))).to.equal(true);
    expect(fs.existsSync(path.join(dir, 'tmp', 'c.log'))).to.equal(true);
  });

  it('modo por arquivo: o .7z ao lado do original extrai o mesmo conteudo', async () => {
    const c = new FolderCompressor({ sevenZip: exe });
    arquivo(dir, path.join('sub', 'a.log'), 'LOG');
    const r = await c.compressFolder(dir, { mode: 'perFile', extensions: ['.log'] });
    expect(r).to.include({ ok: true, added: 1 });
    const out = path.join(fora, 'out');
    execFileSync(exe, ['e', path.join(dir, 'sub', 'a.log.7z'), `-o${out}`, '-y', '-bd'], { windowsHide: true });
    expect(fs.readFileSync(path.join(out, 'a.log'), 'utf8')).to.equal('LOG');
  });
});
