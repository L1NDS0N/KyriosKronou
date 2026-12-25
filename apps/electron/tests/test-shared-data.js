// tests/test-shared-data.js
//
// A janela, o serviço e o painel são processos diferentes sobre os mesmos
// arquivos. Aqui cada "processo" é uma instância própria dos managers, e o que
// se confere é sempre o que a OUTRA enxerga depois da gravação.

const { expect } = require('chai');
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const TaskManager = require('../src/main/taskManager');
const BackupManager = require('../src/main/backupManager');
const SyncManager = require('../src/main/sync/syncManager');
const CronParser = require('../src/main/cronParser');
const Logger = require('../src/main/logger');
const { SchedulerCore } = require('../src/main/schedulerCore');

const WIN = process.platform === 'win32';

describe('Dados divididos entre janela, serviço e painel', () => {
  let dir, config, logger;
  beforeEach(() => {
    dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kyrios-shared-'));
    config = { configDir: path.join(dir, 'config'), getSetting: () => '' };
    fs.mkdirSync(config.configDir);
    logger = { log() {}, info() {}, error() {}, audit() {}, auditTaskExecuted() {} };
  });
  afterEach(() => fs.rmSync(dir, { recursive: true, force: true }));

  const tarefas = () => new TaskManager(config, logger, new CronParser(), null);
  const tarefa = (Name) => ({ Name, CronExpression: '0 2 * * *', ScriptPath: '/x' });

  const casos = {
    tarefas: {
      novo: tarefas,
      criar: (m, Name) => m.addTask(tarefa(Name)).task,
      mudar: (m, patch) => m.updateTask(patch),
      apagar: (m, id) => m.deleteTask(id),
      ler: (m) => m.getAllTasks(),
    },
    backups: {
      novo: () => new BackupManager(config, logger),
      criar: (m, Name) => m.createProfile({ Name }),
      mudar: (m, patch) => m.updateProfile(patch),
      apagar: (m, id) => m.deleteProfile(id),
      ler: (m) => m.getAllProfiles(),
    },
    sincronismos: {
      novo: () => new SyncManager(config, logger, null),
      criar: (m, Name) => m.createProfile({ Name }),
      mudar: (m, patch) => m.updateProfile(patch),
      apagar: (m, id) => m.deleteProfile(id),
      ler: (m) => m.getAllProfiles(),
    },
  };

  for (const [nome, c] of Object.entries(casos)) {
    it(`${nome}: criar, mudar e apagar de um lado aparece no outro, sem apagar o que é do outro`, () => {
      const janela = c.novo();
      const servico = c.novo();
      const nomes = (m) => c.ler(m).map(x => x.Name).sort();

      const a = c.criar(janela, 'A');
      const b = c.criar(servico, 'B');
      expect(nomes(janela)).to.deep.equal(['A', 'B']);
      expect(nomes(servico)).to.deep.equal(['A', 'B']);

      c.mudar(janela, { Id: a.Id, Description: 'da janela' });
      c.mudar(servico, { Id: a.Id, Name: 'A2' });
      const lido = c.ler(janela).find(x => x.Id === a.Id);
      expect(lido.Name).to.equal('A2');
      expect(lido.Description).to.equal('da janela');

      c.apagar(janela, b.Id);
      expect(nomes(servico)).to.deep.equal(['A2']);
      expect(nomes(c.novo())).to.deep.equal(['A2']);
      expect(fs.readdirSync(config.configDir).filter(f => /\.(tmp|lock)$/.test(f))).to.deep.equal([]);
    });
  }

  it('o histórico gravado pelo serviço aparece na janela que já estava aberta', async () => {
    const janela = { t: tarefas(), b: casos.backups.novo(), s: casos.sincronismos.novo() };
    expect([janela.t, janela.b, janela.s].map(m => m.getHistory().length)).to.deep.equal([0, 0, 0]);

    await tarefas().executeTask({ Id: 't', Name: 'Some', ScriptPath: path.join(dir, 'nao-existe') });
    casos.backups.novo().addHistoryEntry('b', { Status: 'Success' });
    casos.sincronismos.novo().addHistoryEntry('s', { Status: 'Success' });
    expect([janela.t, janela.b, janela.s].map(m => m.getHistory().length)).to.deep.equal([1, 1, 1]);
    expect(janela.b.getHistoryStats('b').success).to.equal(1);
  });

  for (const nome of ['backups', 'sincronismos']) {
    it(`${nome}: salvar um formulário aberto antes da execução não volta o resultado antigo`, () => {
      const janela = casos[nome].novo();
      const servico = casos[nome].novo();
      const { Id } = casos[nome].criar(janela, 'A');
      const formulario = { ...janela.getProfile(Id), Name: 'B' };
      servico.updateProfile({ Id, LastRun: new Date().toISOString(), LastStatus: 'Error' });
      janela.updateProfile(formulario);
      expect(servico.getProfile(Id)).to.include({ Name: 'B', LastStatus: 'Error' });
      expect(servico.getProfile(Id).LastRun).to.be.a('string');
    });
  }

  it('dois processos de verdade gravando ao mesmo tempo não perdem nenhuma tarefa', async function () {
    this.timeout(30000);
    const script = `
      const TaskManager = require('./src/main/taskManager');
      const tm = new TaskManager({ configDir: process.argv[1] }, { log() {} }, null, null);
      for (let i = 0; i < 25; i++) tm.addTask({ Name: process.argv[2] + i, CronExpression: '* * * * *', ScriptPath: 'x' });`;
    const codes = await Promise.all(['a', 'b'].map(nome => new Promise((resolve) => {
      spawn(process.execPath, ['-e', script, config.configDir, nome], { cwd: path.join(__dirname, '..'), stdio: 'inherit' }).on('close', resolve);
    })));
    expect(codes).to.deep.equal([0, 0]);
    expect(new Set(tarefas().getAllTasks().map(t => t.Name)).size).to.equal(50);
  });

  it('arquivo ilegível não vira lista vazia, e o conteúdo é guardado antes de gravar', () => {
    const tm = tarefas();
    tm.addTask(tarefa('A'));
    const arquivo = path.join(config.configDir, 'tasks.json');
    fs.writeFileSync(arquivo, '[{"Name":"A"');
    expect(tm.getAllTasks().map(t => t.Name)).to.deep.equal(['A']);
    tm.addTask(tarefa('B'));
    expect(tarefas().getAllTasks().map(t => t.Name)).to.deep.equal(['A', 'B']);
    expect(fs.readFileSync(`${arquivo}.corrompido`, 'utf8')).to.equal('[{"Name":"A"');
  });

  describe('depois que a tarefa termina', () => {
    const script = (nome, codigo) => {
      const arquivo = path.join(dir, WIN ? `${nome}.cmd` : `${nome}.sh`);
      fs.writeFileSync(arquivo, WIN ? `@exit /b ${codigo}\r\n` : `#!/bin/sh\nexit ${codigo}\n`, { mode: 0o755 });
      return arquivo;
    };
    const espera = async (cond) => {
      for (let i = 0; i < 100 && !cond(); i++) await new Promise(r => setTimeout(r, 50));
      return cond();
    };

    const montar = (codigo) => {
      const origem = path.join(dir, 'origem');
      const destino = path.join(dir, 'destino');
      fs.mkdirSync(origem);
      fs.writeFileSync(path.join(origem, 'a.txt'), 'conteudo');
      const log = new Logger(path.join(dir, 'logs'));
      const tm = new TaskManager(config, log, new CronParser(), null);
      const sm = new SyncManager(config, log, null);
      tm.onTaskFinished = (entry) => sm.maybeTriggerForTask(entry);
      const { task } = tm.addTask({ Name: 'T', CronExpression: '* * * * *', ScriptPath: script('t', codigo) });
      sm.createProfile({ Name: 'S', SourcePath: origem, DestPath: destino, TriggerTaskId: task.Id });
      const auditoria = [];
      const original = log.audit.bind(log);
      log.audit = (acao, dados) => { auditoria.push({ acao, ...dados }); return original(acao, dados); };
      const core = new SchedulerCore({ taskManager: tm, syncManager: sm, cronParser: new CronParser(), logger: log }, 'service');
      return { core, tm, copiado: path.join(destino, 'a.txt'), auditoria };
    };

    it('o agendador roda a tarefa, o sincronismo ligado a ela copia, e a auditoria diz sucesso', async () => {
      const { core, copiado, auditoria } = montar(0);
      core.runDueTasks();
      expect(await espera(() => fs.existsSync(copiado))).to.equal(true);
      expect(fs.readFileSync(copiado, 'utf8')).to.equal('conteudo');
      expect(await espera(() => casos.sincronismos.novo().getHistory().length === 1)).to.equal(true);
      expect(auditoria.find(a => a.acao === 'TASK_EXECUTED').result).to.equal('success');
    });

    it('tarefa que falha não dispara o sincronismo, e a auditoria diz erro', async () => {
      const { core, copiado, auditoria } = montar(3);
      core.runDueTasks();
      expect(await espera(() => auditoria.some(a => a.acao === 'TASK_EXECUTED'))).to.equal(true);
      await new Promise(r => setTimeout(r, 100));
      expect(auditoria.find(a => a.acao === 'TASK_EXECUTED').result).to.equal('error');
      expect(fs.existsSync(copiado)).to.equal(false);
    });

    it('a janela e o serviço ligam o fim da tarefa ao sincronismo', () => {
      for (const arquivo of ['main.js', 'serviceScheduler.js']) {
        const fonte = fs.readFileSync(path.join(__dirname, '..', 'src', 'main', arquivo), 'utf8');
        expect(fonte, arquivo).to.include('taskManager.onTaskFinished = (entry) => syncManager.maybeTriggerForTask(entry)');
      }
    });
  });
});
