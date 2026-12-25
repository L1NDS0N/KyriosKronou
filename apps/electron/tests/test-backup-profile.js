// tests/test-backup-profile.js
//
// O que se escolhe na tela de backup tem que ser o que fica gravado e o que roda.

const { expect } = require('chai');
const fs = require('fs');
const os = require('os');
const path = require('path');

const BackupManager = require('../src/main/backupManager');
const engines = require('../src/main/db');

const ler = (...p) => fs.readFileSync(path.join(__dirname, '..', 'src', ...p), 'utf8');

describe('Perfil de backup: gravado como foi escolhido', () => {
  let dir, config, logger, desfazer;
  beforeEach(() => {
    dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kyrios-perfil-'));
    config = { configDir: dir, getSetting: () => '' };
    logger = { log() {}, audit() {} };
    desfazer = [];
  });
  afterEach(() => {
    desfazer.forEach(f => f());
    fs.rmSync(dir, { recursive: true, force: true });
  });
  const trocar = (obj, chave, valor) => { const antes = obj[chave]; obj[chave] = valor; desfazer.push(() => { obj[chave] = antes; }); };

  it('SQL Server continua SQL Server depois de gravado e relido', () => {
    const { Id } = new BackupManager(config, logger).createProfile({ Name: 'ERP', Engine: 'sqlserver', BackupFormat: 'bacpac', Encrypt: false });
    const lido = new BackupManager(config, logger).getProfile(Id);
    expect(engines.forProfile(lido).id).to.equal('sqlserver');
    expect(lido).to.include({ BackupFormat: 'bacpac', Encrypt: false, Port: 1433 });
    expect(engines.extensionFor(lido)).to.equal('.bacpac');
  });

  it('sem escolha, é MySQL na porta 3306', () => {
    expect(new BackupManager(config, logger).createProfile({ Name: 'X' })).to.include({ Engine: 'mysql', Port: 3306 });
  });

  it('SQL Server roda sem mysqldump instalado; MySQL avisa', async () => {
    const bm = new BackupManager(config, logger);
    bm.mysqldumpPath = null;
    trocar(engines.get('sqlserver'), 'backup', async (p, db, saida) => { fs.writeFileSync(saida, 'bak'); return { success: true }; });
    const pasta = path.join(dir, 'saida');
    const ms = bm.createProfile({ Name: 'MS', Engine: 'sqlserver', BackupFormat: 'bacpac', Databases: ['erp'], BackupPath: pasta });
    const my = bm.createProfile({ Name: 'MY', Databases: ['erp'], BackupPath: pasta });
    expect((await bm.executeBackup(ms.Id)).success).to.equal(true);
    expect(fs.readdirSync(pasta)).to.have.lengthOf(1);
    expect((await bm.executeBackup(my.Id)).message).to.include('mysqldump not found');
  });

  it('o nome do arquivo leva a data local, a mesma da hora ao lado', async () => {
    // 23h30 de 31/12 em Brasília: em UTC já é 1º de janeiro. O relógio é
    // simulado porque, no Windows, trocar TZ não se desfaz no mesmo processo.
    const RealDate = Date;
    trocar(global, 'Date', class extends RealDate {
      constructor(...a) { super(...(a.length ? a : ['2027-01-01T02:30:05Z'])); }
      getFullYear() { return 2026; }
      getMonth() { return 11; }
      getDate() { return 31; }
      toTimeString() { return '23:30:05 GMT-0300'; }
    });

    let saida = '';
    trocar(engines.get('mysql'), 'backup', async (p, db, arquivo) => { saida = arquivo; fs.writeFileSync(arquivo, 'x'); return { success: true }; });
    await new BackupManager(config, logger).backupDatabase({ BackupPath: dir, NamingPattern: '{database}_{date}_{time}' }, 'erp');
    expect(path.basename(saida)).to.equal('erp_20261231_233005.sql');
  });

  it('o painel web só manda campos que o perfil guarda', () => {
    // "Destino" ia como DestinationPath, que ninguém lê: o backup caía na pasta
    // padrão e a tela voltava com o campo vazio.
    const web = ler('web', 'app.js');
    const form = web.slice(web.indexOf('async function backupDialog'), web.indexOf('async function saveBackup'));
    const campos = [...form.matchAll(/field\('[^']*', '(\w+)'/g)].map(m => m[1]);
    expect(campos).to.include('BackupPath');
    expect(new BackupManager(config, logger).createProfile({ Name: 'X' })).to.include.keys(campos);
  });

  it('o assistente testa e lista bancos com o banco escolhido, não só com MySQL', () => {
    const pagina = ler('renderer', 'backupPage.js');
    expect(pagina).to.include('testMysqlConnection(this.draft)');
    expect(pagina).to.include('listMysqlDatabases(this.draft)');
    trocar(engines.get('sqlserver'), 'testConnection', (p) => ({ success: true, porta: p.Port }));
    return new BackupManager(config, logger).testConnection({ Engine: 'sqlserver', Host: 'h', Port: 1433 })
      .then(r => expect(r).to.deep.equal({ success: true, porta: 1433 }));
  });
});
