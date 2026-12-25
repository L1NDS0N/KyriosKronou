// tests/test-cron-parser.js
const { expect } = require('chai');
const CronParser = require('../src/main/cronParser');

describe('CronParser', () => {
  let parser;

  beforeEach(() => { parser = new CronParser(); });

  // ─── Validate ───
  describe('validate()', () => {
    it('should accept valid expression: * * * * *', () => {
      expect(parser.validate('* * * * *')).to.be.true;
    });
    it('should accept: 0 2 * * *', () => {
      expect(parser.validate('0 2 * * *')).to.be.true;
    });
    it('should accept: */15 * * * *', () => {
      expect(parser.validate('*/15 * * * *')).to.be.true;
    });
    it('should accept: 0 9-17 * * 1-5', () => {
      expect(parser.validate('0 9-17 * * 1-5')).to.be.true;
    });
    it('should accept: 1,15,30 * * * *', () => {
      expect(parser.validate('1,15,30 * * * *')).to.be.true;
    });
    it('should accept: 30 4 * * 0', () => {
      expect(parser.validate('30 4 * * 0')).to.be.true;
    });
    it('should reject: empty string', () => {
      expect(parser.validate('')).to.be.false;
    });
    it('should reject: null', () => {
      expect(parser.validate(null)).to.be.false;
    });
    it('should reject: too few parts', () => {
      expect(parser.validate('* * *')).to.be.false;
    });
    it('should reject: too many parts', () => {
      expect(parser.validate('* * * * * *')).to.be.false;
    });
    it('should reject: minute 60', () => {
      expect(parser.validate('60 * * * *')).to.be.false;
    });
    it('should reject: hour 25', () => {
      expect(parser.validate('0 25 * * *')).to.be.false;
    });
    it('should reject: month 13', () => {
      expect(parser.validate('0 0 * 13 *')).to.be.false;
    });
    it('should reject: day 0', () => {
      expect(parser.validate('0 0 0 * *')).to.be.false;
    });
    it('should reject: text in numeric field', () => {
      expect(parser.validate('abc * * * *')).to.be.false;
    });
  });

  // ─── validateField ───
  describe('validateField()', () => {
    it('should accept *', () => {
      expect(parser.validateField('*', 0, 59)).to.be.true;
    });
    it('should accept single value in range', () => {
      expect(parser.validateField('30', 0, 59)).to.be.true;
    });
    it('should reject single value out of range', () => {
      expect(parser.validateField('99', 0, 59)).to.be.false;
    });
    it('should accept range', () => {
      expect(parser.validateField('1-5', 0, 59)).to.be.true;
    });
    it('should reject inverted range', () => {
      expect(parser.validateField('5-1', 0, 59)).to.be.false;
    });
    it('should accept step', () => {
      expect(parser.validateField('*/15', 0, 59)).to.be.true;
    });
    it('should reject step 0', () => {
      expect(parser.validateField('*/0', 0, 59)).to.be.false;
    });
    it('should accept list', () => {
      expect(parser.validateField('1,15,30', 0, 59)).to.be.true;
    });
    it('should reject list with invalid value', () => {
      expect(parser.validateField('1,15,99', 0, 59)).to.be.false;
    });
  });

  // ─── parseValue ───
  describe('parseValue()', () => {
    it('should parse numeric value', () => {
      expect(parser.parseValue('30', 0, 59)).to.equal(30);
    });
    it('should parse month name (jan)', () => {
      expect(parser.parseValue('jan', 1, 12)).to.equal(1);
    });
    it('should parse month name case-insensitive (MAR)', () => {
      expect(parser.parseValue('MAR', 1, 12)).to.equal(3);
    });
    it('should parse day name (mon)', () => {
      expect(parser.parseValue('mon', 0, 7)).to.equal(1);
    });
    it('should return -1 for out of range', () => {
      expect(parser.parseValue('99', 0, 59)).to.equal(-1);
    });
    it('should return -1 for non-numeric', () => {
      expect(parser.parseValue('xyz', 0, 59)).to.equal(-1);
    });
  });

  // ─── shouldRunAt ───
  describe('shouldRunAt()', () => {
    it('should match: * * * * * (always)', () => {
      const date = new Date(2026, 0, 15, 10, 30, 0);
      expect(parser.shouldRunAt('* * * * *', date)).to.be.true;
    });
    it('should match: 30 10 * * *', () => {
      const date = new Date(2026, 0, 15, 10, 30, 0);
      expect(parser.shouldRunAt('30 10 * * *', date)).to.be.true;
    });
    it('should not match: 30 10 * * * at wrong time', () => {
      const date = new Date(2026, 0, 15, 10, 31, 0);
      expect(parser.shouldRunAt('30 10 * * *', date)).to.be.false;
    });
    it('should match range: 0 9-17 * * 1-5 (weekday)', () => {
      const date = new Date(2026, 0, 19, 12, 0, 0); // Monday
      expect(parser.shouldRunAt('0 9-17 * * 1-5', date)).to.be.true;
    });
    it('should not match range: 0 9-17 * * 1-5 (Sunday)', () => {
      const date = new Date(2026, 0, 18, 12, 0, 0); // Sunday
      expect(parser.shouldRunAt('0 9-17 * * 1-5', date)).to.be.false;
    });
    it('should match step: */15 * * * *', () => {
      const date = new Date(2026, 0, 15, 10, 45, 0);
      expect(parser.shouldRunAt('*/15 * * * *', date)).to.be.true;
    });
    it('should not match step: */15 * * * *', () => {
      const date = new Date(2026, 0, 15, 10, 47, 0);
      expect(parser.shouldRunAt('*/15 * * * *', date)).to.be.false;
    });
    it('should match list: 0 0 * * 0,6 (weekend)', () => {
      const date = new Date(2026, 0, 18, 0, 0, 0); // Sunday
      expect(parser.shouldRunAt('0 0 * * 0,6', date)).to.be.true;
    });
  });

  // ─── shouldRunNow ───
  describe('shouldRunNow()', () => {
    it('should return true for * * * * *', () => {
      expect(parser.shouldRunNow('* * * * *')).to.be.true;
    });
  });

  // ─── getNextRunTime ───
  describe('getNextRunTime()', () => {
    it('should return a future date for * * * * *', () => {
      const next = parser.getNextRunTime('* * * * *');
      expect(next).to.be.an.instanceOf(Date);
      expect(next.getTime()).to.be.greaterThan(Date.now());
    });
    it('should return next occurrence of 0 2 * * *', () => {
      const next = parser.getNextRunTime('0 2 * * *');
      expect(next.getHours()).to.equal(2);
      expect(next.getMinutes()).to.equal(0);
    });
    it('should return null for invalid expression', () => {
      const next = parser.getNextRunTime('invalid');
      expect(next).to.be.null;
    });
  });

  // ─── getDescription ───
  describe('getDescription()', () => {
    it('should describe * * * * *', () => {
      expect(parser.getDescription('* * * * *').toLowerCase()).to.include('every minute');
    });
    it('should describe */15 * * * *', () => {
      expect(parser.getDescription('*/15 * * * *').toLowerCase()).to.include('every 15');
    });
    it('should describe 0 2 * * *', () => {
      expect(parser.getDescription('0 2 * * *')).to.include('02');
    });
    it('should describe invalid as Invalid', () => {
      expect(parser.getDescription('invalid')).to.include('Invalid');
    });
    it('should describe 0 9-17 * * 1-5', () => {
      const desc = parser.getDescription('0 9-17 * * 1-5');
      expect(desc).to.include('Mon');
      expect(desc).to.include('Fri');
    });
  });

  // ─── matchesField ───
  describe('matchesField()', () => {
    it('should match * always', () => {
      expect(parser.matchesField(30, '*', 0, 59)).to.be.true;
    });
    it('should match exact value', () => {
      expect(parser.matchesField(30, '30', 0, 59)).to.be.true;
    });
    it('should not match wrong value', () => {
      expect(parser.matchesField(31, '30', 0, 59)).to.be.false;
    });
    it('should match range', () => {
      expect(parser.matchesField(5, '1-10', 0, 59)).to.be.true;
    });
    it('should not match out of range', () => {
      expect(parser.matchesField(15, '1-10', 0, 59)).to.be.false;
    });
    it('should match step', () => {
      expect(parser.matchesField(30, '*/15', 0, 59)).to.be.true;
    });
    it('should not match non-step', () => {
      expect(parser.matchesField(13, '*/15', 0, 59)).to.be.false;
    });
    it('should match list', () => {
      expect(parser.matchesField(5, '1,5,10', 0, 59)).to.be.true;
    });
    it('should not match outside list', () => {
      expect(parser.matchesField(3, '1,5,10', 0, 59)).to.be.false;
    });
  });

  // ─── Tudo o que é aceito roda ───
  // validate() aceitava "7", "mon" e "1-3,5"; o agendador nunca casava com o
  // domingo, a segunda e o 5. A tarefa aparecia salva e ativa, e não rodava.
  describe('o que validate() aceita, o agendador cumpre', () => {
    // 2026-01-18 é domingo
    const dias = (expr) => [18, 19, 20, 21, 22, 23, 24]
      .filter(d => parser.shouldRunAt(expr, new Date(2026, 0, d, 2, 0)))
      .map(d => d - 18);
    const casos = {
      '0 2 * * 7': [0], '0 2 * * 0': [0], '0 2 * * mon': [1], '0 2 * * MON-FRI': [1, 2, 3, 4, 5],
      '0 2 * * 5-7': [0, 5, 6], '0 2 * * 1-3,5': [1, 2, 3, 5], '0 2 * * sat,sun': [0, 6], '0 2 * jan *': [0, 1, 2, 3, 4, 5, 6],
    };
    for (const [expr, esperado] of Object.entries(casos)) {
      it(expr, () => {
        expect(parser.validate(expr)).to.be.true;
        expect(dias(expr)).to.deep.equal(esperado);
        expect(parser.getNextRunTime(expr)).to.be.an.instanceOf(Date);
      });
    }

    it('o passo respeita o intervalo e o início', () => {
      const horas = (expr) => Array.from({ length: 24 }, (_, h) => h).filter(h => parser.shouldRunAt(expr, new Date(2026, 0, 18, h, 0)));
      // Antes rodava também às 0h, 2h, 4h...: só o passo era lido.
      expect(horas('0 9-17/2 * * *')).to.deep.equal([9, 11, 13, 15, 17]);
      expect(horas('0 1/6 * * *')).to.deep.equal([1, 7, 13, 19]);
      expect(horas('0 0/12 * * *')).to.deep.equal([0, 12]);
      expect(horas('0 */6 * * *')).to.deep.equal([0, 6, 12, 18]);
    });

    it('recusa lista vazia, passo zero e base fora da faixa', () => {
      for (const expr of ['1,,2 * * * *', '99/5 * * * *', '0 1-30/2 * * *', '*/0 * * * *', '-5 * * * *']) {
        expect(parser.validate(expr), expr).to.be.false;
      }
    });
  });

  describe('getDescription() em hora:minuto', () => {
    it('3 da manhã não aparece como 0:03', () => {
      expect(parser.getDescription('0 3 * * *')).to.equal('At 03:00 daily');
      expect(parser.getDescription('5 * * * *')).to.equal('Every hour at minute 5');
      expect(parser.getDescription('0 2 * * 1-3,7')).to.equal('At 02:00, Monday-Wednesday,Sunday');
    });
  });

  // O modo "serviço próprio" roda num script PowerShell com a sua leitura do
  // cron, que só entende "*", "*/n" e lista de números.
  describe('scripts do modo serviço', () => {
    const fs = require('fs');
    const os = require('os');
    const path = require('path');
    const logger = { log() {}, audit() {} };
    let dir;
    beforeEach(() => { dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kyrios-wrap-')); });
    afterEach(() => fs.rmSync(dir, { recursive: true, force: true }));

    const gerar = (cron) => {
      const config = { configDir: path.join(dir, 'config'), getSetting: () => '' };
      fs.mkdirSync(config.configDir, { recursive: true });
      const WrapperGenerator = require('../src/main/wrapperGenerator');
      const BackupManager = require('../src/main/backupManager');
      const { wrapperPath } = new WrapperGenerator(config, logger)
        .generateWrapper({ Id: 't', Name: 'T', ScriptPath: '/x/y.bat', CronExpression: cron });
      return {
        tarefa: fs.readFileSync(wrapperPath, 'utf8'),
        backup: new BackupManager(config, logger).generateBackupWrapper({ Id: 'b', Name: 'B', CronExpression: cron }),
      };
    };

    it('recebem a agenda na forma que entendem', () => {
      for (const texto of Object.values(gerar('*/15 9-11 1/10 * mon-wed,7'))) {
        expect(texto).to.include('$CronMinute = "*/15"');
        expect(texto).to.include('$CronHour = "9,10,11"');
        expect(texto).to.include('$CronDay = "1,11,21,31"');
        expect(texto).to.include('$CronMonth = "*"');
        expect(texto).to.include('$CronDow = "0,1,2,3"');
      }
    });

    it('no Windows, o script roda a tarefa no minuto certo e uma vez por minuto', async function () {
      if (process.platform !== 'win32') return this.skip();
      this.timeout(120000);
      const config = { configDir: path.join(dir, 'config') };
      fs.mkdirSync(config.configDir, { recursive: true });
      const saida = path.join(dir, 'rodou.txt');
      const script = path.join(dir, 't.cmd');
      fs.writeFileSync(script, `@echo off\r\necho x>> "${saida}"\r\n`);
      const WrapperGenerator = require('../src/main/wrapperGenerator');
      // Só o minuto seguinte está na agenda: antes dele, nada pode rodar.
      const alvo = new Date(Date.now() + 60000);
      const { wrapperPath } = new WrapperGenerator(config, logger)
        .generateWrapper({ Id: 'w', Name: 'W', ScriptPath: script, CronExpression: `${alvo.getMinutes()} ${alvo.getHours()} * * *` });
      alvo.setSeconds(0, 0);
      const filho = require('child_process').spawn('powershell.exe', ['-ExecutionPolicy', 'Bypass', '-NoProfile', '-File', wrapperPath], { windowsHide: true });
      try {
        await new Promise(r => setTimeout(r, Math.max(0, alvo - Date.now() - 1500)));
        expect(fs.existsSync(saida), 'rodou antes da hora').to.equal(false);
        await new Promise(r => setTimeout(r, alvo.getTime() + 40000 - Date.now()));
        expect(fs.readFileSync(saida, 'utf8').trim().split(/\s+/)).to.deep.equal(['x']);
      } finally { filho.kill(); }
    });

    it('a trava de repetição leva a data: com o minuto só, "0 2 * * *" rodava uma vez e nunca mais', () => {
      for (const texto of Object.values(gerar('0 2 * * *'))) {
        expect(texto).to.include('$runKey = $now.ToString("yyyyMMddHHmm")');
        expect(texto).to.include('if ($runKey -ne $lastRunKey)');
        expect(texto).to.include('$lastRunKey = $runKey');
        expect(texto).to.not.include('lastRunMinute');
      }
    });
  });
});
