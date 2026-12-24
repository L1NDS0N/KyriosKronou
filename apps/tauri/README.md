# Κύριος Χρόνος — versão Tauri

Reescrita do Kyrios Chronos em **Tauri 2 + React + Rust**, com banco **libSQL** (Turso).
![App Tauri rodando: painel com execuções reais do agendador](./docs/preview-native.png)

O app Electron continua em [`../electron`](../electron) e segue sendo o de produção até
esta versão alcançar paridade.

## Rodando

```bash
npm install
npm run dev          # só o frontend, no navegador, com backend de prévia (dados fictícios)
npm run tauri dev    # app de verdade (precisa do toolchain Rust; no Linux, webkit2gtk-4.1)
npm test             # testes do frontend (vitest)
cargo test -p kyrios-core   # testes do núcleo Rust
npm run tauri build  # instalador NSIS (no Windows)
```

## Arquitetura

```
apps/tauri/
├── crates/kyrios-core/     Núcleo Rust — NÃO depende de Tauri
│   ├── cron.rs             parser cron compilado em bitsets (+ testes)
│   ├── model.rs            tipos de domínio (serde camelCase)
│   ├── db.rs               libSQL local / réplica Turso + migrações versionadas
│   ├── repo.rs             toda a SQL do app (TaskRepo, HistoryRepo)
│   ├── executor.rs         spawn com saída em fluxo, timeout, args em lista
│   ├── scheduler.rs        motor: tique de 15 s, só o dono do lease executa
│   ├── lease.rs            quem executa: serviço toma da GUI, GUI nunca toma de volta
│   ├── schedule/           calendário e conflitos de agenda (todos os tipos com cron)
│   ├── transfer.rs         exportar/importar tarefas, perfis de backup e histórico
│   ├── memory/             limpeza de RAM: gatilho (puro), leitura e limpeza Win32
│   └── paths.rs            %ProgramData%\KyriosChronos
├── crates/kyrios-cli/      Linha de comando (`kyrios-chronos-service cli ...`) — sem Tauri
├── crates/kyrios-local/    Canal local (named pipe) entre o serviço, a janela e a CLI: transporte e conta do cliente
├── crates/kyrios-service/  Serviço Windows nativo (SCM, sem NSSM) + controle (status/install)
├── src-tauri/              Casca fina: estado, comandos e eventos
├── scripts/build-sidecar.mjs  põe o binário do serviço onde o bundle do Tauri o procura
└── src/                    React
    ├── styles/             tokens.css → base → layout → components (fonte única)
    ├── components/ui/      Button, Card, StatCard, Badge, Field, Modal, Toggle, DataTable…
    ├── components/layout/  AppShell, Titlebar, Sidebar, Background
    ├── app/routes.ts       menu + telas num lugar só
    ├── api/                client.ts (única porta), desktop.ts e web.ts (transportes), types.ts, mock.ts
    ├── i18n/               pt-BR (referência) + en tipado a partir dele
    └── features/           dashboard, tasks, history, …
```

### O que mudou em relação ao Electron

| Electron | Tauri |
|---|---|
| `src/main/*` "não pode importar electron" (regra de convenção) | `kyrios-core` não tem Tauri nas dependências: o compilador garante |
| Config e histórico em JSON regravado inteiro | libSQL com migrações (`PRAGMA user_version`), WAL para GUI + serviço lerem juntos |
| 8 classes de botão repetindo o mesmo bloco CSS | `.btn` + `data-variant`/`data-size`; cores só em `tokens.css` |
| Menu em 3 lugares (HTML, `switch` no app.js, i18n) | `app/routes.ts` |
| Chave i18n faltando num idioma = texto cru na tela (o graphify avisava) | `en` é tipado a partir do `pt-BR`: falta de chave **não compila** |
| Erros como texto em inglês vindos do main | `{ code, message }`; a UI traduz pelo `code` |
| Cron: `5/10` virava `*/10`; dia-do-mês **e** dia-da-semana | Base do passo respeitada; DOM/DOW com **OU** (cron padrão) |
| Argumentos `split(/\s+/)` — caminho com espaço quebrava | Lista de argumentos, um por linha |
| Tempo limite fixo de 5 min | Por tarefa (`timeoutSecs`) |

As regras que vieram de bugs reais (ver `CLAUDE.md` na raiz) continuam valendo e estão
comentadas no código onde se aplicam: `%ProgramData%`, `spawn` em fluxo, args crus para
`.bat`, nome grego só dentro da UI.

## Serviço Windows

```bash
kyrios-chronos-service install     # registra no SCM como LocalSystem, início automático, reinicia se cair
kyrios-chronos-service uninstall | start | stop | status
kyrios-chronos-service console     # o mesmo motor em primeiro plano (também no Linux, para testar)
```

A GUI instala/controla pela tela **Configurações** (pede UAC). O nome é `KyriosChronos`, o
mesmo do Electron: `install` assume o registro existente (o do NSSM) em vez de criar um
segundo agendador.

Diferenças em relação ao Electron: não precisa de NSSM nem de `ELECTRON_RUN_AS_NODE` (o
binário é serviço nativo); o lease mora no banco e é decidido numa transação, em vez de um
JSON lido e regravado sem trava (dois processos podiam se achar donos ao mesmo tempo);
saída limpa solta o lease e o outro processo assume no tique seguinte, sem esperar 45 s.
Se o motor falha (banco inacessível), o serviço termina com erro e o Windows o reinicia.

**Quem acessa os dados** (`access.rs`): instalar o serviço tranca `%ProgramData%\KyriosChronos`
para Administradores, SYSTEM e as contas liberadas; a de quem instalou entra sozinha. Com a
herança padrão do Windows, o que o serviço criava a conta comum não gravava (nem a janela nem a
CLI abriam o banco) e qualquer conta da máquina lia as senhas cifradas. Outra conta:

```
kyrios-chronos-service grant-access [SID]   # como administrador; sem SID, a própria conta
```

A janela que não consegue abrir os dados oferece isso pelo UAC. Liberar uma conta é deixá-la
mudar o que o serviço executa como SYSTEM: só pessoas, nunca grupos. Sem serviço instalado a
pasta fica como o Windows a criou.

