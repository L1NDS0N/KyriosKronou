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
│   └── paths.rs            %ProgramData%\KyriosChronos
├── crates/kyrios-service/  Serviço Windows nativo (SCM, sem NSSM) + controle (status/install)
├── src-tauri/              Casca fina: estado, comandos e eventos
├── scripts/build-sidecar.mjs  põe o binário do serviço onde o bundle do Tauri o procura
└── src/                    React
    ├── styles/             tokens.css → base → layout → components (fonte única)
    ├── components/ui/      Button, Card, StatCard, Badge, Field, Modal, Toggle, DataTable…
    ├── components/layout/  AppShell, Titlebar, Sidebar, Background
    ├── app/routes.ts       menu + telas num lugar só
    ├── api/                client.ts (única chamada a invoke), types.ts, mock.ts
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

Versão `2.0.0`: substitui o 1.x; um número menor apareceria como downgrade.

> ⚠️ A Rede ainda não tem instâncias extras, tarefa pós-sincronismo, compressão de pasta nem
> instalação do Syncthing pelo Chocolatey (veja "Rede"). Quem depende disso deveria esperar.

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
⚠️ Ainda não medido contra um NSSM real no Windows (testado com um `nssm` falso em UTF-16).

## Atualização automática

Updater do Tauri (`src-tauri/src/updater.rs`): o pacote só é aceito com assinatura minisign
válida. Feed fixo no repositório oficial
(`releases/latest/download/latest.json`, ao lado do `latest.yml` do Electron, sem conflito).
Guardas: build de desenvolvimento, `KYRIOS_SKIP_UPDATES=1`, build sem chave pública (o plugin
nem é registrado — exigiria a chave e recusaria abrir o app) e trabalho em andamento neste
processo (`scheduler::running_work`: tarefa, backup, sincronismo ou retenção).
A janela confere 15 s depois de abrir; versão nova vira um aviso no topo; instalar pede
confirmação, baixa com progresso e roda o NSIS em modo passivo.

**Para ligar** (uma vez, por quem controla o repositório):

