// tests/test-backup-upload.js
//
// With "keep local copy" off, a backup whose upload failed was deleted from disk
// and recorded as Success: no backup anywhere, and a green row saying there was.
//
// Nothing here fakes the upload. Only the dump is replaced (there is no MySQL in
// CI): the file is real, the FTP goes over a real socket, and the result is read
// back by a second BackupManager, which is what the service, the window and the
// web panel are to each other.

const { expect } = require('chai');
const fs = require('fs');
const net = require('net');
const os = require('os');
const path = require('path');

const BackupManager = require('../src/main/backupManager');
const RunRegistry = require('../src/main/runRegistry');
const mysql = require('../src/main/db/mysql');

const DUMP = '-- dump\nINSERT INTO clientes VALUES (1);\n';

/** Just enough FTP for basic-ftp to store a file. `refuse` answers STOR with 552. */
function ftpServer({ refuse = false } = {}) {
  const files = {};
  const sockets = new Set();
  const track = (s) => { sockets.add(s); s.on('error', () => {}); s.on('close', () => sockets.delete(s)); };
  const server = net.createServer((control) => {
    track(control);
    const say = (line) => control.write(line + '\r\n');
    let data = null; // resolves to the data socket the client opens
    say('220 ready');
    let pending = '';
    control.on('data', async (chunk) => {
      pending += chunk;
      const lines = pending.split('\r\n');
      pending = lines.pop();
      for (const line of lines) {
        const [cmd, ...rest] = line.split(' ');
        const arg = rest.join(' ');
        switch (cmd.toUpperCase()) {
          case 'USER': say('331 password'); break;
          case 'PASS': say(arg === 'certa' ? '230 in' : '530 Login incorrect'); break;
          case 'PWD': say('257 "/"'); break;
          case 'CWD': case 'MKD': case 'TYPE': case 'STRU': case 'OPTS': say('200 ok'); break;
          case 'EPSV': {
            const passive = net.createServer();
            data = new Promise((resolve) => passive.once('connection', (s) => { track(s); passive.close(); resolve(s); }));
            await new Promise((resolve) => passive.listen(0, '127.0.0.1', resolve));
            say(`229 passive (|||${passive.address().port}|)`);
            break;
          }
          case 'STOR': {
            const socket = await data;
            if (refuse) { say('552 disk full'); socket.destroy(); break; }
            const parts = [];
            socket.on('data', (d) => parts.push(d));
            socket.on('end', () => { files[arg] = Buffer.concat(parts).toString(); socket.end(); say('226 stored'); });
            say('150 go');
            break;
          }
          default: say('502 not implemented');
        }
      }
    });
  });
  return new Promise((resolve) => server.listen(0, '127.0.0.1', () => resolve({
    port: server.address().port,
    files,
    close: () => { sockets.forEach((s) => s.destroy()); server.close(); },
  })));
}

