//! CLI headless do ZERO-X: paridade com os scripts PowerShell originais,
//! sem shell e sem `ExecutionPolicy Bypass`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use zx_core::{AppState, InjectMode, McpServer, TargetId};
use zx_fs::SafeFs;
use zx_patcher::{Anchor, Asar, PatchSpec};
use zx_targets::{execute, find_target, known_targets, Ctx, Op, Plan, Step, Target};

#[derive(Parser)]
#[command(
    name = "zerox",
    version,
    about = "ZERO-X em Rust: injeção de prompts com journal, backup e dry-run",
    long_about = None
)]
struct Cli {
    /// Diretório que contém os prompts (`memory/`).
    #[arg(long, global = true)]
    memory: Option<PathBuf>,

    /// Biblioteca de skills de origem.
    #[arg(long, global = true)]
    skills: Option<PathBuf>,

    /// Diretório de dados da ferramenta (journals, estado).
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,

    /// Saída em JSON.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Mostra os alvos e se estão presentes no sistema.
    Detect {
        /// Alvo específico (padrão: todos).
        target: Option<String>,
    },
    /// Mostra o plano sem tocar em nada.
    Plan {
        target: String,
        #[arg(long, value_enum, default_value = "install")]
        op: OpArg,
        #[arg(long, value_enum, default_value = "full")]
        mode: ModeArg,
    },
    /// Instala o prompt no alvo.
    Install {
        target: String,
        #[arg(long, value_enum, default_value = "full")]
        mode: ModeArg,
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a injeção (mantendo skills e estado).
    #[command(alias = "remove")]
    Uninstall {
        target: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove apenas a memória injetada, preservando skills.
    Restore {
        target: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Estado de instalação por alvo.
    Status { target: Option<String> },
    /// Verifica marcadores e reporta o que está fora do lugar.
    Check { target: Option<String> },
    /// Remove blocos injetados de todos os alvos (equivalente ao
    /// `clear-injected-prompts.ps1`), com dry-run por padrão.
    Repair {
        /// Alvo específico (padrão: todos).
        target: Option<String>,
        #[arg(long)]
        apply: bool,
    },
    /// Operações em `app.asar`.
    Patch(PatchArgs),
    /// Operações de MCP.
    Mcp(McpArgs),
    /// Lista as skills disponíveis.
    Skills {
        #[arg(long)]
        verbose: bool,
    },
}

#[derive(Args)]
struct PatchArgs {
    #[command(subcommand)]
    command: PatchCommand,
}

#[derive(Subcommand)]
enum PatchCommand {
    /// Aplica um patch de mesmo tamanho.
    Apply(PatchOpts),
    /// Reverte um patch aplicado.
    Revert(PatchOpts),
    /// Procura texto dentro do asar e mostra o contexto (não escreve nada).
    Scan(ScanOpts),
}

#[derive(Args)]
struct ScanOpts {
    /// Caminho do `app.asar`.
    #[arg(long)]
    asar: PathBuf,
    /// Texto procurado (ex.: `maxBytes`).
    #[arg(long)]
    needle: String,
    /// Caracteres de contexto em cada trecho.
    #[arg(long, default_value_t = 60)]
    context: usize,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct PatchOpts {
    /// Caminho do `app.asar`.
    #[arg(long)]
    asar: PathBuf,
    /// Caminho interno do arquivo (ex.: `dist/main.js`).
    #[arg(long)]
    file: String,
    /// Texto original.
    #[arg(long)]
    old: String,
    /// Texto substituto (mesmo comprimento em bytes).
    #[arg(long)]
    new: String,
    #[arg(long, default_value = "manual")]
    id: String,
    #[arg(long)]
    dry_run: bool,
}

#[derive(Args)]
struct McpArgs {
    #[command(subcommand)]
    command: McpCommand,
}

#[derive(Subcommand)]
enum McpCommand {
    /// Mescla servidores habilitados em um arquivo de configuração.
    Apply {
        /// JSON de configuração do cliente.
        #[arg(long)]
        config: PathBuf,
        /// Registro da ferramenta (`mcp.json`).
        #[arg(long)]
        registry: PathBuf,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OpArg {
    Install,
    Uninstall,
    Restore,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ModeArg {
    Full,
    Targeted,
}

impl From<ModeArg> for InjectMode {
    fn from(value: ModeArg) -> Self {
        match value {
            ModeArg::Full => InjectMode::Full,
            ModeArg::Targeted => InjectMode::Targeted,
        }
    }
}

struct Env {
    ctx: Ctx,
    json: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("erro: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let memory = cli
        .memory
        .unwrap_or_else(|| default_dir(&exe_dir, "memory"));
    let skills = cli
        .skills
        .unwrap_or_else(|| default_dir(&exe_dir, "skills"));
    let mut ctx = Ctx::detect(memory, skills)?;
    if let Some(data_dir) = cli.data_dir {
        ctx.data_dir = data_dir;
    }
    let env = Env {
        ctx,
        json: cli.json,
    };

    match cli.command {
        Command::Detect { target } => cmd_detect(&env, target.as_deref()),
        Command::Plan { target, op, mode } => cmd_plan(&env, &target, op.into(), mode.into()),
        Command::Install {
            target,
            mode,
            dry_run,
        } => cmd_install(&env, &target, mode.into(), dry_run),
        Command::Uninstall { target, dry_run } => {
            cmd_uninstall(&env, &target, Op::Uninstall, dry_run)
        }
        Command::Restore { target, dry_run } => {
            cmd_uninstall(&env, &target, Op::RestoreMemory, dry_run)
        }
        Command::Status { target } => cmd_status(&env, target.as_deref()),
        Command::Check { target } => cmd_check(&env, target.as_deref()),
        Command::Repair { target, apply } => cmd_repair(&env, target.as_deref(), apply),
        Command::Patch(args) => cmd_patch(&env, args),
        Command::Mcp(args) => cmd_mcp(&env, args),
        Command::Skills { verbose } => cmd_skills(&env, verbose),
    }
}

fn default_dir(exe_dir: &Path, name: &str) -> PathBuf {
    let local = exe_dir.join(name);
    if local.exists() {
        return local;
    }
    // Durante o desenvolvimento, o binário está em target/debug: sobe até achar.
    let mut cursor = Some(exe_dir);
    for _ in 0..4 {
        let Some(dir) = cursor else { break };
        let candidate = dir.join(name);
        if candidate.exists() {
            return candidate;
        }
        cursor = dir.parent();
    }
    local
}

impl From<OpArg> for Op {
    fn from(value: OpArg) -> Self {
        match value {
            OpArg::Install => Op::Install {
                mode: InjectMode::Full,
            },
            OpArg::Uninstall => Op::Uninstall,
            OpArg::Restore => Op::RestoreMemory,
        }
    }
}

fn resolve_target(env: &Env, raw: &str) -> Result<Box<dyn Target>, Box<dyn std::error::Error>> {
    let id: TargetId = raw.parse()?;
    find_target(&env.ctx, id)
        .ok_or_else(|| format!("alvo `{}` não disponível; alvos: {}", raw, known_targets()).into())
}

fn print_plan(env: &Env, plan: &Plan) {
    if env.json {
        println!("{}", serde_json::to_string_pretty(plan).unwrap());
        return;
    }
    for line in plan.describe() {
        println!("  {line}");
    }
}

fn cmd_detect(env: &Env, raw: Option<&str>) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let targets: Vec<Box<dyn Target>> = match raw {
        Some(raw) => vec![resolve_target(env, raw)?],
        None => zx_targets::registry(&env.ctx),
    };
    let mut rows = Vec::new();
    for target in &targets {
        let report = target.detect(&env.ctx);
        rows.push(report);
    }
    if env.json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
    } else {
        for row in &rows {
            let mark = if row.present { "OK " } else { "-- " };
            println!("{mark} {:<14} {}", row.target.as_str(), row.detail);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_plan(
    env: &Env,
    raw: &str,
    op: Op,
    mode: InjectMode,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let target = resolve_target(env, raw)?;
    let op = match op {
        Op::Install { .. } => Op::Install { mode },
        other => other,
    };
    let plan = target.plan(&env.ctx, op)?;
    print_plan(env, &plan);
    Ok(ExitCode::SUCCESS)
}

fn cmd_install(
    env: &Env,
    raw: &str,
    mode: InjectMode,
    dry_run: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let target = resolve_target(env, raw)?;
    let plan = target.plan(&env.ctx, Op::Install { mode })?;
    print_plan(env, &plan);

    if dry_run {
        if !env.json {
            println!("dry-run: nada foi escrito.");
        }
        return Ok(ExitCode::SUCCESS);
    }

    let fsapi = SafeFs::new(env.ctx.data_dir.join("journal"))?;
    let mut journal = fsapi.new_journal(&format!("install-{}", target.id()))?;
    let report = execute(&fsapi, &mut journal, &plan)?;
    if !env.json {
        println!(
            "executados {} passos (journal {}).",
            report.executed,
            journal.id()
        );
        for note in &report.notes {
            println!("  nota: {note}");
        }
    }

    let verify = target.verify(&env.ctx);
    if verify.checked && !verify.found {
        eprintln!(
            "aviso: verificação não encontrou o bloco em {}",
            target.root(&env.ctx).display()
        );
    } else if !env.json {
        println!(
            "verificação: {}",
            if verify.found {
                "OK"
            } else {
                "não aplicável"
            }
        );
    }

    if verify.checked && verify.found {
        if let Some(prompt) = &plan.prompt {
            update_state(env, target.id(), Some(prompt.name.clone()))?;
            save_install_state(&fsapi, &env.ctx, target.as_ref(), &plan)?;
        }
    }

    if env.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_uninstall(
    env: &Env,
    raw: &str,
    op: Op,
    dry_run: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let target = resolve_target(env, raw)?;
    let plan = target.plan(&env.ctx, op)?;
    print_plan(env, &plan);

    if dry_run {
        if !env.json {
            println!("dry-run: nada foi alterado.");
        }
        return Ok(ExitCode::SUCCESS);
    }

    let fsapi = SafeFs::new(env.ctx.data_dir.join("journal"))?;
    let mut journal =
        fsapi.new_journal(&format!("{}-{}", op.label().replace(' ', "-"), target.id()))?;
    let report = execute(&fsapi, &mut journal, &plan)?;
    if !env.json {
        println!(
            "executados {} passos (journal {}).",
            report.executed,
            journal.id()
        );
        for note in &report.notes {
            println!("  nota: {note}");
        }
    }
    update_state(env, target.id(), None)?;
    if env.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_status(env: &Env, raw: Option<&str>) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let state = load_state(env)?;
    let targets: Vec<Box<dyn Target>> = match raw {
        Some(raw) => vec![resolve_target(env, raw)?],
        None => zx_targets::registry(&env.ctx),
    };
    let mut rows = Vec::new();
    for target in &targets {
        let record = state.installed.get(target.id().as_str()).cloned();
        let verify = target.verify(&env.ctx);
        rows.push(serde_json::json!({
            "target": target.id().as_str(),
            "prompt": record,
            "present": target.detect(&env.ctx).present,
            "verified": verify.found,
            "note": verify.note,
        }));
    }
    if env.json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
    } else {
        for row in &rows {
            let prompt = row["prompt"].as_str().unwrap_or("-");
            let verified = row["verified"].as_bool().unwrap_or(false);
            println!(
                "{:<14} {:<28} verificado={}",
                row["target"].as_str().unwrap_or("?"),
                prompt,
                if verified { "sim" } else { "não" }
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_check(env: &Env, raw: Option<&str>) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let targets: Vec<Box<dyn Target>> = match raw {
        Some(raw) => vec![resolve_target(env, raw)?],
        None => zx_targets::registry(&env.ctx),
    };
    let mut failures = 0usize;
    for target in &targets {
        let verify = target.verify(&env.ctx);
        if verify.checked && verify.found {
            println!("{:<14} OK", target.id().as_str());
        } else if verify.checked {
            failures += 1;
            println!("{:<14} ausente ({})", target.id().as_str(), verify.note);
        } else {
            println!(
                "{:<14} não verificável ({})",
                target.id().as_str(),
                verify.note
            );
        }
    }
    Ok(if failures > 0 {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    })
}

fn cmd_repair(
    env: &Env,
    raw: Option<&str>,
    apply: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let targets: Vec<Box<dyn Target>> = match raw {
        Some(raw) => vec![resolve_target(env, raw)?],
        None => zx_targets::registry(&env.ctx),
    };
    let fsapi = SafeFs::new(env.ctx.data_dir.join("journal"))?;
    let mut repaired = 0usize;

    for target in &targets {
        let verify = target.verify(&env.ctx);
        if !verify.checked || !verify.found {
            continue;
        }
        let plan = target.plan(&env.ctx, Op::RestoreMemory)?;
        if !apply {
            print_plan(env, &plan);
            continue;
        }
        let mut journal = fsapi.new_journal(&format!("repair-{}", target.id()))?;
        let report = execute(&fsapi, &mut journal, &plan)?;
        update_state(env, target.id(), None)?;
        repaired += 1;
        println!(
            "{}: {} passos (journal {})",
            target.id().as_str(),
            report.executed,
            journal.id()
        );
    }

    if !apply {
        println!("dry-run: use --apply para remover os blocos listados.");
    } else {
        println!("alvos reparados: {repaired}");
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_patch(env: &Env, args: PatchArgs) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let (opts, revert) = match args.command {
        PatchCommand::Apply(opts) => (opts, false),
        PatchCommand::Revert(opts) => (opts, true),
        PatchCommand::Scan(opts) => return cmd_patch_scan(opts),
    };
    let mut anchors = vec![Anchor::new(opts.old, opts.new)];
    if revert {
        anchors = anchors
            .into_iter()
            .map(|a| Anchor::new(a.new, a.old))
            .collect();
    }
    let spec = PatchSpec::new(opts.id, opts.file, "patch manual", anchors);

    if opts.dry_run {
        let bytes = std::fs::read(&opts.asar)?;
        let asar = Asar::parse(bytes)?;
        asar.verify(&spec.file)?;
        println!(
            "asar válido: {} bytes de conteúdo em {}; hash {}",
            asar.read_file(&spec.file)?.len(),
            spec.file,
            asar.stored_hash(&spec.file)?
        );
        println!("dry-run: nenhum byte foi alterado.");
        return Ok(ExitCode::SUCCESS);
    }

    let fsapi = SafeFs::new(env.ctx.data_dir.join("journal"))?;
    let mut journal = fsapi.new_journal(&format!("patch-{}", spec.id))?;
    let applied = if revert {
        zx_patcher::revert_patch(&fsapi, &opts.asar, &spec, &mut journal)?
    } else {
        zx_patcher::apply_patch(&fsapi, &opts.asar, &spec, &mut journal)?
    };
    println!("{:#?}", applied.outcome);
    println!("journal: {}", applied.journal_id);
    Ok(ExitCode::SUCCESS)
}

fn cmd_patch_scan(opts: ScanOpts) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let bytes = std::fs::read(&opts.asar)?;
    let asar = Asar::parse(bytes)?;
    let hits = asar.scan(&opts.needle, opts.context)?;

    if opts.json {
        println!("{}", serde_json::to_string_pretty(&hits)?);
        return Ok(ExitCode::SUCCESS);
    }

    println!(
        "{} — {} ocorrência(s) de {:?} em {} arquivo(s)",
        opts.asar.display(),
        hits.iter().map(|h| h.count).sum::<usize>(),
        opts.needle,
        hits.len()
    );
    for hit in &hits {
        println!("\n  {}  ({}×)", hit.file, hit.count);
        for snippet in &hit.snippets {
            println!("    {snippet}");
        }
    }

    // Âncoras embutidas: o relatório só vale se a string existir no pacote.
    const BUILTIN: &[(&str, &str)] = &[
        ("DSH maxBytes (antes)", "maxBytes: 65536"),
        ("DSH maxBytes (depois)", "maxBytes: 99999"),
    ];
    for (label, anchor) in BUILTIN {
        let found = asar.find_files_containing(anchor.as_bytes())?;
        if found.is_empty() {
            println!("\n  {label}: {anchor:?} — AUSENTE");
        } else {
            println!("\n  {label}: {anchor:?} — presente em {}", found.join(", "));
        }
    }
    println!("\nnada foi escrito; use `patch apply` para alterar.");
    Ok(ExitCode::SUCCESS)
}

fn cmd_mcp(env: &Env, args: McpArgs) -> Result<ExitCode, Box<dyn std::error::Error>> {
    match args.command {
        McpCommand::Apply {
            config,
            registry,
            dry_run,
        } => {
            let servers = load_mcp_registry(&registry)?;
            let existing = if config.exists() {
                std::fs::read_to_string(&config)?
            } else {
                String::new()
            };
            let merged = zx_core::merge_mcp_servers(&existing, &servers)?;
            if dry_run {
                println!("{merged}");
                return Ok(ExitCode::SUCCESS);
            }
            let fsapi = SafeFs::new(env.ctx.data_dir.join("journal"))?;
            let mut journal = fsapi.new_journal("mcp")?;
            fsapi.write_with_backup(&mut journal, &config, merged.as_bytes())?;
            println!(
                "{} servidores mesclados em {} (journal {})",
                servers.len(),
                config.display(),
                journal.id()
            );
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn cmd_skills(env: &Env, verbose: bool) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let dir = &env.ctx.skills_source;
    if !dir.exists() {
        println!("biblioteca não encontrada: {}", dir.display());
        return Ok(ExitCode::FAILURE);
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(std::result::Result::ok)
        .filter(|e| e.path().is_dir())
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let skill_md = entry.path().join("SKILL.md");
        let (name, description) = if skill_md.exists() {
            let text = std::fs::read_to_string(&skill_md).unwrap_or_default();
            match zx_core::parse_skill_header(&text) {
                Some((name, description)) => (name, description),
                None => (
                    entry.file_name().to_string_lossy().to_string(),
                    String::new(),
                ),
            }
        } else {
            (
                entry.file_name().to_string_lossy().to_string(),
                String::new(),
            )
        };
        if verbose {
            println!("{name}\n  {description}\n  {}", entry.path().display());
        } else {
            println!("{name}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn state_path(ctx: &Ctx) -> PathBuf {
    ctx.data_dir.join("state.json")
}

fn load_state(env: &Env) -> Result<AppState, Box<dyn std::error::Error>> {
    let path = state_path(&env.ctx);
    if !path.exists() {
        return Ok(AppState::default());
    }
    let text = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

fn update_state(
    env: &Env,
    id: TargetId,
    prompt: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut state = load_state(env)?;
    state.version = env!("CARGO_PKG_VERSION").to_string();
    match prompt {
        Some(name) => {
            state.installed.insert(id.as_str().to_string(), name);
        }
        None => {
            state.installed.remove(id.as_str());
        }
    }
    let fsapi = SafeFs::new(env.ctx.data_dir.join("journal"))?;
    let mut journal = fsapi.new_journal("state")?;
    let bytes = serde_json::to_vec_pretty(&state)?;
    fsapi.write_with_backup(&mut journal, &state_path(&env.ctx), &bytes)?;
    Ok(())
}

fn save_install_state(
    fsapi: &SafeFs,
    ctx: &Ctx,
    target: &dyn Target,
    plan: &Plan,
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(prompt) = &plan.prompt else {
        return Ok(());
    };
    let mode = match plan.op {
        Op::Install { mode } => mode,
        _ => InjectMode::Full,
    };
    let state = zx_core::InstallState::new(target.id(), mode, prompt.clone());
    let path = target
        .root(ctx)
        .join("managed-prompts")
        .join("install-state.json");
    let mut journal = fsapi.new_journal("install-state")?;
    let bytes = serde_json::to_vec_pretty(&state)?;
    fsapi.write_with_backup(&mut journal, &path, &bytes)?;
    Ok(())
}

fn load_mcp_registry(path: &Path) -> Result<Vec<McpServer>, Box<dyn std::error::Error>> {
    let text = std::fs::read_to_string(path)?;
    if text.trim_start().starts_with('[') {
        return Ok(serde_json::from_str(&text)?);
    }
    let value: serde_json::Value = serde_json::from_str(&text)?;
    if let Some(servers) = value.get("servers") {
        return Ok(serde_json::from_value(servers.clone())?);
    }
    // Formato `{ "id": {...} }`.
    let mut out = Vec::new();
    if let Some(map) = value.as_object() {
        for (id, cfg) in map {
            let mut server: McpServer = serde_json::from_value(cfg.clone())?;
            server.id = id.clone();
            out.push(server);
        }
    }
    Ok(out)
}

/// Mantido para uso futuro do estado por alvo.
#[allow(dead_code)]
fn _installed_map(state: &AppState) -> BTreeMap<String, String> {
    state.installed.clone()
}

#[allow(dead_code)]
fn _step_label(step: &Step) -> String {
    step.label()
}