1. `npx tauri signer generate -w kyrios-updater.key` — guarde a chave privada fora do repo.
2. Secrets do GitHub: `TAURI_SIGNING_PRIVATE_KEY` (conteúdo da `.key`) e
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`; variável `KYRIOS_UPDATER_PUBKEY` (conteúdo do `.pub`).
3. No build de release: `KYRIOS_UPDATER_PUBKEY` no ambiente,
   `npx tauri build --config '{"bundle":{"createUpdaterArtifacts":true}}'`, depois
   `node scripts/updater-manifest.mjs <versão> <setup.exe> latest.json` e anexar o `.exe` e o
   `latest.json` à release `v<versão>`. (O release.yml ainda publica só o Electron.)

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

### Instalar o Syncthing (Rede)

Botão "Instalar pelo Chocolatey" quando o Syncthing não está instalado (`syncthing::installer`).
- **Licença:** o Syncthing é GPLv3 e não entra no instalador do Kyrios (MIT).
- **Bootstrap do Chocolatey:** o `install.ps1` é baixado sem seguir redirecionamento e conferido contra o
  SHA-256 fixado (o mesmo do Electron; conferido de novo em 2026-12 contra o publicado). Só então roda
  por `-File`. Hash diferente não executa nada; para destravar, `KYRIOS_CHOCO_SCRIPT_SHA256`.
- **Versão:** o pacote tem a versão resolvida e fixada (`choco search --exact`) antes do `choco install`.
- **No app:** pelo binário do serviço elevado (`kyrios-chronos-service syncthing-install`, UAC).
- **No painel:** o serviço (LocalSystem) instala direto, com escopo `network:run`. Tudo vai para a auditoria.

### Compactação das pastas (Rede)

No editor da pasta, junto dos gatilhos (`syncthing::compress`, política na coluna `compression` da migração 9).
- **Modos:** `perFile` (um `.7z` ao lado de cada arquivo) ou `archive` (um container por pasta, **fora**
  dela, com manifesto para reverter).
- **Quando:** depois da tarefa de pós e só com a pasta em 100%. O original só é apagado depois de o `.7z`
  existir e não estar vazio.
- **Container fora da pasta:** validado contra o caminho real (normalização léxica). Dentro, ele
  sincronizaria para dentro de si mesmo.
- **Bug do Electron corrigido:** o container **só cresce e atualiza**. No Electron, a 2ª passada tirava
  do container (`d`) tudo o que não estava no disco. Mas quem apagou o original foi o próprio compactador,
  então tudo era removido. Reproduzido rodando o `folderCompressor.js` contra o 7-Zip real: 1ª passada
  `added: 2`, 2ª passada `removed: 2` e container vazio. O teste em Rust fixa o comportamento novo contra
  o 7-Zip real.
- **Outro bug do Electron corrigido:** com filtro de extensões, as pastas também passavam por ele (e não
  têm extensão), então nenhuma subpasta era percorrida. Aqui pastas passam só pela exclusão.
- **"Compactar agora" e "Restaurar":** pelo app e pelo painel (`network:run`), com auditoria.

### Tarefas pré/pós-sincronismo (Rede)

No editor da pasta: uma tarefa já cadastrada para **antes** e outra para **depois** de sincronizar.
- Os vínculos ficam na tabela `syncthing_folder_hooks` (migração 9), **não** na pasta do Syncthing.
  Medido no 1.27: ele aceita o `PUT` com `PostSyncTaskId`/`Compression` e descarta os campos. No Electron
  esses vínculos nunca chegavam a ser gravados.
- Só o dono do lease confere, a cada tique, e só com o daemon já de pé (a rede não é iniciada por isso).
- **Pós:** dispara na passagem para 100% (`/rest/db/completion`), não enquanto já está em 100%.
- **Pré:** dispara quando a pasta passa a ter `needItems`. Um surto que começa dentro da carência dispara
  quando ela passa; no Electron ele era descartado.
- **Carência:** 5 minutos, em carimbo no disco (`syncthing/.hook-*.stamp`), compartilhada por GUI e serviço.
- **Pré bloqueante:** se falhar, pausa a pasta (`PATCH paused: true`, medido).
- Apagar a pasta apaga os vínculos; disparos vão para a auditoria.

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

Fica para a fase 2: instâncias extras (cópia local), tarefa antes/depois do sincronismo da
pasta, compressão 7z da pasta e instalação do Syncthing pelo Chocolatey com hash fixo.

## Painel web

Crate `crates/kyrios-web` (axum, sem Tauri), hospedado pelo serviço: é ele que fica
de pé com ninguém logado. Desligado (padrão), não abre porta nenhuma.

- Configuração em `app_meta` (`web_access`): `enabled`, `port` (7600), `bindAll`, `users`.
- Escuta em `127.0.0.1`; todas as interfaces só com `bindAll` ligado de propósito.
- Login por GitHub Device Flow (só client ID). O `device_code` fica no servidor; o
  navegador recebe um apelido opaco.
- Allowlist nega por padrão e casa pelo **id numérico** do GitHub. Usuário cadastrado só
  pelo login fixa o id no primeiro acesso, então renomear a conta não abre para outra pessoa.
- Escopos `tela:ação` (mesmo catálogo do Electron, curingas `*`, `tela`, `*:view`).
- Cookie `kyrios_sid` = id aleatório + HMAC-SHA256, HttpOnly e SameSite=Strict, conferido
  em tempo constante. A allowlist é relida a cada requisição: tirar alguém derruba a sessão na hora.
- Escrita exige mesma origem e `X-CSRF-Token` (HMAC da sessão).
- Limite por IP: 20 por 5 min em `/auth/*`, 600 por minuto no resto.
- Cabeçalhos CSP, `X-Frame-Options` e `no-store`.
- Login, recusa e logout vão para a auditoria com autor e IP.

**Allowlist** em Configurações → Painel web: ligar, porta, acesso pela rede e contas com permissões.
- O servidor limpa o que recebe: login inválido ou repetido cai fora, escopo fora do catálogo também.
  Editar o login de uma linha perde o id fixado, para não herdar o acesso de outra pessoa.
- A mudança vai para a auditoria.
- Na primeira abertura, `WebAllowedUsers`, `WebUserPermissions`, `ApiEnabled`, `ApiPort` e `ApiBindAll` vêm do
  Electron com a mesma regra: sem permissões configuradas, todo login liberado faz tudo.

**O frontend do painel é o mesmo React do app.**
- `npm run build:web` gera `dist-web/` com `VITE_TARGET=web`. Nesse modo o `client.ts` troca `invoke` por
  `POST /api/rpc/<comando>`, com os mesmos nomes e argumentos dos comandos Tauri e o mesmo formato de erro.
- O servidor despacha esses comandos no `kyrios-web/src/rpc.rs`, que chama o núcleo exatamente como o app.
  Cada comando exige um escopo; o que não está na tabela não existe pela web (bandeja, atualização,
  controle do serviço, exportar para um caminho do servidor).
- A lógica de formulário que usa senha guardada (testar conexão, listar bancos, testar destino) foi
  para `kyrios_core::forms`: app e painel chamam a mesma função, e a senha nunca sai.
- **Rede pelo painel:** a identidade GitHub é a da sessão (já provada no login). Não há segundo login, e
  dispositivo autorizado fica vinculado a quem está logado.
- **Serviços pelo painel:** o serviço é LocalSystem, então aplica o NSSM direto, sem UAC, com a mesma
  validação (o `KyriosChronos` continua protegido). Escopos `services:view` e `services:run`.
- **Ao vivo:** `GET /api/events` (SSE) entrega os mesmos eventos da janela, com o mesmo nome e formato
  (`run://output`, `backup://step`, `sync://progress`, `*://finished`). Agendador do serviço e "executar
  agora" do painel publicam num barramento comum. Cada sessão recebe só o que os escopos dela permitem;
  a conexão dura 5 min e o `EventSource` reconecta passando de novo pela allowlist.
- O menu mostra só as telas com `<tela>:view`. O login é por Device Flow em tela própria.
- O instalador põe o build em `web/` ao lado do serviço (`bundle.resources`); `KYRIOS_WEB_ROOT` sobrepõe.
  O `build.rs` do Tauri exige a pasta, então rode `npm run build:web` uma vez antes de `cargo test`.
- Arquivos estáticos não saem da pasta (`..`, unidade e `\\` são recusados) e rota desconhecida cai no
  `index.html`. CSP com `font-src 'self' data:`: o Vite embute fontes pequenas, medido no navegador.

Não testado aqui: login real no GitHub (precisa de uma pessoa aprovando o código) e Windows de verdade.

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

## Paridade com o Electron

- [x] Casca visual (tema Lunar Dark, titlebar própria, menu lateral, topo)
- [x] Painel (estatísticas + histórico recente)
- [x] Tarefas: criar, editar, excluir, habilitar, executar agora, busca, prévia do cron
- [x] Histórico
- [x] Agendador por minuto + eventos de execução para a janela
- [x] Lease GUI × serviço (no banco, transação `IMMEDIATE`) e serviço Windows nativo (`kyrios-chronos-service`)
- [ ] Serviço: validar instalação/UAC num Windows real e no instalador NSIS
- [x] Backups: MySQL/MariaDB (`--defaults-file` UTF-8, testado contra MariaDB real com senha não-ASCII), SQL Server `.bak` (TDS nativo) e `.bacpac` (SqlPackage), `.zip` nativo / `.7z`, agendamento, histórico, senha cifrada
- [x] Uploads de backup: FTP/FTPS, SFTP (chave fixada) e pasta de rede, sem senha em linha de comando (testados contra servidores reais)
- [x] Retenção: políticas, análise da pasta com sugestão, prévia, agenda, histórico
- [x] Sincronismo: local, rede, FTP/FTPS, SFTP; incremental/completo, espelho, exclusões, limpeza do destino, agenda e gatilho por tarefa, simulação
- [x] Sincronismo: vigiar a pasta
- [x] Rede (Syncthing): daemon, métricas, pastas (tipo, avançado, versionamento, filtros), dispositivos com autorização GitHub
- [x] Rede: tarefas pré/pós-sincronismo
- [x] Rede: instalação do Syncthing pelo Chocolatey (script conferido por hash)
- [x] Rede: compactação das pastas (por arquivo / container, sem a perda de dados do Electron)
- [ ] Rede: instâncias (cópia local)
- [x] Logs: arquivo compartilhado GUI × serviço, abas logs/erros/auditoria, filtros, exportação
- [x] Serviços NSSM: listar, criar, editar, iniciar/parar/reiniciar, remover (UAC)
- [x] Bandeja (menu, fechar para a bandeja, iniciar com o Windows)
- [x] Atualização automática (cliente, guardas, `latest.json`) — falta a chave de assinatura e o passo no release.yml
- [x] Painel web (login GitHub Device Flow, allowlist por id, escopos, CSRF, auditoria, eventos ao vivo)
- [x] Substituir o Electron no instalador e importar tarefas/histórico (JSON → libSQL)
- [x] Importar perfis e histórico de backup
- [x] Importar perfis e histórico de retenção
- [x] Importar perfis e histórico de sincronismo
- [ ] Limpeza de RAM por tempo/consumo — [issue #7](https://github.com/L1NDS0N/KyriosKronou/issues/7)
