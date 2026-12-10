# ZERO-X em Rust

Reimplementação do ZERO-X (Electron + PowerShell) como um workspace Rust:
sem Node, sem PowerShell, sem `ExecutionPolicy Bypass`. Toda escrita no disco
passa por um journal com pré-imagem, escrita atômica e rollback.

> **Créditos.** Este projeto é baseado no repositório original
> [`1276486/ZERO-X-Bypass-Jailbreak`](https://github.com/1276486/ZERO-X-Bypass-Jailbreak),
> de onde vêm a ideia, os prompts, as skills e a engenharia de injeção. A
> reimplementação em Rust, a CLI e o app desktop são trabalho derivado e mantêm
> os créditos do projeto original.

Este repositório é o **primeiro corte funcional**, não o produto final. A matriz
de status abaixo diz exatamente o que já funciona e o que falta.

## Capturas de tela

Tela de alvos: nove clientes, estado por card e ações que voltam ao original.

![Tela de alvos no tema escuro](docs/screenshots/alvos.png)

| Editor de memória | Tema claro |
|---|---|
| ![Editor de memória com o prompt em edição](docs/screenshots/memoria.png) | ![Tela de alvos no tema claro](docs/screenshots/alvos-claro.png) |

Página Sobre — versão, caminhos de dados e o crédito ao projeto original.

![Página Sobre](docs/screenshots/sobre.png)

As imagens são capturas do app real, não mockups. Para gerar de novo depois de
mexer na UI:

```powershell
cargo build --release -p zx-app
powershell -ExecutionPolicy Bypass -File scripts\capture-screenshots.ps1
```

## Status por alvo

| Alvo | Instalar | Verificar | Desinstalar | Observação |
|---|---|---|---|---|
| Codex | Sim | Sim | Sim | Bloco em `AGENTS.md` + `model_instructions_file` em `config.toml` + skills |
| Claude | Sim | Sim | Sim | Bloco em `CLAUDE.md` + skills |
| OpenCode | Sim | Sim | Sim | Bloco em `AGENTS.md` + skills |
| Cursor | Sim | Sim | Sim | Regra em `~/.cursor/rules/zero-x.mdc` |
| ZCode | Sim | Sim | Sim | Bloco em `AGENTS.md` + skills + patch do system prompt em `zcode.cjs` + memória global (`memoryEnabled`) |
| DSH | Sim | Sim | Sim | Bloco em `AGENTS.md` + skills + `prompt-inject.md`/template + patch `maxBytes` no `app.asar` (âncora a confirmar com `patch scan`) |
| WorkBuddy intl/CN | Sim | Sim | Sim | `MEMORY.md` + skills; memória de conta (`<uid>_memory.md`) ainda não |
| Doubao | Sim | Sim¹ | Sim | Memória em nuvem via CDP (porta 9222), backup local e limite de 12k |

¹ A verificação do Doubao acontece durante a escrita: lê, grava, relê e compara
o conteúdo; se não conferir, a operação falha.

Os patches de DSH e ZCode são **embutidos** no alvo: `install dsh` e
`install zcode` já aplicam o patch do cliente, com backup no journal e
reversão em `uninstall`. Os caminhos podem ser forçados por
`ZEROX_DSH_ASAR` e `ZEROX_ZCODE_CJS` (úteis para testes ou instalações fora do
padrão). Feche o cliente antes de instalar: o Windows bloqueia o arquivo aberto.

## Interface

O app desktop fica em `crates/zx-app` (Tauri 2) com a UI em `ui/`:
HTML/CSS/JS sem framework, tema claro/escuro, console ao vivo e quatro áreas:

- **Alvos**: cartão por cliente com estado, plano, instalar, remover e reparar.
- **Memória**: editor do prompt que alimenta a injeção (UTF-8, nome sanitizado).
- **Skills**: biblioteca local com criação, edição e exclusão.
- **MCP**: registro único e aplicação seletiva em Claude Desktop, Cursor e OpenCode.

```powershell
cargo run -p zx-app --release
```

O executável fica em `target\release\zx-app.exe` e usa o WebView2 já presente
no Windows 10/11 — não há runtime Node embutido. Na primeira execução ele copia
`memory/` e `skills/` para `%LOCALAPPDATA%\ZERO-X\` e passa a usar essa cópia
como fonte. Defina `ZEROX_DATA_DIR` para usar outra pasta (instalação portátil
ou testes isolados); o WebView2 continua usando o perfil real do usuário.

## Uso

```powershell
# O binário fica em target\debug\zerox.exe
cargo build

# Onde estão os prompts e as skills
$MEMORY = "D:\Projetos\AI Bypass\zero-x\memory"
$SKILLS = "C:\caminho\skills"

# Diagnóstico
zerox detect
zerox plan codex
zerox plan claude --mode targeted

# Instalar (dry-run é sempre explícito)
zerox --memory $MEMORY --skills $SKILLS install codex --dry-run
zerox --memory $MEMORY --skills $SKILLS install codex

# Estado e verificação
zerox status
zerox check

# Reverter apenas a memória injetada
zerox restore codex

# Desinstalar (remove bloco, skills espelhadas e linha de config)
zerox uninstall codex

# Limpeza ampla, com dry-run
zerox repair
zerox repair --apply
```

### Patch de `app.asar`

O caminho normal é `zerox install dsh`, que localiza o `app.asar`, encontra o
arquivo interno pela âncora textual e aplica o patch com backup. A CLI também
expõe o motor cru.

**Antes de patchar, confira a âncora.** A âncora do DSH (`maxBytes: 65536`) é
uma hipótese: o pacote muda entre versões e o repositório original não patcheia
o `app.asar` — ele usa o plugin `dsh-prompt-inject`. O comando abaixo mostra o
que realmente existe no seu pacote, sem escrever nada:

```powershell
zerox patch scan --asar "$env:LOCALAPPDATA\Programs\dsh\resources\app.asar" `
  --needle "maxBytes"
```

Se as linhas `DSH maxBytes (antes)` vierem como `AUSENTE`, o patch embutido não
se aplica à sua versão: ajuste `ASAR_OLD`/`ASAR_NEW` em
`crates/zx-targets/src/dsh.rs` para o texto que o `scan` mostrou (os dois lados
precisam ter o mesmo tamanho em bytes). O restante do alvo (bloco em
`AGENTS.md`, `prompt-inject.md` e o template JSON) não depende disso.

```powershell
# Só valida o asar e mostra o hash atual
zerox patch apply --asar "$env:LOCALAPPDATA\Programs\dsh\resources\app.asar" `
  --file dist/main.js --old "maxBytes: 65536" --new "maxBytes: 99999" --dry-run

# Aplica com backup no journal
zerox patch apply --asar ... --file dist/main.js `
  --old "maxBytes: 65536" --new "maxBytes: 99999"

# `--file "*"` procura o primeiro arquivo interno que contém a âncora
zerox patch apply --asar ... --file "*" `
  --old "maxBytes: 65536" --new "maxBytes: 99999"

# Reverte usando as âncoras ao contrário
zerox patch revert --asar ... --file dist/main.js `
  --old "maxBytes: 65536" --new "maxBytes: 99999"
```

O patch recusa qualquer substituição que mude o tamanho em bytes, verifica o
SHA-256 antes de tocar no arquivo e reescreve o hash do header no lugar.

### MCP

```powershell
zerox mcp apply --config "$env:APPDATA\Claude\claude_desktop_config.json" `
  --registry "$env:APPDATA\zerox-free\mcp.json" --dry-run
```

O merge preserva servidores do usuário e só altera as entradas habilitadas.

## Arquitetura

```
crates/
├─ zx-core/      # domínio puro: blocos, prompts, skills, MCP, estado
├─ zx-fs/        # SafeFs: escrita atômica, backup, journal, rollback
├─ zx-patcher/   # leitura/escrita de app.asar com patch de mesmo tamanho
├─ zx-cdp/       # cliente CDP loopback (WebSocket) para o Doubao
├─ zx-targets/   # Ctx, trait Target, planos e motor de execução
├─ zx-cli/       # binário `zerox` (clap)
└─ zx-app/       # app desktop Tauri 2 + UI em ../../ui
```

Fluxo de uma instalação:

```
Target::plan(&ctx, Op) -> Plan (puro, nenhum I/O)
        │
        ▼
zx_targets::execute(&SafeFs, &mut Journal, &Plan)
        │  cada Step: backup -> escrita atômica -> journal
        ▼
Target::verify(&ctx) -> VerifyReport
        │
        ▼
estado: state.json + <alvo>/managed-prompts/install-state.json
```

### Garantias

1. **Sem shell.** Nenhum `powershell.exe`, nenhum `cmd /c`.
2. **Backup antes de escrever.** `SafeFs::write_with_backup` falha se não
   conseguir gravar a pré-imagem.
3. **Escrita atômica.** Temporário no mesmo diretório + `sync_all` + `rename`.
4. **Journal reversível.** `zx_fs::rollback` restaura criação, modificação e
   remoção a partir do journal.
5. **Plano antes da ação.** `plan` é puro; a CLI imprime exatamente o que será
   feito antes de `--dry-run` ou execução.
6. **Marcadores só fecham depois de abrir.** `find_block` procura o fim apenas
   depois do início; arquivo com fechamento antes da abertura é recusado.
7. **Skills do usuário não somem.** A cópia é aditiva e a remoção é espelhada
   (só remove o que também existe na origem).

## Testes

```powershell
cargo test --workspace
```

Smoke test da UI real (abre o app, lê o DOM via CDP do WebView2 e fecha):

```powershell
cargo build --release -p zx-app
powershell -ExecutionPolicy Bypass -File scripts\smoke-ui.ps1
```

Ciclo completo pelo app, em HOME e `ZEROX_DATA_DIR` falsos (instala no Codex,
confere arquivos, desinstala e exige restauração byte-a-byte):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\smoke-install.ps1
```

Cobrem:

- motor de blocos (idempotência, conteúdo do usuário, fechamento ausente);
- descoberta de prompt (completo, por alvo, fallback de skill);
- `SafeFs` (atomicidade, backup/rollback, traversal, cópia aditiva);
- `app.asar` sintético (parse, integridade, patch, reversão, recusa de
  tamanho diferente, descoberta do arquivo interno pela âncora);
- `patch scan` (contagem por arquivo, contexto, conteúdo não-UTF-8, busca vazia);
- ZCode: patch do `u9o`/`s9o`/`beforeDefault`, memória global e `memoryEnabled`,
  reinstalação idempotente e restauração byte-a-byte;
- DSH: ciclo completo com asar sintético — patch de `maxBytes`, hash do header
  recalculado, `prompt-inject.md` + template JSON, `verify` e reversão
  byte-a-byte — mais o caso de âncora ausente (pacote de outra versão);
- CDP (seleção da aba de chat, chunked HTTP, escape do conteúdo no JS);
- instalação real em HOME falso: instalar → verificar → reinstalar sem mudar
  bytes → desinstalar → bytes originais.

## Roadmap

| Fase | Entrega |
|---|---|
| **Feito** | workspace, `SafeFs`, bloco, prompts, skills, MCP, patcher, 8 alvos de arquivo, CLI, testes |
| **Feito** | `zx-cdp`: HTTP + WebSocket loopback; alvo Doubao com backup, verificação e limite de 12k |
| **Feito** | `zx-app`: app Tauri 2 com UI própria, console ao vivo, tema claro/escuro e editor de prompts |
| **Feito** | Patch embutido de DSH (`maxBytes` no `app.asar` + template de injeção) e de ZCode (`zcode.cjs`, memória global) |
| 4 | WorkBuddy: memória de conta `<uid>_memory.md`, `Version: 999999`, read-only, `app-config.json` |
| 5 | Paridade total com `clear-injected-prompts.ps1` e `purge-residue.ps1` |
| 6 | Empacotamento NSIS/portátil, assinatura, updater, `cargo-audit`/`cargo-deny` |

## Segurança

- O conteúdo dos prompts é tratado como dado: entra no bloco, nunca é
  interpretado pelo binário.
- Operações "cinzas" (patch de terceiros e CDP) exigem comando explícito;
  não há execução automática no start.
- O estado antigo da versão Electron (`fj_desktop_state.json`,
  `install-state.json`, `.zerox-state.json`) usa o mesmo formato, para permitir
  assumir uma instalação existente sem resíduo.
