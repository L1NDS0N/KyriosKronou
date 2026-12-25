const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const paths = require('./paths');
const { SharedList, acquireLock, releaseLock } = require('./fileStore');
const CronParser = require('./cronParser');
const retention = require('./sync/retention');

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const RUN_LOCK_STALE_MS = 3600000;

function requireUuid(id) {
  if (typeof id !== 'string' || !UUID_RE.test(id)) throw new Error('ID de perfil de retenção inválido');
  return id;
}

function integerField(raw, key, fallback, min, label) {
  if (raw[key] === undefined || raw[key] === null || raw[key] === '') return fallback;
  const value = Number(raw[key]);
  if (!Number.isInteger(value) || value < min) throw new Error(`${label} inválido`);
  return value;
}

function decimalField(raw, key, fallback, min, label) {
  if (raw[key] === undefined || raw[key] === null || raw[key] === '') return fallback;
  const value = Number(raw[key]);
  if (!Number.isFinite(value) || value < min) throw new Error(`${label} inválido`);
  return value;
}

function normalizeRetention(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new Error('Política de retenção inválida');
  }
  const normalized = {
    Enabled: value.Enabled === true,
    DateSource: value.DateSource === 'names' ? 'names' : 'metadata',
    // O padrão de data do usuário. Só importa quando a data vem do nome; em
    // modo metadata nenhum nome é lido, e um padrão escrito errado não pode
    // travar a varredura de um destino inteiro.
    DatePatternRegex: typeof value.DatePatternRegex === 'string' ? value.DatePatternRegex.trim() : '',
    FileExtensions: retention.normalizeExtensions(value),
    ByAge: value.ByAge === true,
    KeepDays: integerField(value, 'KeepDays', 30, 1, 'KeepDays'),
    ByCount: value.ByCount === true,
    KeepCount: integerField(value, 'KeepCount', 10, 1, 'KeepCount'),
    BySize: value.BySize === true,
    FreeGb: decimalField(value, 'FreeGb', 0, 0, 'FreeGb'),
    ByWeekly: value.ByWeekly === true,
    WeeklyKeepWeeks: integerField(value, 'WeeklyKeepWeeks', 8, 1, 'WeeklyKeepWeeks'),
    ByBiweekly: value.ByBiweekly === true,
    BiweeklyKeepPeriods: integerField(value, 'BiweeklyKeepPeriods', 12, 1, 'BiweeklyKeepPeriods'),
    ByMonthly: value.ByMonthly === true,
    MonthlyKeepMonths: integerField(value, 'MonthlyKeepMonths', 12, 1, 'MonthlyKeepMonths'),
    MinKeep: integerField(value, 'MinKeep', 3, 0, 'MinKeep'),
  };
  const compiled = retention.compile(normalized);
  if (!compiled.ok) throw new Error(compiled.error);
  return normalized;
}

class RetentionManager {
  constructor(deps = {}) {
    this.syncManager = deps.syncManager || null;
    this.cronParser = deps.cronParser || new CronParser();
    this.logger = deps.logger || null;
    this.configDir = deps.configDir || paths.configDir();
    fs.mkdirSync(this.configDir, { recursive: true });
    this.profilesFile = path.join(this.configDir, 'retention-profiles.json');
    this.profileList = new SharedList(this.profilesFile);
    this.runLockDir = path.join(this.configDir, 'retention-run-locks');
    this.runningProfiles = new Set();
    this.runningFolders = new Set();
  }

  /** Sempre o que está no disco: a janela e o serviço dividem o arquivo. */
  get profiles() {
    return this.profileList.items;
  }

  _validateProfile(data) {
    if (!data || typeof data !== 'object' || Array.isArray(data)) throw new Error('Perfil de retenção inválido');
    const name = typeof data.Name === 'string' ? data.Name.trim() : '';
    if (!name) throw new Error('Nome é obrigatório');
    if (name.length > 200) throw new Error('Nome deve ter no máximo 200 caracteres');

    const rawFolder = typeof data.FolderPath === 'string' ? data.FolderPath.trim() : '';
    if (!rawFolder || !path.isAbsolute(rawFolder)) throw new Error('FolderPath deve ser absoluto');
    const folderPath = path.normalize(rawFolder);
    let stat;
    try { stat = fs.statSync(folderPath); } catch (err) { throw new Error('FolderPath não existe'); }
    if (!stat.isDirectory()) throw new Error('FolderPath não é um diretório');

    const cronExpression = typeof data.CronExpression === 'string' ? data.CronExpression.trim().replace(/\s+/g, ' ') : '';
    if (!this.cronParser.validate(cronExpression)) throw new Error('CronExpression deve ter cinco campos válidos');

    return {
      Id: data.Id,
      Name: name,
      Description: typeof data.Description === 'string' ? data.Description.trim() : '',
      FolderPath: folderPath,
      Retention: normalizeRetention(data.Retention === undefined ? {} : data.Retention),
      CronExpression: cronExpression,
      Enabled: data.Enabled !== false,
    };
  }

  createProfile(data) {
    const now = new Date().toISOString();
    const profile = this._validateProfile({ ...data, Id: crypto.randomUUID() });
    const created = this.profileList.update((profiles) => {
      const record = {
        ...profile,
        CreatedAt: now,
        UpdatedAt: now,
        LastRun: null,
        LastStatus: null,
        LastResult: null,
        History: [],
      };
      profiles.push(record);
      return { ...record };
    });
    if (this.logger && this.logger.audit) {
      this.logger.audit('RETENTION_PROFILE_CREATED', { targetType: 'retention-profile', target: created.Id, after: { Name: created.Name } });
    }
    return created;
  }