describe('Backup upload: the local file and the recorded status', () => {
  const realDump = mysql.backup;
  let dir, folder, config, logger, runs, manager, server;

  before(() => {
    mysql.backup = async (profile, database, out) => {
      if (database === 'quebrado') return { success: false, message: 'Access denied' };
      fs.writeFileSync(out, DUMP);
      return { success: true };
    };
  });
  after(() => { mysql.backup = realDump; });

  beforeEach(() => {
    dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kyrios-upload-test-'));
    folder = path.join(dir, 'backups');
    config = { configDir: dir, getSetting: (k, d) => d };
    logger = { log() {}, audit() {}, error() {} };
    runs = new RunRegistry();
    manager = new BackupManager(config, logger, runs);
    manager.mysqldumpPath = 'mysqldump';
  });
  afterEach(() => {
    if (server) server.close();
    server = null;
    fs.rmSync(dir, { recursive: true, force: true });
  });

  const ftp = (port, password = 'certa') => ({ type: 'ftp', host: '127.0.0.1', port, user: 'u', password, path: '/backups' });
  const closedPort = async () => { const s = await ftpServer(); s.close(); return s.port; };
  const local = () => fs.readdirSync(folder);

  async function run(targets, extra = {}) {
    const profile = manager.createProfile({
      Name: 'ERP', Databases: ['erp'], BackupPath: folder, KeepLocal: false, UploadTargets: targets, ...extra,
    });
    const result = await manager.executeBackup(profile.Id);
    // What another screen or process sees: read from disk, not from memory.
    const other = new BackupManager(config, logger);
    return {
      result,
      profile: other.getProfile(profile.Id),
      history: other.getHistory(profile.Id)[0],
      stats: other.getHistoryStats(profile.Id),
    };
  }

  it('keeps the local file and says Partial when the server is unreachable', async () => {
    const seen = await run([ftp(await closedPort())]);

    expect(local()).to.have.lengthOf(1);
    expect(fs.readFileSync(path.join(folder, local()[0]), 'utf8')).to.equal(DUMP);
    expect(seen.result.success).to.equal(false);
    expect(seen.result.message).to.match(/^erp: Envio FTP falhou: .*A cópia local foi mantida\.$/);
    expect(seen.profile.LastStatus).to.equal('Partial');
    expect(seen.history.Status).to.equal('Partial');
    expect(seen.history.Results[0].message).to.contain('Envio FTP falhou');
    expect(seen.stats).to.include({ total: 1, success: 0, failed: 1 });
    expect(fs.readFileSync(seen.history.LogPath, 'utf8')).to.contain('Status: Partial');
    expect(runs.recent()[0].status).to.equal('failed');
  });

  it('does the same when the server refuses the login or the file', async () => {
    server = await ftpServer({ refuse: true });
    expect((await run([ftp(server.port, 'errada')])).history.Status).to.equal('Partial');
    expect((await run([ftp(server.port)], { NamingPattern: 'segundo' })).history.Status).to.equal('Partial');
    expect(local()).to.have.lengthOf(2);
    expect(server.files).to.deep.equal({});
  });

  it('says Partial even when the local copy is meant to stay', async () => {
    const seen = await run([ftp(await closedPort())], { KeepLocal: true });
    expect(seen.profile.LastStatus).to.equal('Partial');
    expect(local()).to.have.lengthOf(1);
  });

  it('keeps the local file when only one of two targets received it', async () => {
    server = await ftpServer();
    const seen = await run([ftp(server.port), ftp(await closedPort())]);
    expect(Object.values(server.files)).to.deep.equal([DUMP]);
    expect(seen.history.Results[0].uploads.map(u => u.success)).to.deep.equal([true, false]);
    expect(seen.history.Status).to.equal('Partial');
    expect(local()).to.have.lengthOf(1);
  });

  // The old FTP upload could not work at all, and still answered "sent".
  it('removes the local file only after the content arrived', async () => {
    server = await ftpServer();
    const seen = await run([ftp(server.port)]);
    expect(Object.values(server.files)).to.deep.equal([DUMP]);
    expect(local()).to.deep.equal([]);
    expect(seen.profile.LastStatus).to.equal('Success');
    expect(seen.history.Status).to.equal('Success');
    expect(seen.result).to.include({ success: true, message: '' });
  });

  it('still understands a profile that kept the address in "url"', async () => {
    server = await ftpServer();
    await run([{ type: 'ftp', url: `ftp://127.0.0.1:${server.port}`, user: 'u', password: 'certa', path: '/' }]);
    expect(Object.values(server.files)).to.deep.equal([DUMP]);
  });

  it('records Error when no database was dumped, and Partial when some were', async () => {
    const none = await run([], { Databases: ['quebrado'] });
    expect([none.profile.LastStatus, none.history.Status]).to.deep.equal(['Error', 'Error']);
    const some = await run([], { Databases: ['erp', 'quebrado'] });
    expect([some.profile.LastStatus, some.history.Status]).to.deep.equal(['Partial', 'Partial']);
    expect(some.result.message).to.equal('quebrado: Access denied');
  });

  it('believes a share copy only when the whole file is on the other side', () => {
    const file = path.join(dir, 'a.sql');
    const dest = path.join(dir, 'b.sql');
    fs.writeFileSync(file, DUMP);
    expect(manager._confirmSmbCopy(file, dest, dir).success).to.equal(false);
    fs.writeFileSync(dest, DUMP.slice(0, 5));
    expect(manager._confirmSmbCopy(file, dest, dir).message).to.equal(`chegaram 5 de ${DUMP.length} bytes`);
    fs.writeFileSync(dest, DUMP);
    expect(manager._confirmSmbCopy(file, dest, dir)).to.deep.equal({ success: true, type: 'smb', remotePath: dest });
  });

  it('does not delete the only copy when the share is the backup folder itself', async () => {
    manager.uploadFile = async (file) => ({ success: true, type: 'smb', remotePath: file });
    await run([{ type: 'smb', path: folder }]);
    expect(local()).to.have.lengthOf(1);
  });
});
