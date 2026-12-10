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
| Perfis de backup/sincronismo/retenção são contados e o Painel avisa que ainda não rodam | `LegacyNotice.tsx` |

Versão `2.0.0`: substitui o 1.x; um número menor apareceria como downgrade.

> ⚠️ Enquanto Backups, Sincronismo e Retenção não forem portados, **publicar este
> instalador para quem usa esses recursos faz eles pararem de rodar** (os perfis ficam
> salvos, mas nada os executa). O aviso no Painel existe para isso não passar calado,
> mas a liberação ampla deveria esperar a paridade.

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
- [ ] Backups (MySQL via `--defaults-file` UTF-8, SQL Server), Retenção, Sincronismo (Syncthing), Rede
- [ ] Serviços Windows / NSSM, Logs, Configurações, bandeja, atualização automática
- [ ] Painel web (login GitHub Device Flow, allowlist, auditoria)
- [x] Substituir o Electron no instalador e importar tarefas/histórico (JSON → libSQL)
- [ ] Importar perfis de backup/sincronismo/retenção (junto com cada tela)
- [ ] Limpeza de RAM por tempo/consumo — [issue #7](https://github.com/L1NDS0N/KyriosKronou/issues/7)
