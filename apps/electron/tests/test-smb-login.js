// tests/test-smb-login.js
//
// Compartilhamento com usuário e senha. O envio do backup montava
// `net use "\servidor"`, com uma barra só, e a autenticação sempre falhava.

const { expect } = require('chai');
const { execFileSync } = require('child_process');
const crypto = require('crypto');
const fs = require('fs');
const os = require('os');
const path = require('path');

const BackupManager = require('../src/main/backupManager');
const smb = require('../src/main/sync/engines/smb');

const WIN = process.platform === 'win32';
const logger = () => { const linhas = []; return { linhas, log: (n, m) => linhas.push(m), audit() {} }; };

describe('SMB com usuário e senha: o comando', function () {
  // Um `net` de mentira no PATH grava os argumentos como chegaram.
  let dir, antes;
  before(function () { if (WIN) this.skip(); });
  beforeEach(() => {
    dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kyrios-net-'));
    antes = process.env.PATH;
    process.env.PATH = `${dir}${path.delimiter}${antes}`;
  });
  afterEach(() => { process.env.PATH = antes; fs.rmSync(dir, { recursive: true, force: true }); });
  const net = (fim) => fs.writeFileSync(path.join(dir, 'net'), `#!/bin/sh\nprintf '%s\\n' "$@" > "${dir}/args"\n${fim}\n`, { mode: 0o755 });

  const senha = 'a&b "c" %PATH% $x';

  it('leva as duas barras do servidor e a senha intacta', async () => {
    net('exit 0');
    expect((await smb.login({ host: 'nas', user: 'bkp', password: senha })).success).to.equal(true);
    expect(fs.readFileSync(path.join(dir, 'args'), 'utf8').trim().split('\n'))
      .to.deep.equal(['use', '\\\\nas', senha, '/user:bkp', '/persistent:no']);
  });

  it('recusada: diz o motivo, sem a senha na mensagem nem no log', async () => {
    net('echo "System error 86 has occurred." >&2; exit 2');
    const log = logger();
    const bm = new BackupManager({ configDir: dir, getSetting: () => '' }, log);
    const alvo = { type: 'smb', host: 'nas', user: 'bkp', password: senha, path: '\\\\nas\\bkp' };
    for (const r of [await bm.uploadSMB(path.join(dir, 'x.sql'), alvo), await bm.testSmbConnection(alvo), await smb.testConnection(alvo)]) {
      expect(r.success).to.equal(false);
      expect(r.message).to.include('86').and.not.include(senha);
    }
    expect(log.linhas.join('\n')).to.not.include(senha);
  });

  it('sessão já aberta com outro usuário (1219) segue, em qualquer idioma do Windows', async () => {
    net('echo "Erro de sistema 1219." >&2; exit 2');
    expect((await smb.login({ host: 'nas', user: 'bkp', password: 'x' })).success).to.equal(true);
  });
});

// Compartilhamento de verdade. Cria um usuário do Windows, então só roda na
// máquina descartável do GitHub Actions, nunca na de quem desenvolve.
describe('SMB com usuário e senha: compartilhamento real', function () {
  this.timeout(120000);
  const usuario = 'kyrios_smb';
  const share = 'kyrios_smb_teste';
  const senha = `Kx9!&%${crypto.randomBytes(8).toString('hex')}`;
  const ps = (cmd) => {
    const env = { ...process.env, KY_SENHA: senha };
    // O runner chama o npm pelo PowerShell 7, e o 5.1 não carrega os módulos dele.
    for (const chave of Object.keys(env)) if (/^psmodulepath$/i.test(chave)) delete env[chave];
    return execFileSync('powershell', ['-NoProfile', '-Command', `$ErrorActionPreference='Stop'; ${cmd}`], { encoding: 'utf8', env });
  };
  let dir;

  before(function () {
    if (!WIN || !process.env.GITHUB_ACTIONS) return this.skip();
    dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kyrios-share-'));
    fs.mkdirSync(path.join(dir, 'share'));
    ps(`New-LocalUser ${usuario} -Password (ConvertTo-SecureString $env:KY_SENHA -AsPlainText -Force) | Out-Null;
        New-SmbShare -Name ${share} -Path '${path.join(dir, 'share')}' -FullAccess ${usuario} | Out-Null;
        icacls '${path.join(dir, 'share')}' /grant '${usuario}:(OI)(CI)F' | Out-Null`);
  });
  after(() => {
    if (!dir) return;
    try { execFileSync('net', ['use', '\\\\127.0.0.1', '/delete', '/y']); } catch (e) {}
    ps(`Remove-SmbShare ${share} -Force -ErrorAction SilentlyContinue; Remove-LocalUser ${usuario} -ErrorAction SilentlyContinue`);
    fs.rmSync(dir, { recursive: true, force: true });
  });

  const alvo = (password) => ({ type: 'smb', host: '127.0.0.1', user: usuario, password, path: `\\\\127.0.0.1\\${share}` });

  it('senha errada é recusada; a certa envia o backup, e o arquivo chega igual', async () => {
    const bm = new BackupManager({ configDir: dir, getSetting: () => '' }, logger());
    const origem = path.join(dir, 'erp.sql');
    fs.writeFileSync(origem, '-- dump');

    expect((await bm.uploadSMB(origem, alvo('errada'))).success).to.equal(false);
    expect(fs.readdirSync(path.join(dir, 'share'))).to.deep.equal([]);

    const teste = await bm.testSmbConnection(alvo(senha));
    expect(teste.success, teste.message).to.equal(true);
    const envio = await bm.uploadSMB(origem, alvo(senha));
    expect(envio.success, envio.message).to.equal(true);
    expect(fs.readFileSync(path.join(dir, 'share', 'erp.sql'), 'utf8')).to.equal('-- dump');
  });
});
