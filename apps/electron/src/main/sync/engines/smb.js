// sync/engines/smb.js - Destination on a Windows network share (Samba).
//
// A UNC path is just a path to the OS, so this engine delegates to the local
// one. Authentication, when provided, is established with `net use` before the
// first file moves - per-file auth would hammer the share with handshakes and
// trip account lockout policies.
//
// Electron-free, so the Windows service can load it too.

const path = require('path');
const { execFile } = require('child_process');
const local = require('./local');

/**
 * Open the session on the server when the destination has a user.
 * execFile, not a shell line, which mangles passwords with `&`, `%` or quotes.
 */
function login({ host, user, password }) {
  if (!user || !host) return Promise.resolve({ success: true });
  const server = `\\\\${host.replace(/^\\+/, '')}`;
  return new Promise((resolve) => {
    execFile('net', ['use', server, password || '', `/user:${user}`, '/persistent:no'], { timeout: 30000, windowsHide: true }, (err, stdout, stderr) => {
      const output = `${stderr || ''}${stdout || ''}`.trim();
      // 1219: this machine already has a session there under another user. The
      // number, because the text comes in the language of Windows.
      if (!err || /\b1219\b/.test(output)) return resolve({ success: true });
      // Never err.message: it repeats the command, password included.
      resolve({ success: false, message: `Falha de autenticação: ${output || `net use saiu com ${err.code}`}` });
    });
  });
}

async function testConnection(dest) {
  const session = await login(dest);
  // A share you can reach is not necessarily a share you can write to.
  return session.success ? local.testConnection({ path: dest.path }) : session;
}

async function copyFile(localPath, dest, rel) {
  return local.copyFile(localPath, { path: dest.path }, rel);
}

async function deleteFile(dest, rel) {
  return local.deleteFile({ path: dest.path }, rel);
}

// A UNC path is a path: the local walk sees every file.
function list(dest) {
  return local.list({ path: dest.path });
}

module.exports = {
  id: 'smb',
  label: 'Compartilhamento de rede (SMB / Samba)',
  defaultPort: 445,
  login,
  testConnection,
  copyFile,
  deleteFile,
  list,
};
