// Dicionário de referência. `en.ts` é tipado a partir deste: chave que faltar
// lá (ou sobrar) é erro de compilação, não um texto cru aparecendo na tela.
export const ptBR = {
  app: { name: 'Κύριος Χρόνος' },
  titlebar: { minimize: 'Minimizar', maximize: 'Maximizar', close: 'Fechar' },
  nav: {
    dashboard: 'Painel', tasks: 'Tarefas', backups: 'Backups', sync: 'Sincronismo', retention: 'Retenção',
    network: 'Rede', services: 'Serviços', history: 'Histórico', logs: 'Logs', settings: 'Configurações',
  },
  common: {
    refresh: 'Atualizar', save: 'Salvar', cancel: 'Cancelar', delete: 'Excluir', edit: 'Editar', create: 'Criar',
    search: 'Buscar…', enabled: 'Ativa', disabled: 'Desativada', loading: 'Carregando…', confirmDelete: 'Excluir “{name}”? Esta ação não pode ser desfeita.',
  },
  dashboard: {
    totalTasks: 'Total de Tarefas', active: 'Ativas', successToday: 'Sucessos Hoje', errorsToday: 'Erros Hoje', recentHistory: 'Histórico Recente',
  },
  tasks: {
    new: 'Nova Tarefa', editTitle: 'Editar Tarefa', runNow: 'Executar agora', running: 'Executando…',
    emptyTitle: 'Nenhuma tarefa ainda', emptyText: 'Crie a primeira para começar a agendar.', next: 'próxima: {when}',
    name: 'Nome', cron: 'Expressão cron', script: 'Script ou executável', args: 'Argumentos', argsHint: 'Um por linha — cada linha vai como um argumento separado.',
    workdir: 'Pasta de trabalho', description: 'Descrição', timeout: 'Tempo limite (s)', enabledLabel: 'Habilitada',
  },
  cron: {
    everyMinute: 'A cada minuto', everyNMinutes: 'A cada {n} minutos', everyNHours: 'A cada {n} horas, no minuto {minute}',
    dailyAt: 'Todo dia às {time}', weeklyAt: '{days} às {time}', monthlyAt: 'Todo dia {day} do mês às {time}', custom: 'Personalizado: {expression}',
    nextRuns: 'Próximas execuções', days: 'dom,seg,ter,qua,qui,sex,sáb',
  },
  scheduler: {
    thisWindow: 'Agendador ativo nesta janela',
    byService: 'Executando pelo serviço',
    byOtherWindow: 'Executando em outra janela',
    starting: 'Agendador iniciando…',
  },
  service: {
    title: 'Serviço do Windows',
    intro: 'O serviço executa as tarefas mesmo sem ninguém logado. Com ele instalado, esta janela só configura: o serviço assume a execução automaticamente e a janela nunca a toma de volta enquanto ele estiver vivo.',
    state: 'Estado', name: 'Nome do serviço', pid: 'PID',
    install: 'Instalar serviço', uninstall: 'Remover', start: 'Iniciar', stop: 'Parar',
    uacHint: 'O Windows vai pedir permissão de administrador.',
    states: { notInstalled: 'Não instalado', stopped: 'Parado', startPending: 'Iniciando', stopPending: 'Parando', running: 'Em execução', other: 'Desconhecido', unsupported: 'Disponível só no Windows' },
    elevationDenied: 'A permissão de administrador foi recusada.',
    controlFailed: 'O serviço não respondeu ao comando. Veja logs\\service.log na pasta de dados.',
    binaryMissing: 'O executável do serviço não foi encontrado ao lado do app.',
    unsupported: 'O serviço só existe no Windows.',
  },
  legacy: {
    title: 'Vindo da versão anterior',
    imported: '{tasks} tarefas e {history} execuções do histórico foram trazidas do Kyrios Chronos anterior.',
    pending: 'Ainda não executados nesta versão: {backup} perfis de backup, {sync} de sincronismo e {retention} de retenção. Eles continuam salvos e voltam a rodar quando essas telas forem migradas.',
    nssm: 'Desativadas porque já rodam como serviço próprio (NSSM): {names}.',
    invalidCron: 'Desativadas porque a expressão cron é inválida: {names}.',
  },
  history: { when: 'Quando', task: 'Tarefa', status: 'Status', duration: 'Duração', message: 'Mensagem', empty: 'Nenhuma execução registrada.' },
  status: { success: 'Sucesso', error: 'Erro', timeout: 'Tempo esgotado' },
  soon: {
    title: 'Em migração',
    text: 'Esta tela ainda está sendo portada do app Electron. Enquanto isso, use a versão atual para {feature}.',
  },
  error: {
    invalidCron: 'Expressão cron inválida.', taskNotFound: 'Tarefa não encontrada.', validation: 'Preencha os campos obrigatórios.',
    database: 'Falha no banco de dados.', io: 'Falha de leitura/gravação.', json: 'Dados corrompidos.', unknown: 'Erro inesperado.',
  },
};
