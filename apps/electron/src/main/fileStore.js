// fileStore.js - Listas em JSON que a janela, o serviço e o painel dividem.
//
// São processos diferentes sobre os mesmos arquivos. Cada um guardava a lista
// inteira em memória e gravava por cima: criar uma tarefa na janela apagava a
// que o painel tinha criado, e a janela aberta mostrava o histórico de quando
// foi aberta. Aqui ler confere se o arquivo mudou, e gravar trava, relê, aplica
// só a mudança e troca o arquivo de uma vez.

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const LOCK_WAIT_MS = 5000;
const LOCK_STALE_MS = 30000;
const RENAME_TRIES = 10;

function isPidAlive(pid) {
  if (!pid || pid === process.pid) return pid === process.pid;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return err.code === 'EPERM';
  }
}

function pause(ms) {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

function atomicWrite(file, value) {
  const temp = `${file}.${process.pid}.${crypto.randomUUID()}.tmp`;
  let fd;
  try {
    fd = fs.openSync(temp, 'wx', 0o600);
    fs.writeFileSync(fd, `${JSON.stringify(value, null, 2)}\n`, 'utf8');
    fs.fsyncSync(fd);
    fs.closeSync(fd);
    fd = null;
    for (let tries = 1; ; tries++) {
      try {
        fs.renameSync(temp, file);
        break;
      } catch (err) {
        // No Windows o antivírus pode segurar o destino por um instante.
        if (tries >= RENAME_TRIES || !['EPERM', 'EACCES', 'EBUSY'].includes(err.code)) throw err;
        pause(20);
      }
    }
  } finally {
    if (fd !== null && fd !== undefined) {
      try { fs.closeSync(fd); } catch (err) {}
    }
    try { fs.rmSync(temp, { force: true }); } catch (err) {}
  }
}

function lockIsStale(file, staleMs, breakLiveAfter = staleMs) {
  let stat;
  try { stat = fs.statSync(file); } catch (err) { return true; }
  let record;
  try { record = JSON.parse(fs.readFileSync(file, 'utf8')); } catch (err) { record = null; }
  if (record && record.pid && isPidAlive(record.pid) === false) return true;
  return Date.now() - stat.mtimeMs > (record ? breakLiveAfter : staleMs);
}

function acquireLock(file, staleMs = LOCK_STALE_MS, waitMs = LOCK_WAIT_MS, breakLiveAfter = staleMs) {
  const token = crypto.randomUUID();
  const deadline = Date.now() + waitMs;
  fs.mkdirSync(path.dirname(file), { recursive: true });
  while (true) {
    let fd;
    try {
      fd = fs.openSync(file, 'wx', 0o600);
      fs.writeFileSync(fd, JSON.stringify({ token, pid: process.pid, createdAt: new Date().toISOString() }), 'utf8');
      fs.fsyncSync(fd);
      fs.closeSync(fd);
      return token;
    } catch (err) {
      if (fd !== null && fd !== undefined) {
        try { fs.closeSync(fd); } catch (closeErr) {}
      }
      if (err.code !== 'EEXIST') throw err;
      if (lockIsStale(file, staleMs, breakLiveAfter)) {
        try { fs.unlinkSync(file); } catch (unlinkErr) {}
        continue;
      }
      if (waitMs <= 0) return null;
      if (Date.now() >= deadline) throw new Error(`Outro processo está usando ${path.basename(file, '.lock')}. Tente de novo.`);
      pause(20);
    }
  }
}

function releaseLock(file, token) {
  try {
    if (JSON.parse(fs.readFileSync(file, 'utf8')).token === token) fs.unlinkSync(file);
  } catch (err) {}
}

/**
 * Aplica a edição de um perfil. A tela devolve o perfil inteiro como estava ao
 * abrir: se ele rodou nesse meio tempo, vale a execução que está no disco.
 */
function mergeProfile(current, edit) {
  const next = { ...current, ...edit, UpdatedAt: new Date().toISOString() };
  if (current.LastRun && !(next.LastRun >= current.LastRun)) {
    next.LastRun = current.LastRun;
    next.LastStatus = current.LastStatus;
  }
  return next;
}

class SharedList {
  constructor(file) {
    this.file = file;
    this.lockFile = `${file}.lock`;
    this.cached = [];
    this.signature = null;
  }

  /** A lista como está no disco agora. */
  get items() {
    this._refresh();
    return this.cached;
  }

  /** Falso quando o arquivo existe e não dá para ler: vale a cópia em memória. */
  _refresh() {
    try {
      const stat = fs.statSync(this.file);
      const signature = `${stat.ino}:${stat.mtimeMs}:${stat.size}`;
      if (signature === this.signature) return true;
      const data = JSON.parse(fs.readFileSync(this.file, 'utf8'));
      this.cached = Array.isArray(data) ? data : [];
      this.signature = signature;
      return true;
    } catch (err) {
      if (err.code !== 'ENOENT') return false;
      this.cached = [];
      this.signature = null;
      return true;
    }
  }

  /** Aplica `change` à lista atual do disco e grava. Devolve o que `change` devolver. */
  update(change) {
    const token = acquireLock(this.lockFile);
    try {
      // Antes de gravar por cima de um arquivo ilegível, guarda o que havia nele.
      if (!this._refresh()) fs.copyFileSync(this.file, `${this.file}.corrompido`);
      const next = [...this.cached];
      const result = change(next);
      atomicWrite(this.file, next);
      this._refresh();
      return result;
    } finally {
      releaseLock(this.lockFile, token);
    }
  }
}

module.exports = { SharedList, mergeProfile, acquireLock, releaseLock };