  updateProfile(data) {
    if (!data || typeof data !== 'object') return null;
    const id = requireUuid(data.Id);
    const updated = this.profileList.update((profiles) => {
      const index = profiles.findIndex(profile => profile.Id === id);
      if (index === -1) return null;
      const current = profiles[index];
      const normalized = this._validateProfile({ ...current, ...data, Id: id });
      const record = {
        ...current,
        ...normalized,
        CreatedAt: current.CreatedAt,
        UpdatedAt: new Date().toISOString(),
        LastRun: current.LastRun,
        LastStatus: current.LastStatus,
        LastResult: current.LastResult,
        History: Array.isArray(current.History) ? current.History : [],
      };
      profiles[index] = record;
      return { ...record };
    });
    if (updated && this.logger && this.logger.audit) {
      this.logger.audit('RETENTION_PROFILE_UPDATED', { targetType: 'retention-profile', target: id, after: { Name: updated.Name } });
    }
    return updated;
  }

  deleteProfile(id) {
    requireUuid(id);
    const deleted = this.profileList.update((profiles) => {
      const index = profiles.findIndex(profile => profile.Id === id);
      if (index === -1) return null;
      const [profile] = profiles.splice(index, 1);
      return { ...profile };
    });
    if (deleted && this.logger && this.logger.audit) {
      this.logger.audit('RETENTION_PROFILE_DELETED', { targetType: 'retention-profile', target: id, before: { Name: deleted.Name } });
    }
    return Boolean(deleted);
  }

  getProfile(id) {
    const profile = this.profiles.find(item => item.Id === id);
    return profile ? { ...profile } : null;
  }

  getAllProfiles() {
    return this.profiles.map(profile => ({ ...profile }));
  }

  getDueProfiles() {
    return this.profiles.filter(profile => profile.Enabled !== false && profile.CronExpression);
  }

  _runLockFile(id, folderPath) {
    const folderKey = crypto.createHash('sha256').update(path.resolve(folderPath).toLowerCase()).digest('hex');
    return path.join(this.runLockDir, `${folderKey}.lock`);
  }

  _acquireRunLock(id, folderPath) {
    if (this.runningProfiles.has(id) || this.runningFolders.has(folderPath)) return null;
    const file = this._runLockFile(id, folderPath);
    const token = acquireLock(file, RUN_LOCK_STALE_MS, 0, Infinity);
    if (!token) return null;
    this.runningProfiles.add(id);
    this.runningFolders.add(folderPath);
    return { file, token };
  }

  _saveRunResult(id, result) {
    this.profileList.update((profiles) => {
      const profile = profiles.find(item => item.Id === id);
      if (!profile) return;
      let status = 'Error';
      if (result && result.ok === true) {
        status = Array.isArray(result.failed) && result.failed.length ? 'Partial' : 'Success';
      }
      profile.LastRun = new Date().toISOString();
      profile.LastStatus = status;
      profile.LastResult = result;
      const entry = Object.fromEntries(Object.entries({
        Timestamp: profile.LastRun,
        Status: status,
        Deleted: result && result.deleted,
        Freed: result && result.freed,
        Planned: result && result.planned,
        Failed: result && result.failed,
        Error: result && result.error,
        Folders: result && result.folders,
      }).filter(([, value]) => value !== undefined));
      profile.History = [entry, ...(Array.isArray(profile.History) ? profile.History : [])].slice(0, 100);
    });
  }

  async runProfile(profileId) {
    let id;
    try {
      id = requireUuid(profileId);
    } catch (err) {
      return { ok: false, deleted: 0, error: err.message };
    }
    const profile = this.getProfile(id);
    if (!profile) return { ok: false, deleted: 0, error: 'Perfil de retenção não encontrado' };
    if (!this.syncManager || typeof this.syncManager.runRetentionNow !== 'function') {
      return { ok: false, deleted: 0, error: 'Executor de retenção indisponível' };
    }

    let runLock;
    try {
      runLock = this._acquireRunLock(id, profile.FolderPath);
    } catch (err) {
      return { ok: false, deleted: 0, error: err.message };
    }
    if (!runLock) return { ok: false, deleted: 0, error: 'Perfil de retenção já está em execução' };

    let result;
    try {
      result = await this.syncManager.runRetentionNow(profile.FolderPath, profile.Retention);
      if (!result || typeof result !== 'object') {
        result = { ok: false, deleted: 0, error: 'Executor de retenção não retornou resultado' };
      }
    } catch (err) {
      result = { ok: false, deleted: 0, error: err.message };
    }

    try {
      this._saveRunResult(id, result);
    } catch (err) {
      if (this.logger && this.logger.error) this.logger.error(`Retention profile result persistence failed: ${id}`, err);
    } finally {
      this.runningProfiles.delete(id);
      this.runningFolders.delete(profile.FolderPath);
      releaseLock(runLock.file, runLock.token);
    }

    if (this.logger && this.logger.audit) {
      this.logger.audit('RETENTION_PROFILE_EXECUTED', {
        targetType: 'retention-profile', target: id,
        after: { profile: profile.Name, status: this.getProfile(id) ? this.getProfile(id).LastStatus : 'Error' },
      });
    }
    return result;
  }
}

module.exports = RetentionManager;
module.exports.UUID_RE = UUID_RE;