**Usar o serviço sem acesso à pasta** (`kyrios-local`, `kyrios-web/src/local.rs`,
[issue #14](https://github.com/L1NDS0N/KyriosKronou/issues/14)): com o serviço de pé, a CLI roda
dentro dele, pelo named pipe `\\.\pipe\KyriosChronos` (HTTP, sem porta de rede). Quem é a conta
o Windows diz ao serviço (`ImpersonateNamedPipeClient`), nunca o cliente, e o que ela pode vem de:

- administrador em terminal elevado: tudo, inclusive decidir sobre as outras contas;
- conta liberada na pasta de dados: tudo menos isso;
- conta liberada por `cli access grant`: só os escopos dados, do mesmo catálogo do painel web;
- qualquer outra: recusada (`cli.notAllowed`).

```
kyrios-chronos-service cli access grant DOMÍNIO\ana                          # só leitura (*:view)
kyrios-chronos-service cli access grant DOMÍNIO\ana --scopes tasks,logs:view
kyrios-chronos-service cli access list
kyrios-chronos-service cli access revoke DOMÍNIO\ana
```

`*:write` equivale a ser administrador da máquina: escolhe o que o SYSTEM executa. O serviço não
abre caminho mandado pelo cliente: `--from-file` é lido e `--output` é gravado por quem digitou.
O cliente só fala com um pipe cujo dono é SYSTEM ou Administradores, porque com o serviço parado
qualquer conta poderia criar um com o mesmo nome.

**A janela pelo serviço** é opcional por enquanto: `KyriosChronos.exe --via-service`. Sem a opção,
nada muda: ela abre o banco e precisa da conta liberada na pasta. Com ela:

- as telas usam as rotas do painel web pelo canal local, com a conta do Windows no lugar do login
  (`kyrios-web/src/local.rs`), mais as que só existem na máquina (`window.rs`: ferramentas de
  backup, acesso web, scripts, importar e exportar). O mapa está em `src/api/desktop.ts`;
- a conta vê só as telas dos escopos dela; ferramentas de backup e acesso web pedem acesso total;
- arquivo é sempre da janela, com a conta dela: diálogo, exportar (logs vão para Downloads),
  Explorer. O serviço só lê script da pasta de scripts;
- a janela não agenda nem hospeda o painel. Com o serviço parado ela avisa e espera, e não vira
  um segundo agendador; "Iniciar com o Windows" guarda o modo;
- a preferência "fechar para a bandeja" e o log dela ficam no perfil do usuário.

Vira o padrão, com a pasta só para Administradores e SYSTEM, depois de usada numa máquina de verdade.

**Transações** (`db::transaction`): o processo inteiro compartilha uma conexão, e no SQLite a
transação é da conexão — um `BEGIN` aberto engolia as escritas de outras tarefas (o flusher
das execuções ao vivo) e fazia o `BEGIN` do lease falhar. Toda transação do núcleo (lease,
travas de pasta, pré/pós da Rede, importações, acesso web) roda numa segunda conexão ao
mesmo arquivo, uma por vez no processo; quem grava pela conexão comum espera o
`busy_timeout`. Ler e gravar o acesso web (`access::update`) é uma transação só: a pessoa
removida na janela durante o próprio login não volta com os escopos. `DbConfig::Memory`
(testes) virou arquivo temporário, porque `:memory:` daria um banco por conexão.

## Substituição do app Electron

Decisão: **o instalador novo sobrescreve a instalação antiga.** Como
(`src-tauri/windows/hooks.nsh` + `crates/kyrios-core/src/legacy.rs`):

| Passo | Onde |
|---|---|
| Instala por máquina em Program Files (o Electron ficava em `%LOCALAPPDATA%`, pasta que o usuário pode alterar, executada pelo serviço como LocalSystem) | `tauri.conf.json` `installMode: perMachine` |
| Para o serviço `KyriosChronos` se existir e marca para recriar | hook `PREINSTALL` |
| Fecha o Electron, apaga a pasta dele **só se** tiver `resources\app.asar` + `KyriosChronos.exe`, remove atalhos, chaves HKCU e a entrada no PATH | hook `PREINSTALL` |
| **Não** roda o desinstalador do Electron: ele pergunta se apaga os dados | — |
| Recria o serviço apontando para `kyrios-chronos-service.exe` (substitui o do NSSM); quem não usava serviço continua sem | hook `POSTINSTALL` |
| `%ProgramData%\KyriosChronos` fica intacto; na 1ª abertura (GUI ou serviço) tarefas e histórico são importados uma vez, e os JSON continuam lá | `legacy.rs` |
| Tarefas em modo NSSM entram desativadas (o serviço delas continua existindo); cron que o parser novo recusa também | `legacy.rs` |
| Perfis e histórico de backup são importados; a senha, que estava em claro no JSON, entra cifrada (DPAPI da máquina). Perfis NSSM entram desativados | `legacy.rs` |
| Destinos de upload (FTP/SFTP/SMB) são importados com senha cifrada; SFTP fixa a chave do servidor na 1ª conexão; FTP continua sem TLS como era (o Painel sugere ligar o FTPS) | `legacy.rs` |
| Perfis e histórico de retenção são importados (política PascalCase → camelCase); política ou cron recusados entram desativados, nunca com outra interpretação | `legacy.rs` |
| Perfis e histórico de sincronismo são importados com senha cifrada; configuração recusada (pasta inexistente, destino dentro da origem…) entra desativada; FTP continua sem TLS como era | `legacy.rs` |
| Dispositivos autorizados na Rede (`SyncNetworkDevices`) são importados; entrada sem id numérico do GitHub não era autorizada lá e não entra aqui | `legacy.rs` |
| Instâncias extras da Rede (`SyncNetworkInstances`) são importadas com o home derivado do id (o mesmo do Electron, então o device ID continua). Tarefa pré/pós e compactação **não**: o Electron as mandava ao Syncthing dentro da pasta e ele as descartava | `legacy.rs` |
| Caminhos do mysqldump e do 7-Zip (`MysqldumpPath`, `7zPath`) entram se passarem na mesma conferência da tela; senão, busca automática | `legacy.rs` |

Versão `2.0.0`: substitui o 1.x; um número menor apareceria como downgrade.

> ⚠️ Instâncias extras, pré/pós e compactação da Rede e a instalação pelo Chocolatey ainda não
> foram medidas num Windows real (veja "Rede").

## Backups

Diferenças deliberadas em relação ao `backupManager.js`:

- Dump grava em `<arquivo>.part` e só ganha o nome final se a ferramenta terminar bem:
  dump interrompido não fica com cara de backup válido.
- Sem o timeout fixo de 10 min do mysqldump (padrão agora 6 h, configurável por perfil).
- `.zip` feito em Rust, em fluxo e com ZIP64 — não depende de 7-Zip nem do `Compress-Archive`.
- Senha cifrada no banco com DPAPI escopo máquina (GUI e serviço LocalSystem leem) e nunca
  devolvida para a UI: o campo é só-escrita (vazio = manter, "apagar" = remover).
- Nome do arquivo saneado (`{database}` não escapa da pasta) e data/hora do mesmo relógio local.
- `cleanupOldBackups` do Electron não foi portado: era código morto que, ligado, apagaria
  todos os arquivos com o padrão default. Retenção vem pela tela de Retenção.
- Uploads, sem nada interpolado em comando de shell:
  - **FTP/FTPS** nativo (`suppaftp`), sempre em modo binário (o padrão da biblioteca é
    ASCII, que corromperia o `.zip`); FTPS explícito validado pelos certificados do Windows.
  - **SFTP** (`russh`): a chave do servidor é fixada no primeiro uso; se mudar, o envio é
    recusado com as duas impressões digitais. "Testar destino" mostra a chave para conferir.
  - **Pasta de rede**: `WNetAddConnection2W` com a senha em memória (o Electron fazia
    `net use ... "senha"`), conexão desfeita ao final.
  - Arquivo remoto enviado como `.part`, tamanho conferido e só então renomeado.
  - Upload falho com dump bom = execução **parcial**. Sem "manter cópia local", o arquivo
    local só é apagado se **todos** os envios deram certo (o Electron apagava mesmo com falha).
- Caminho do mysqldump/SqlPackage/7-Zip em Configurações (`backup/tools.rs`, vale também para o
  serviço): só caminho absoluto de um executável com nome conhecido e que exista — o serviço
  roda o caminho como LocalSystem.
- Limitação conhecida: o SqlPackage (`.bacpac`) só aceita a senha por `/SourcePassword` na
  linha de comando.

Teste contra servidor real (ignorado sem a variável):

```bash
KYRIOS_TEST_MYSQL=1 cargo test -p kyrios-core --test mysql_real
```

Uploads contra FTP/FTPS/SFTP reais: veja o cabeçalho de `crates/kyrios-core/tests/uploads_real.rs`
(variáveis `KYRIOS_TEST_UPLOADS`, portas e pastas esperadas).

## Retenção

`crates/kyrios-core/src/retention/` porta `sync/retention.js` + `retentionManager.js`, com os
mesmos cenários de teste (incluindo o incidente das 180+17 cópias sobreviventes).

- Regras de exclusão (idade, contagem, espaço) e de proteção (semanal, quinzenal, mensal),
  mais "mínimo por subpasta". Cada subpasta é um grupo; a regra de espaço é global.
- A data vem do nome (padrões embutidos ou regex do usuário) ou da modificação do arquivo.
  O `regex` do Rust é de tempo linear: as heurísticas anti-ReDoS do Electron não fazem falta.
- Antes de apagar, cada caminho é revalidado: precisa estar dentro da pasta, ser arquivo
  comum e não ser link/junção. Raiz de disco e caminho relativo são recusados.
- Uma execução por pasta, entre processos (GUI e serviço), por trava no banco; dono morto
  ou trava com mais de 6 h libera. Concorrente vira execução `busy`, sem tocar em nada.
- "Aplicar agora" mostra a prévia (quantos arquivos, quantos bytes) e pede confirmação.

## Sincronismo

`crates/kyrios-core/src/sync/` porta `syncManager.js`, `filePlanner.js` e `sync/engines/*`.

- Destinos: pasta local, pasta de rede (autenticada por `WNetAddConnection2W`), FTP/FTPS e
  SFTP com chave fixada, reaproveitando a conexão dos uploads de backup.
- **Uma conexão por execução** (o Electron abria uma por arquivo).
- O planejador compara com a listagem real do destino. No Electron ele lia o destino pelo
  disco local, então para FTP/SFTP o incremental copiava tudo sempre e o espelho nunca apagava.
- Recusas que evitam destruição: destino dentro da origem, origem dentro do destino (o espelho
  apagaria a origem), raiz de disco/compartilhamento como destino, e **espelho com origem
  vazia** (disco desmontado não pode esvaziar o destino).
- Pasta ou arquivo da origem sem permissão de leitura não conta como apagado: o espelho não mexe
  na cópia do destino e a execução sai parcial, com o caminho na lista de falhas.
- Perfil FTP/SFTP importado do Electron entra com o espelho **desligado** (lá ele nunca apagou
  nada; aqui apagaria do servidor na primeira execução), com aviso no Painel.
- Cópia via arquivo temporário + renomear, conferindo tamanho; data da origem preservada.
- Limpeza opcional do destino depois da cópia, com a política da tela de Retenção.
- Agenda por cron e/ou "ao fim da tarefa" (só se ela deu certo, salvo opção contrária).
- "Sincronizar agora" pergunta antes só quando a execução vai apagar algo no destino.
- "Vigiar a pasta" (crate `notify`): só o dono do lease vigia, então GUI e serviço nunca
  disparam o mesmo sincronismo. Uma rajada de mudanças vira uma execução depois de N ms sem
  novidade; leitura e arquivos ignorados não disparam. Mudança que chega com o sincronismo
  rodando é reagendada (no Electron ela era descartada até o próximo evento).

Destinos remotos contra servidores reais: `crates/kyrios-core/tests/sync_real.rs` (mesmas
variáveis de `uploads_real.rs`).

## Serviços (NSSM)

`kyrios-core::nssm`: lista, status e parâmetros sem privilégio; alterar (instalar, editar,
iniciar, parar, reiniciar, remover) pede UAC. A janela relança `kyrios-chronos-service.exe
nssm <base64>` elevado — só `[A-Za-z0-9+/=]` entra no script do PowerShell, nunca texto do
usuário — e o processo elevado valida de novo e chama o `nssm` com argumentos em lista.
O resultado vai para a auditoria (tipo, nome e usuário do Windows; os argumentos não, porque
podem levar senha). A saída do `nssm` em pipe é UTF-16LE e é decodificada como tal (lida como
UTF-8, `SERVICE_RUNNING` nunca casaria). O serviço `KyriosChronos` é recusado aqui: ele se
controla em Configurações. Não portado do Electron: renomear (que reinstalava o serviço) e
tarefas/backups implantados como serviço próprio — aqui o agendador do Kyrios executa tudo.
O processo elevado e o painel (servido pelo serviço, LocalSystem) usam `nssm::find_trusted`:
sem `PATH` nem `KYRIOS_NSSM` (ambiente do usuário comum) e só um `nssm.exe` que passe em
`trusted::check_exe` — dono Administradores/SYSTEM/TrustedInstaller, nem o arquivo nem a pasta
graváveis por outra conta, pastas acima sem trocar/renomear, sem junção; `C:\nssm` criado à
mão costuma ser recusado (herda Modificar para Usuários Autenticados). A janela, que roda como
o próprio usuário, continua com `find`.
⚠️ Ainda não medido contra um NSSM real no Windows (testado com um `nssm` falso em UTF-16).

## Atualização automática

Updater do Tauri (`src-tauri/src/updater.rs`): o pacote só é aceito com assinatura minisign
válida. Feed fixo no repositório oficial
(`releases/latest/download/latest.json`, ao lado do `latest.yml` do Electron, sem conflito).
Guardas: build de desenvolvimento, `KYRIOS_SKIP_UPDATES=1`, build sem chave pública (o plugin
nem é registrado — exigiria a chave e recusaria abrir o app) e trabalho em andamento na janela **ou
no serviço** (o instalador para o serviço no meio do backup), conferido de novo após o download.
A janela confere 15 s depois de abrir; versão nova vira um aviso no topo; instalar pede
confirmação, baixa com progresso e roda o NSIS em modo passivo.

**Para ligar** (uma vez, por quem controla o repositório):

1. `npx tauri signer generate -w kyrios-updater.key` — guarde a chave privada fora do repo.
2. Secrets do GitHub: `TAURI_SIGNING_PRIVATE_KEY` (conteúdo da `.key`) e
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`; variável `KYRIOS_UPDATER_PUBKEY` (conteúdo do `.pub`).
3. No build de release: `KYRIOS_UPDATER_PUBKEY` no ambiente,
   `npx tauri build --config '{"bundle":{"createUpdaterArtifacts":true}}'`, depois
   `node scripts/updater-manifest.mjs <versão> <setup.exe> latest.json` e anexar o `.exe` e o
   `latest.json` à release `v<versão>`. Isso é o que faz o workflow manual
   `.github/workflows/tauri-release.yml` (`workflow_dispatch`: versão, tag, rascunho/pré-release
   ligados por padrão); o `release.yml` continua publicando só o Electron.

Testado: os dois modos de build abrem no app real (com e sem chave); guardas, contador de
execuções e o `latest.json`. Não testado: o ciclo baixar → verificar → instalar num Windows.

## Bandeja

Ícone com menu: abrir, executar tarefa, executar backup (rodam direto, pelo mesmo código do
botão), Sincronismo/Retenção/Rede/Logs/Configurações (abrem a tela — sincronismo e retenção
apagam arquivos e a confirmação mora na tela), "Fechar para a bandeja" e Sair. Os rótulos
vêm do i18n da janela (`set_tray_labels`), reenviados ao trocar o idioma.
Configurações → Janela: fechar para a bandeja (padrão ligado, no banco) e iniciar com o
Windows (`HKCU\…\Run`, abre escondido com `--minimized`).
Medido: sem a biblioteca de bandeja (Linux sem appindicator) o tray dá *panic*, não erro;
o setup o captura e, sem ícone, fechar volta a fechar de verdade (nunca esconde sem volta).

## Logs

GUI e serviço gravam no mesmo arquivo diário `%ProgramData%\KyriosChronos\logs\kyrios-AAAA-MM-DD.jsonl`
(`kyrios-core::logs::FileLayer`, uma linha JSON por evento, append numa escrita só). Assim a
tela Logs mostra o que o serviço executou — só memória deixava a GUI cega, como no Electron.
Auditoria é `tracing::info!(target: "audit", …)`; erros são WARN/ERROR. INFO de bibliotecas
fica fora; 30 dias de retenção. Exportar gera CSV (fórmulas neutralizadas) ou JSON em
`logs\exports` e mostra o caminho. Os `.log` do Electron não são importados.

## Rede (Syncthing)

`crates/kyrios-core/src/syncthing/`: um daemon Syncthing local, controlado pela API REST, e
a política de autorização de dispositivos do Kyrios.

- **Só loopback** (`client.rs`): a API key é o único controle de acesso do Syncthing; o
  cliente recusa outro host (`0.0.0.0` inclusive) e ignora `HTTPS_PROXY`.
- **Daemon** (`daemon.rs`): home em `%ProgramData%\KyriosChronos\syncthing`; argumentos
  por versão (v1 `-home=`, v2 `serve --home`); primeiro procura o NOSSO daemon nas portas
  8384–8395, só depois porta livre; start/stop serializados; API muda em 30 s → processo
  encerrado. `-no-console` só no Windows (o 1.27 do Linux recusa a flag — medido).
- **Autorização** (`auth.rs`, tabela `syncthing_devices`): vínculo pelo id numérico do
  GitHub. O ator é a conta do Device Flow guardada no backend; o comando de autorizar
  não recebe `githubId`. Pasta compartilhada com dispositivo não autorizado é recusada.
- **Revogar** apaga o registro **e** tira o dispositivo do Syncthing (no Electron ficava
  configurado e as pastas já compartilhadas continuavam trocando dados com ele).
- **Caminho de pasta**: absoluto, normalizado (`..` não escapa) e fora do home do Syncthing,
  da pasta de dados e da instalação.

Teste contra um daemon real: `KYRIOS_TEST_SYNCTHING=/usr/bin/syncthing cargo test -p kyrios-core --test syncthing_real`
(validado com o 1.27; a v2 só pelos argumentos medidos no Electron).

Fase 2:

- **Instâncias extras** (`instances.rs`, cópia local): home `syncthing-<slug>` na pasta de
  dados, daemon próprio em outra porta da faixa; remover não apaga o home. O device ID é
  calculado do `cert.pem` (o Electron lia o primeiro `<device>` do config.xml).
  Limite: a porta de sincronismo 22000 e a descoberta local são as do padrão do Syncthing.
- **Pré/pós e compactação por pasta** (`hooks.rs`, `compress.rs`): tabela
  `syncthing_folder_hooks` (migração 10), **não** a pasta do Syncthing — medido no 1.27, ele
  aceita o `PUT` com `PostSyncTaskId`/`Compression` e descarta os campos (no Electron nunca
  persistiam). O agendador dono do lease acompanha `/rest/db/completion`; pré na borda de
  "há o que receber" (falhou e "bloquear" ligado → pasta pausada, retomável na tela), pós na
  volta a 100 %. Janela mínima de 5 min por fase reivindicada num `UPDATE` condicional na
  própria linha (GUI e serviço não disparam duas vezes na troca de lease). Compactação 7z
  (por arquivo ou num container fora da pasta, com manifesto) só com a pasta completa e com
  trava por pasta; restaurar extrai ao lado do container e só então move o que falta, sem tocar
  em arquivo que já está na pasta. Argumentos em lista, com `--` antes dos nomes.
  Dois bugs de perda de dados do Electron corrigidos e fixados contra o **7-Zip real**
  (`ciclo_real_com_7zip`, usa `KYRIOS_TEST_7Z` ou o do `PATH`): (1) a 2ª passada tirava do
  container (`d`) tudo o que não estava no disco — mas quem apagou o original foi o próprio
  compactador, então o container ficava vazio; aqui ele **só cresce e atualiza**; (2) com
  filtro de extensões, pastas também passavam pelo filtro e nenhuma subpasta era percorrida;
  aqui pastas passam só pela exclusão. A tela não grava gatilhos que não conseguiu ler
  (salvar a pasta com a leitura falhando apagaria os existentes).
- **Instalar pelo Chocolatey** (`installer.rs`): elevação pelo UAC chamando o serviço com o
  subcomando fixo `syncthing-install` (nenhum texto do usuário); o script do Chocolatey é
  baixado só por HTTPS, sem redirecionamento, e conferido contra SHA-256 fixo
  (`KYRIOS_CHOCO_SCRIPT_SHA256` para atualizar); versão do Syncthing fixada com
  `--version`. O resultado volta por `syncthing-install.json` na pasta de dados. O processo
  elevado nunca usa `PATH`: `choco.exe` só de `%ProgramData%\chocolatey` (pela API) e só se
  passar em `trusted::check_exe` (pasta pré-criada por usuário comum = `chocoUntrusted`, sem
  bootstrap dentro dela); `powershell.exe` da pasta do sistema; `ChocolateyInstall` e
  `PSModulePath` fixados para o filho; o script baixado fica aberto sem compartilhar escrita
  nem exclusão (e é relido e conferido) até o PowerShell terminar. ⚠️ A leitura de dono/ACL
  (Win32) não foi compilada nem medida num Windows real; a regra é testada no Linux.

## Painel web

Crate `crates/kyrios-web` (axum, sem Tauri). Desligado (padrão), não abre porta nenhuma.

- **Quem hospeda segue o lease** (`host.rs`): com o serviço vivo, o serviço; sem ele, a
  janela (como no Electron). Nunca os dois. A configuração é relida a cada 3 s: ligar,
  desligar, porta e `bindAll` valem sem reiniciar nada. O estado (onde escuta, erro,
  sessões) vai para `app_meta.web_status`, que é como a janela enxerga o serviço.
- Configuração em `app_meta` (`web_access`): `enabled`, `port` (7600, ≥ 1024), `bindAll`, `users`.
  Tela em **Configurações → Acesso web** (comandos em `src-tauri/src/web.rs`). Na primeira
  abertura (serviço ou janela), `WebAllowedUsers`, `WebUserPermissions`, `ApiEnabled`, `ApiPort`
  e `ApiBindAll` vêm do Electron com a regra do `webPermissions.js` (sem permissões configuradas,
  todo login liberado faz tudo; senão a entrada do login, senão `default`, senão nada), só se a
  lista daqui estiver vazia; login inválido e escopo fora do catálogo ficam de fora.
- Escuta em `127.0.0.1`; todas as interfaces só com `bindAll` ligado de propósito (a tela avisa).
- Login por GitHub Device Flow (só client ID). O `device_code` fica no servidor; o
  navegador recebe um apelido opaco.
- Allowlist nega por padrão e casa pelo **id numérico** do GitHub. Usuário cadastrado só
  pelo login fixa o id no primeiro acesso. Conta nova entra **sem** escopo.
- Escopos `tela:ação` (mesmo catálogo do Electron, curingas `*`, `tela`, `*:view`),
  conferidos **no servidor** em cada rota; recusa de escopo vai para a auditoria.
- Cookie `kyrios_sid` = id aleatório + HMAC-SHA256, HttpOnly e SameSite=Strict, conferido
  em tempo constante. A allowlist é relida a cada requisição: tirar alguém derruba a sessão na hora.
- Escrita exige mesma origem e `X-CSRF-Token` (HMAC da sessão).
- Limite por IP: 20 por 5 min em `/auth/*`, 600 por minuto no resto. IP só do socket
  (`X-Forwarded-For` seria do atacante).
- Cabeçalhos CSP (`default-src 'self'`), `X-Frame-Options` e `no-store`, também nos estáticos.
- Toda escrita, execução e recusa vai para a auditoria com autor, IP e resultado; nunca o corpo.
- Senha nunca sai nas respostas (campo `skip_serializing` + `hasPassword`). **Diferente do
  Electron**: pela web, mudar servidor/porta/usuário/caminho de rede de algo com senha guardada
  exige redigitar a senha (`retarget.rs`) — senão `backups:write` bastaria para mandar a senha
  guardada para outro host, por "testar conexão" ou pelo próximo backup.
- "Testar conexão/destino" e prévia/análise de retenção pedem `write` (no Electron bastava
  `view`): abrem conexão ou listam pasta a partir do servidor.
- Execução pedida pela web roda numa tarefa destacada: fechar o navegador não mata um backup no meio.

Rotas (`api.rs`, `live.rs`): tarefas, histórico, painel, cron, backups (e estatísticas),
retenção, sincronismo, logs, rede (Syncthing — quem autoriza dispositivo é a conta da sessão),
serviços NSSM e agendador, `/api/metrics` e `/api/metrics/history`, mais:

- **Execuções ao vivo** (`/api/runs/*`, leitura por polling): `runs:view` abre a barra e os
  selos, e cada execução só aparece com `<tela>:view` do tipo dela (lista filtrada, detalhe de
  outro tipo = 403 auditado). No Electron `runs:view` mostrava a saída de backup a quem só via
  tarefas. Sem `runs:view` a tela nem consulta (cada 403 iria para a auditoria a cada 2 s).
- **Calendário** (`calendar:view`): montado com as fontes e o passado já filtrados pelo tipo —
  totais e carga por hora não contam o que a conta não vê.
- **Conflito de agenda** (`POST`, ajuda do formulário): pede escrita em tarefas, backups,
  sincronismo ou retenção; calcula contra todos os itens (a sugestão não cai em cima de um
  backup invisível), mas nome/id/cron de tipo sem `view` saem em branco.
- **Rede fase 2**: instâncias (listar `view`, criar `write`, iniciar/parar `run`, remover
  `delete` — no Electron bastava `write`), compactar/restaurar/retomar pasta (`run`, em tarefa
  destacada), pré/pós e compactação (`write`; trocar a tarefa de pré/pós pede também
  `tasks:run`, porque decide o que o serviço executa a cada sincronismo).
- **Erro do navegador** (`/api/renderer-error`): qualquer conta logada, com CSRF, no log
  `renderer` com autor e IP, tamanho cortado como na janela.
- Executar backup e "ferramentas" pela web usam os caminhos configurados (antes, os padrões).

**Só na janela** (botão oculto na web por `isWeb`; o servidor responde `501 web.desktopOnly`
e audita se chamarem direto): alterar serviço NSSM e o próprio serviço, instalar o Syncthing e
atualizar (UAC; instalar pela rede seria execução como SYSTEM); caminho do
mysqldump/SqlPackage/7-Zip (o serviço executa o que estiver ali como LocalSystem —
`backups:write` viraria execução de qualquer programa); editor de script (grava arquivo que o
serviço executa); exportar/importar tarefas, perfis e histórico e exportar log (diálogo nativo
e arquivo no disco do servidor); "Procurar", "Mostrar no Explorer" e abrir pasta do backup
(abririam na tela do servidor); política de links (no navegador o link já abre fora); bandeja.
**Caminhos na web** são texto simples: autocompletar/validar listariam as pastas do servidor
para qualquer conta com escrita; o caminho é conferido de novo ao salvar e ao executar.
⚠️ `tasks:write`/`tasks:run` executa programa como a conta do serviço — a tela avisa.

**Métricas** (`metrics.rs`): o Electron usava CIM `Win32_PerfFormattedData_*` num PowerShell
porque nomes de contador são traduzidos. Aqui `sysinfo`, sem processo extra: CPU por PDH com
`PdhAddEnglishCounterW` (nome em inglês aceito em qualquer idioma), memória por
`GlobalMemoryStatusEx`, volumes e E/S por `GetDiskFreeSpaceExW`/`IOCTL_DISK_PERFORMANCE`, rede
por `GetIfTable2`. Amostra a cada 2 s, 30 min de histórico; começa no primeiro acesso ao monitor.
E/S de disco é a soma por volume (o Electron lia `PhysicalDisk(_Total)`).

**Frontend web**: o mesmo React, `npm run build:web` → `dist-web/` (`vite --mode web`). O
`client.ts` escolhe o transporte por `import.meta.env.MODE`: na web, `api/web.ts` (fetch, cookie,
CSRF); o ramo da janela e o backend de prévia nem entram no pacote. Login por Device Flow;
menu filtrado pelos escopos (Calendário com `calendar:view`); Configurações e ações de máquina
ocultas (lista acima); tela **Monitor** só na web. `npm run dev:web` repassa `/api` para um painel em 7600.
O servidor procura o build em `<pasta do executável>\web`. No release:
`--config '{"bundle":{"resources":{"../dist-web/":"web/"}}}'` depois de `npm run build:web`
(fora do `tauri.conf.json` porque o `tauri-build` exige a pasta existir até no `cargo check`).

Não medido num Windows real: métricas (`sysinfo`), o painel hospedado pelo serviço em sessão 0
e o recurso `web/` no instalador.

## Execuções ao vivo e arquivos

- **Execuções ao vivo** (`kyrios-core::runs`, porta `runRegistry.js`): tarefa, backup,
  sincronismo e retenção registram passos, progresso e saída em `live_runs` /
  `live_run_lines` (migração 9). No Electron era memória do processo; aqui quem executa
  costuma ser o serviço, e o banco (WAL) é o único canal entre os dois — então a janela
  lê de lá e mostra também o que o serviço está rodando. Gravação em lote a cada 0,5 s,
  sem transação, 2000 linhas × 2000 caracteres
  por execução, terminadas somem após 10 min. Linha só sai da fila depois de gravada (lote que
  falha volta no seguinte) e o `finish` espera o lote em curso em vez de abortar o laço — as
  últimas linhas, quase sempre o erro, não se perdem. Erro de banco depois de começar
  (trava, chave SSH) só sobe depois do `finish`: nada fica "rodando" até ser dado como abandonado. Processo que morre deixa de bater e a
  execução aparece como interrompida em 60 s (sem depender de PID). A tela consulta a
  cada 2 s (barra no rodapé, selos nas listas, uma consulta só) e o visualizador a cada
  0,7 s, só as linhas novas.
- **Caminhos** (`pathsuggest`): autocompletar e validar só leem listagens, até 40
  sugestões / 5000 entradas examinadas, fora do runtime e com prazo de 1,5 s (rede caída
  não trava a tela). "Procurar" abre o diálogo nativo **pelo comando** (`browse_*`): a
  janela não recebe permissão `dialog:*`.
- **Arquivo do backup**: a tela manda id do perfil + NOME do arquivo; o caminho é refeito
  da pasta do perfil (`backup::artifacts`: um segmento só, sem `:`, contenção por
  componente, link/junção recusado) e auditado.
- **Editor de script**: lê só `.ps1/.bat/.cmd` comuns, UTF-8, até 1 MB; grava só na pasta
  `scripts` com nome montado no backend (script de outra pasta vira cópia lá). `.ps1` com
  BOM (o PowerShell 5.1 lê sem BOM como ANSI), `.bat` sem BOM e com CRLF (LF quebra
  `goto`). O Electron lia e gravava qualquer caminho.
- **Links** (`src-tauri/src/links.rs`): navegação da janela só para a origem do app;
  fora dela, `http(s)` com host e `mailto` vão ao navegador do sistema, o resto é
  recusado com motivo. Janela nova o WebView já nega; a UI intercepta o clique. CSP com
  `object-src`/`frame-src 'none'`, `base-uri 'self'`, `form-action 'none'`; um teste
  impede permissões `opener/dialog/shell/fs` nas capabilities.

⚠️ Não medido num Windows real: diálogo nativo, Explorer (`reveal`/abrir pasta),
unidades e UNC no autocompletar, e o `ShellExecute` dos links.
## Agenda e dados

`crates/kyrios-core/src/schedule/` porta `calendarData.js` e `scheduleAdvisor.js`;
`transfer.rs` porta o exportar/importar do `main.js`.

- **Calendário** (tela própria no menu): tarefas, backups, sincronismos e retenção — no
  Electron só tarefas e backups. Passado pelos quatro históricos, futuro pelo `cron.rs`
  (`next_after`, não minuto a minuto), teto de 500 ocorrências por item com aviso de quais
  foram cortados, no máximo 62 dias por consulta, dia em data **local**. Visões mês, semana
  (só horas usadas), agenda e carga por hora; filtro por tipo; clicar abre a tela do item.
- **Conflito de agenda** no `CronField` de tarefa, backup, sincronismo e retenção: compara
  horários reais de disparo dos próximos 7 dias, ignora o item em edição (por tipo + id) e
  sugere mudar só o minuto. Sem o teto de 400 amostras do Electron, que fazia um cron por
  minuto "esquecer" a colisão das 02:00.
- **Criação rápida** (Tarefas): `cron | nome | script | [args] | [descrição]`, atalhos
  (`daily`, `02:30`…), argumentos com aspas; prévia linha a linha com o parser do Rust e
  colisões, inclusive entre linhas do próprio lote; cria só as válidas. Só `.ps1/.bat/.cmd/.exe`
  (o Electron aceitava `.py/.js/.sh`, que aqui falhariam no spawn).
- **Exportar/importar**: caminho escolhido no diálogo nativo aberto pelo Rust
  (`tauri-plugin-dialog`) — a janela nunca manda caminho de arquivo. Importação valida tudo
  pelo mesmo código do formulário e é **tudo ou nada**; itens entram com ids novos e
  **desativados**. Perfil de backup sai **sem senha nenhuma** (o Electron exportava a dos
  destinos em claro) e nenhuma senha é lida de arquivo. Lê também o JSON exportado pelo
  Electron. Histórico de tarefas em CSV (fórmulas neutralizadas) ou JSON. Tudo vai para a
  auditoria.

## Turso no lugar do SQLite?

**Sim, via libSQL** — e sem perder desempenho em escrita recorrente, desde que o banco
seja **local**:

- **libSQL local** (padrão aqui): é um fork do SQLite; um arquivo em `%ProgramData%`,
  mesma velocidade. Histórico, heartbeat de lease e métricas gravam nele.
- **Réplica embutida do Turso Cloud** (feature `turso-sync`, `DbConfig::TursoReplica`):
  leituras continuam locais, mas **cada escrita vai ao primário remoto** (latência de
  rede) e `sync()` traz as mudanças. Bom para consolidar várias máquinas num painel; ruim
  para o heartbeat de cada minuto.

Recomendação: manter o operacional (histórico, lease, métricas) no arquivo local e, quando
quisermos o painel multi-máquina, sincronizar só um banco/tabelas de "resumo" com o Turso.

## Limpeza de RAM

`crates/kyrios-core/src/memory/` (issue #7; não existe no Electron).

- **Quem limpa é o serviço** (LocalSystem): descartar as listas standby/modificada
  (`NtSetSystemInformation(SystemMemoryListInformation)`) exige `SeProfileSingleProcessPrivilege`,
  que a conta do usuário não tem. Com a janela dona do lease, nada roda. A janela e o painel web
  só configuram e pedem "Limpar agora" (`app_meta.memory_cleanup_request`, consumido numa
  transação no tique seguinte; vence em 10 min, para não limpar horas depois quando o serviço voltar).
- Passos, em ordem e cada um opcional: `EmptyWorkingSet` em cada processo fora da lista de
  exclusão (nome com ou sem `.exe`/caminho), lista modificada → disco, descartar a standby e
  combinar páginas (`SystemCombinePhysicalMemoryInformation`, Windows 10+). Processo protegido
  que não abre conta como "sem acesso", não como erro.
- Leitura por `GlobalMemoryStatusEx` (nunca `typeperf`); no Linux, `/proc/meminfo` só para a tela e testes.
- Gatilho por tempo (cron do agendador) ou por consumo: uso ≥ limite por N s seguidos (amostra a
  cada tique de 15 s), intervalo mínimo desde a última limpeza de qualquer gatilho (lido do
  histórico) e **histerese**: depois de disparar, só rearma abaixo de `limite − histerese` — uma
  limpeza que não baixa o uso não vira laço. Lógica pura em `memory/trigger.rs`, testada.
- **Agendada: no mínimo 15 min entre limpezas.** A validação recusa cron que dispare mais perto
  que isso em qualquer ponto do ano (varre um ano bissexto, minuto a minuto), e o agendador ainda
  pula o disparo se a última limpeza, de qualquer gatilho, começou há menos de 15 min. Descartar a
  standby obriga o Windows a reler do disco o que estava em cache; com cron a cada minuto, quem tem
  `memory:write` no painel deixaria a máquina lenta.
- Configuração em `app_meta.memory_cleanup`; histórico (gatilho, disponível antes/depois,
  duração, processos, erros) em `memory_history` (migração 11) e nas execuções ao vivo (`memory`).
- Painel web: `/api/memory/*` com escopos `memory:view|write|run`, auditados.
- Backport para o Electron: não feito — lá a GUI e o serviço NSSM rodam o mesmo Node, e a
  limpeza das listas pediria um binário nativo extra só para isso.

⚠️ Chamadas Win32/NT compiladas (`cargo check --target x86_64-pc-windows-gnu`), não medidas num Windows real.

## CLI

[Issue #9](https://github.com/L1NDS0N/KyriosKronou/issues/9). Lógica no crate `kyrios-cli`
(sem Tauri); o ponto de entrada é o binário do serviço, que já vai no instalador:

```bash
kyrios-chronos-service cli summary                      # resumo do painel
kyrios-chronos-service cli tasks list --json            # tarefas (também backups, syncs, retention)
kyrios-chronos-service cli history --kind backups --since 2026-12-01 --status error --csv -o falhas.csv
kyrios-chronos-service cli logs --kind audit --follow   # JSON-lines de %ProgramData%\KyriosChronos\logs
kyrios-chronos-service cli watch                        # execuções em andamento (watch <runId> = saída ao vivo)
kyrios-chronos-service cli scheduler                    # dono do lease e pedidos pendentes
kyrios-chronos-service cli tasks run "Backup diário" --follow
kyrios-chronos-service cli syncs create --from-file perfil.json   # mesmo JSON da tela (`-` = stdin)
kyrios-chronos-service cli backups disable Banco
kyrios-chronos-service cli tasks delete <id> --yes
```

- Com o serviço de pé, roda dentro dele, com a conta que o Windows informa (veja "Usar o serviço
  sem acesso à pasta"); sem serviço, abre o banco direto, e a conta precisa estar liberada na pasta.
- Alvo por ID ou nome exato (sem diferenciar maiúsculas); nome repetido exige o ID.
- `--json` em todo comando (erros também, na saída padrão: `{"error":{code,message,exit}}`);
  `watch`/`logs --follow` saem em uma linha JSON por evento. `--lang pt-BR|en` (padrão:
  `KYRIOS_LANG`/`LANG`, senão pt-BR). A ajuda (`--help`) está só em pt-BR.
- **Executar agora não executa na CLI nem toma o lease**: grava um pedido em `run_requests`
  (migração 12, `kyrios-core::requests`) que o dono do lease (serviço ou janela) consome no
  tique seguinte (até 15 s), pelo mesmo `FireGuard` do cron — alvo já rodando lá vira `busy`,
  nunca uma segunda cópia. Sem dono vivo a CLI recusa (código 4); pedido não consumido vence em
  5 min. Pedido repetido para o mesmo alvo devolve o pendente. `--wait`/`--follow` acompanham
  o pedido e a execução ao vivo.
- Criar/editar/remover/ligar passam pela validação dos repositórios do núcleo. Toda mutação e
  todo pedido vão para a auditoria com `via=cli`, `actor` (usuário do Windows, `DOMÍNIO\usuário`)
  e resultado; nunca o corpo do JSON. Senha nunca sai (nem em `--json`); dos serviços NSSM sai só
  `hasParameters`, não a linha de argumentos.
- Os textos de erro do núcleo continuam em pt-BR; o `code` é o mesmo da janela.

| Código | Significado |
|---|---|
| 0 | ok |
| 1 | erro inesperado (banco, disco) |
| 2 | uso inválido: argumento, JSON de entrada, validação (cron, campo obrigatório), nome ambíguo |
| 3 | não encontrado |
| 4 | recusado: sem agendador vivo, alvo em execução, `delete` sem `--yes`, regra do núcleo (destino dentro da origem…), NSSM ausente, conta sem permissão |
| 5 | `run --wait`: terminou sem sucesso (erro, parcial, timeout) |
| 6 | `run --wait`: tempo de espera esgotado (o pedido continua) |

Da issue #9 **ficou de fora**: alterar serviços NSSM pela CLI (exige elevação; a janela faz
pelo UAC), métricas do sistema (o painel web tem `/api/metrics`) e um executável próprio
`kyrios-chronos.exe` (hoje é `kyrios-chronos-service cli`).

A troca de permissões, o serviço na sessão 0, o canal local com outra conta, a janela nos dois modos
e o instalador (novo, por cima, no lugar do Electron) são medidos num Windows real pelo job manual
`instalacao` de `.github/workflows/tauri.yml` (`scripts/windows-e2e.ps1`). O roteiro cria contas e
apaga a pasta de dados: só rode em máquina descartável. O runner não cobre UAC nem reinício da máquina.

## Paridade com o Electron

- [x] Casca visual (tema Lunar Dark, titlebar própria, menu lateral, topo)
- [x] Painel (estatísticas + histórico recente)
- [x] Tarefas: criar, editar, excluir, habilitar, executar agora, busca, prévia do cron
- [x] Histórico
- [x] Execuções ao vivo (barra de status, visualizador, selos), também das que o serviço executa
- [x] Seletor de arquivo/pasta, autocompletar e validação de caminho
- [x] Abrir arquivo/pasta do backup pelo histórico; estatísticas do histórico de backup
- [x] Editor de script (pasta de scripts)
- [x] Política de links (navegador do sistema, navegação restrita ao app)
- [x] Calendário (tarefas, backups, sincronismos, retenção; mês/semana/agenda/carga)
- [x] Aviso de conflito de agenda e sugestão de horário livre; criação rápida de tarefas em lote
- [x] Exportar/importar tarefas e perfis de backup (lê o JSON do Electron); exportar histórico
- [x] Agendador por minuto + eventos de execução para a janela
- [x] Lease GUI × serviço (no banco, transação `IMMEDIATE` em conexão própria) e serviço Windows nativo (`kyrios-chronos-service`)
- [ ] Serviço: validar instalação/UAC num Windows real e no instalador NSIS
- [x] Backups: MySQL/MariaDB (`--defaults-file` UTF-8, testado contra MariaDB real com senha não-ASCII), SQL Server `.bak` (TDS nativo) e `.bacpac` (SqlPackage), `.zip` nativo / `.7z`, agendamento, histórico, senha cifrada
- [x] Uploads de backup: FTP/FTPS, SFTP (chave fixada) e pasta de rede, sem senha em linha de comando (testados contra servidores reais)
- [x] Retenção: políticas, análise da pasta com sugestão, prévia, agenda, histórico
- [x] Sincronismo: local, rede, FTP/FTPS, SFTP; incremental/completo, espelho, exclusões, limpeza do destino, agenda e gatilho por tarefa, simulação
- [x] Sincronismo: vigiar a pasta
- [x] Rede (Syncthing): daemon, métricas, pastas (tipo, avançado, versionamento, filtros), dispositivos com autorização GitHub
- [x] Rede: instâncias, pré/pós-sincronismo, compressão (sem os dois bugs de perda de dados do Electron), instalação pelo Chocolatey (`choco.exe` com dono/ACL de admin, sem `PATH`; falta medir no Windows)
- [x] Caminho do mysqldump/SqlPackage/7-Zip e erros da janela no log (`renderer-error`)
- [x] Logs: arquivo compartilhado GUI × serviço, abas logs/erros/auditoria, filtros, exportação
- [x] Serviços NSSM: listar, criar, editar, iniciar/parar/reiniciar, remover (UAC; processo elevado só roda `nssm.exe` com dono/ACL de admin)
- [x] Bandeja (menu, fechar para a bandeja, iniciar com o Windows)
- [x] Atualização automática (cliente, guardas, `latest.json`, workflow manual `tauri-release.yml`) — falta a chave de assinatura
- [x] Painel web: rotas com escopo/CSRF/auditoria, login Device Flow, allowlist por id (importada do Electron), monitor de recursos, tela Acesso web, frontend React (`build:web`)
- [x] Painel web: execuções ao vivo, calendário, conflito de agenda, estatísticas de backup e Rede fase 2 (filtrados pelo tipo); o que é da máquina oculto na web
- [ ] Painel web: validar num Windows real (serviço em sessão 0, métricas); `dist-web` já entra no `tauri-release.yml`
- [x] Substituir o Electron no instalador e importar tarefas/histórico (JSON → libSQL)
- [x] Importar perfis e histórico de backup
- [x] Importar perfis e histórico de retenção
- [x] Importar perfis e histórico de sincronismo
- [x] CLI ([issue #9](https://github.com/L1NDS0N/KyriosKronou/issues/9)): relatórios, exportação, `watch`, `logs --follow`, CRUD e "executar agora" pelo dono do lease — falta NSSM (mutação), métricas e medir no Windows
- [x] Limpeza de RAM por tempo/consumo (pelo serviço; [issue #7](https://github.com/L1NDS0N/KyriosKronou/issues/7)) — falta medir num Windows real
