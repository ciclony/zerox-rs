use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use tauri::Manager;
use zx_core::{AppState, InjectMode, McpServer, TargetId};
use zx_fs::SafeFs;
use zx_targets::{execute, find_target, Ctx, Op, Plan, Target};

pub struct AppEnv {
    pub ctx: Ctx,
}

type Env<'a> = tauri::State<'a, Mutex<AppEnv>>;

impl AppEnv {
    pub fn init(app: &tauri::AppHandle) -> Result<Self, String> {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .ok_or("USERPROFILE/HOME não definido")?;
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"));
        let localappdata = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Local"));
        // `ZEROX_DATA_DIR` permite instalação portátil e testes isolados sem
        // mexer em `%LOCALAPPDATA%` (que o WebView2 usa para o seu perfil).
        let data_dir = std::env::var_os("ZEROX_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| localappdata.join("ZERO-X"));
        std::fs::create_dir_all(&data_dir).map_err(io_msg)?;

        let resource = app.path().resource_dir().ok();
        seed_dir(&data_dir.join("memory"), "memory", resource.as_deref())?;
        seed_dir(&data_dir.join("skills"), "skills", resource.as_deref())?;

        Ok(Self {
            ctx: Ctx {
                home,
                appdata,
                localappdata,
                memory_dir: data_dir.join("memory"),
                skills_source: data_dir.join("skills"),
                data_dir,
            },
        })
    }
}

fn io_msg(err: io::Error) -> String {
    err.to_string()
}

fn seed_dir(dest: &Path, name: &str, resource: Option<&Path>) -> Result<(), String> {
    if dest.exists() {
        return Ok(());
    }
    let mut candidates = Vec::new();
    if let Some(resource) = resource {
        candidates.push(resource.join(name));
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent();
        for _ in 0..6 {
            let Some(current) = dir else { break };
            candidates.push(current.join(name));
            dir = current.parent();
        }
    }
    for source in candidates {
        if source.is_dir() {
            copy_dir(&source, dest)?;
            return Ok(());
        }
    }
    std::fs::create_dir_all(dest).map_err(io_msg)?;
    if name == "skills" {
        let _ = std::fs::write(
            dest.join("README.md"),
            "# Skills\n\nCrie uma skill pela interface para começar.\n",
        );
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    for entry in walkdir::WalkDir::new(from).follow_links(false) {
        let entry = entry.map_err(|e| e.to_string())?;
        let rel = entry.path().strip_prefix(from).map_err(|e| e.to_string())?;
        let dest = to.join(rel);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&dest).map_err(io_msg)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(io_msg)?;
            }
            std::fs::copy(entry.path(), &dest).map_err(io_msg)?;
        }
    }
    Ok(())
}

fn lock<'a>(state: &'a Env<'_>) -> Result<MutexGuard<'a, AppEnv>, String> {
    state
        .lock()
        .map_err(|_| "estado interno bloqueado; reinicie o aplicativo".to_string())
}

fn fsapi(env: &AppEnv) -> Result<SafeFs, String> {
    SafeFs::new(env.ctx.data_dir.join("journal")).map_err(|e| e.to_string())
}

fn state_path(env: &AppEnv) -> PathBuf {
    env.ctx.data_dir.join("state.json")
}

fn load_state(env: &AppEnv) -> AppState {
    let path = state_path(env);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_state(env: &AppEnv, state: &AppState) -> Result<(), String> {
    let fsapi = fsapi(env)?;
    let mut journal = fsapi.new_journal("state").map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    fsapi
        .write_with_backup(&mut journal, &state_path(env), &bytes)
        .map_err(|e| e.to_string())
}

fn parse_op(raw: &str) -> Result<Op, String> {
    match raw {
        "install" => Ok(Op::Install {
            mode: InjectMode::Full,
        }),
        "uninstall" => Ok(Op::Uninstall),
        "restore" => Ok(Op::RestoreMemory),
        other => Err(format!("operação desconhecida: {other}")),
    }
}

fn parse_mode(raw: &str) -> InjectMode {
    match raw {
        "targeted" => InjectMode::Targeted,
        _ => InjectMode::Full,
    }
}

fn target_for(env: &AppEnv, raw: &str) -> Result<Box<dyn Target>, String> {
    let id: TargetId = raw.parse().map_err(|e: zx_core::Error| e.to_string())?;
    find_target(&env.ctx, id).ok_or_else(|| format!("alvo indisponível: {raw}"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvInfo {
    pub version: String,
    pub home: String,
    pub memory_dir: String,
    pub skills_dir: String,
    pub data_dir: String,
    pub targets: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetInfo {
    pub id: String,
    pub label: String,
    pub present: bool,
    pub detail: String,
    pub installed: Option<String>,
    pub verified: bool,
    pub verify_note: String,
    pub recommended_mode: String,
    pub is_remote: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanView {
    pub target: String,
    pub op: String,
    pub lines: Vec<String>,
    pub notes: Vec<String>,
    pub prompt_name: Option<String>,
    pub prompt_chars: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpResult {
    pub target: String,
    pub op: String,
    pub ok: bool,
    pub journal: Option<String>,
    pub lines: Vec<String>,
    pub notes: Vec<String>,
    pub verified: bool,
    pub verify_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryFileView {
    pub name: String,
    pub path: String,
    pub text: String,
    pub chars: usize,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub chars: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillFile {
    pub id: String,
    pub path: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpView {
    pub path: String,
    pub text: String,
    pub count: usize,
}

#[tauri::command]
pub fn env_info(state: Env<'_>) -> Result<EnvInfo, String> {
    let env = lock(&state)?;
    Ok(EnvInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        home: env.ctx.home.display().to_string(),
        memory_dir: env.ctx.memory_dir.display().to_string(),
        skills_dir: env.ctx.skills_source.display().to_string(),
        data_dir: env.ctx.data_dir.display().to_string(),
        targets: zx_targets::registry(&env.ctx).len(),
    })
}

#[tauri::command]
pub fn list_targets(state: Env<'_>) -> Result<Vec<TargetInfo>, String> {
    let env = lock(&state)?;
    let app_state = load_state(&env);
    let mut out = Vec::new();
    for target in zx_targets::registry(&env.ctx) {
        let detect = target.detect(&env.ctx);
        let verify = target.verify(&env.ctx);
        let id = target.id();
        out.push(TargetInfo {
            id: id.as_str().to_string(),
            label: id.label().to_string(),
            present: detect.present,
            detail: detect.detail,
            installed: app_state.installed.get(id.as_str()).cloned(),
            verified: verify.found,
            verify_note: verify.note,
            recommended_mode: match id {
                TargetId::Doubao | TargetId::WorkBuddy | TargetId::WorkBuddyCn => {
                    "targeted".to_string()
                }
                _ => "full".to_string(),
            },
            is_remote: id == TargetId::Doubao,
        });
    }
    Ok(out)
}

#[tauri::command]
pub fn plan_target(
    state: Env<'_>,
    target: String,
    op: String,
    mode: Option<String>,
) -> Result<PlanView, String> {
    let env = lock(&state)?;
    let target = target_for(&env, &target)?;
    let mut op = parse_op(&op)?;
    if let Op::Install { .. } = op {
        op = Op::Install {
            mode: parse_mode(mode.as_deref().unwrap_or("full")),
        };
    }
    let plan = target.plan(&env.ctx, op).map_err(|e| e.to_string())?;
    Ok(view_plan(&plan))
}

fn view_plan(plan: &Plan) -> PlanView {
    PlanView {
        target: plan.target.as_str().to_string(),
        op: plan.op.label().to_string(),
        lines: plan.describe(),
        notes: plan.notes.clone(),
        prompt_name: plan.prompt.as_ref().map(|p| p.name.clone()),
        prompt_chars: plan.prompt.as_ref().map(|p| p.chars),
    }
}

#[tauri::command]
pub fn install_target(
    state: Env<'_>,
    target: String,
    mode: Option<String>,
) -> Result<OpResult, String> {
    let env = lock(&state)?;
    let target = target_for(&env, &target)?;
    let mode = parse_mode(mode.as_deref().unwrap_or("full"));
    let plan = target
        .plan(&env.ctx, Op::Install { mode })
        .map_err(|e| e.to_string())?;
    run_plan(&env, target.as_ref(), &plan)
}

#[tauri::command]
pub fn uninstall_target(state: Env<'_>, target: String) -> Result<OpResult, String> {
    let env = lock(&state)?;
    let target = target_for(&env, &target)?;
    let plan = target
        .plan(&env.ctx, Op::Uninstall)
        .map_err(|e| e.to_string())?;
    run_plan(&env, target.as_ref(), &plan)
}

#[tauri::command]
pub fn restore_target(state: Env<'_>, target: String) -> Result<OpResult, String> {
    let env = lock(&state)?;
    let target = target_for(&env, &target)?;
    let plan = target
        .plan(&env.ctx, Op::RestoreMemory)
        .map_err(|e| e.to_string())?;
    run_plan(&env, target.as_ref(), &plan)
}

fn run_plan(env: &AppEnv, target: &dyn Target, plan: &Plan) -> Result<OpResult, String> {
    let fsapi = fsapi(env)?;
    let mut journal = fsapi
        .new_journal(&format!(
            "{}-{}",
            plan.op.label().replace(' ', "-"),
            target.id()
        ))
        .map_err(|e| e.to_string())?;
    let report = execute(&fsapi, &mut journal, plan).map_err(|e| e.to_string())?;
    let verify = target.verify(&env.ctx);

    let mut app_state = load_state(env);
    app_state.version = env!("CARGO_PKG_VERSION").to_string();
    let installed_now = matches!(plan.op, Op::Install { .. }) && (verify.found || !verify.checked);
    if installed_now {
        if let Some(prompt) = &plan.prompt {
            app_state
                .installed
                .insert(target.id().as_str().to_string(), prompt.name.clone());
        }
    } else {
        app_state.installed.remove(target.id().as_str());
    }
    save_state(env, &app_state)?;

    if installed_now && target.id() != TargetId::Doubao {
        save_install_state(&fsapi, env, target, plan)?;
    }

    let mut lines = plan.describe();
    lines.push(format!(
        "executados {} passos; journal {}",
        report.executed,
        journal.id()
    ));
    lines.extend(report.notes.iter().map(|n| format!("nota: {n}")));

    Ok(OpResult {
        target: target.id().as_str().to_string(),
        op: plan.op.label().to_string(),
        ok: verify.found || !verify.checked,
        journal: Some(journal.id().to_string()),
        lines,
        notes: report.notes,
        verified: verify.found,
        verify_note: verify.note,
    })
}

fn save_install_state(
    fsapi: &SafeFs,
    env: &AppEnv,
    target: &dyn Target,
    plan: &Plan,
) -> Result<(), String> {
    let Some(prompt) = &plan.prompt else {
        return Ok(());
    };
    let mode = match plan.op {
        Op::Install { mode } => mode,
        _ => InjectMode::Full,
    };
    let state = zx_core::InstallState::new(target.id(), mode, prompt.clone());
    let path = target
        .root(&env.ctx)
        .join("managed-prompts")
        .join("install-state.json");
    let mut journal = fsapi
        .new_journal("install-state")
        .map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(&state).map_err(|e| e.to_string())?;
    fsapi
        .write_with_backup(&mut journal, &path, &bytes)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn repair_targets(state: Env<'_>, target: Option<String>) -> Result<OpResult, String> {
    let env = lock(&state)?;
    let targets: Vec<Box<dyn Target>> = match target.as_deref() {
        Some(raw) => vec![target_for(&env, raw)?],
        None => zx_targets::registry(&env.ctx),
    };
    let fsapi = fsapi(&env)?;
    let mut lines = Vec::new();
    let mut notes = Vec::new();
    let mut journals = Vec::new();
    let mut repaired = 0usize;

    for target in &targets {
        let verify = target.verify(&env.ctx);
        if !verify.checked || !verify.found {
            continue;
        }
        let plan = target
            .plan(&env.ctx, Op::RestoreMemory)
            .map_err(|e| e.to_string())?;
        let mut journal = fsapi
            .new_journal(&format!("repair-{}", target.id()))
            .map_err(|e| e.to_string())?;
        let report = execute(&fsapi, &mut journal, &plan).map_err(|e| e.to_string())?;
        lines.push(format!("{}: {} passos", target.id(), report.executed));
        notes.extend(report.notes);
        journals.push(journal.id().to_string());
        repaired += 1;

        let mut app_state = load_state(&env);
        app_state.installed.remove(target.id().as_str());
        save_state(&env, &app_state)?;
    }

    lines.push(format!("alvos reparados: {repaired}"));
    Ok(OpResult {
        target: target.unwrap_or_else(|| "todos".into()),
        op: "reparar".into(),
        ok: true,
        journal: journals.last().cloned(),
        lines,
        notes,
        verified: false,
        verify_note: String::new(),
    })
}

#[tauri::command]
pub fn memory_read(state: Env<'_>) -> Result<MemoryFileView, String> {
    let env = lock(&state)?;
    let prompt = zx_core::discover_prompt(
        &env.ctx.memory_dir,
        Some(&env.ctx.skills_source),
        TargetId::Codex,
        InjectMode::Full,
    )
    .ok();
    match prompt {
        Some(prompt) => {
            let text = prompt.read_text().map_err(|e| e.to_string())?;
            Ok(MemoryFileView {
                name: prompt.name,
                path: prompt.path.display().to_string(),
                chars: text.chars().count(),
                text,
                exists: true,
            })
        }
        None => Ok(MemoryFileView {
            name: "指令集.md".into(),
            path: env.ctx.memory_dir.join("指令集.md").display().to_string(),
            text: String::new(),
            chars: 0,
            exists: false,
        }),
    }
}

#[tauri::command]
pub fn memory_write(state: Env<'_>, name: String, text: String) -> Result<MemoryFileView, String> {
    let env = lock(&state)?;
    let cleaned: String = name
        .chars()
        .filter(|c| {
            !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && !c.is_control()
        })
        .collect();
    let mut cleaned = cleaned.trim().to_string();
    if cleaned.is_empty()
        || cleaned.starts_with('.')
        || cleaned.eq_ignore_ascii_case("README.md")
        || cleaned.contains("..")
        || zx_core::is_reserved_windows_name(&cleaned)
    {
        return Err("nome de arquivo inválido".into());
    }
    if !cleaned.to_ascii_lowercase().ends_with(".md") {
        cleaned.push_str(".md");
    }
    let path = env.ctx.memory_dir.join(&cleaned);
    let fsapi = fsapi(&env)?;
    let mut journal = fsapi.new_journal("memory").map_err(|e| e.to_string())?;
    fsapi
        .write_with_backup(&mut journal, &path, text.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(MemoryFileView {
        name: cleaned,
        path: path.display().to_string(),
        chars: text.chars().count(),
        text,
        exists: true,
    })
}

#[tauri::command]
pub fn skills_list(state: Env<'_>) -> Result<Vec<SkillInfo>, String> {
    let env = lock(&state)?;
    let dir = &env.ctx.skills_source;
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let entries = std::fs::read_dir(dir).map_err(io_msg)?;
    for entry in entries.filter_map(std::result::Result::ok) {
        if !entry.path().is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        let skill_md = entry.path().join("SKILL.md");
        let text = std::fs::read_to_string(&skill_md).unwrap_or_default();
        let (name, description) =
            zx_core::parse_skill_header(&text).unwrap_or_else(|| (id.clone(), String::new()));
        out.push(SkillInfo {
            id,
            name,
            description,
            chars: text.chars().count(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn skill_dir(env: &AppEnv, id: &str) -> Result<PathBuf, String> {
    let id = zx_core::skills::sanitize_skill_name(id).ok_or("nome de skill inválido")?;
    Ok(env.ctx.skills_source.join(id))
}

#[tauri::command]
pub fn skill_read(state: Env<'_>, id: String) -> Result<SkillFile, String> {
    let env = lock(&state)?;
    let dir = skill_dir(&env, &id)?;
    let path = dir.join("SKILL.md");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    Ok(SkillFile {
        id: dir
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default(),
        path: path.display().to_string(),
        text,
    })
}

#[tauri::command]
pub fn skill_write(state: Env<'_>, id: String, text: String) -> Result<SkillFile, String> {
    let env = lock(&state)?;
    let dir = skill_dir(&env, &id)?;
    std::fs::create_dir_all(&dir).map_err(io_msg)?;
    let path = dir.join("SKILL.md");
    let fsapi = fsapi(&env)?;
    let mut journal = fsapi.new_journal("skill").map_err(|e| e.to_string())?;
    fsapi
        .write_with_backup(&mut journal, &path, text.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(SkillFile {
        id,
        path: path.display().to_string(),
        text,
    })
}

#[tauri::command]
pub fn skill_create(state: Env<'_>, name: String) -> Result<SkillFile, String> {
    let env = lock(&state)?;
    let dir = skill_dir(&env, &name)?;
    if dir.join("SKILL.md").exists() {
        return Err("já existe uma skill com esse nome".into());
    }
    std::fs::create_dir_all(&dir).map_err(io_msg)?;
    let display = dir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or(name);
    let text = format!("---\nname: {display}\ndescription: \n---\n\n# {display}\n\n");
    let path = dir.join("SKILL.md");
    let fsapi = fsapi(&env)?;
    let mut journal = fsapi
        .new_journal("skill-create")
        .map_err(|e| e.to_string())?;
    fsapi
        .write_with_backup(&mut journal, &path, text.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(SkillFile {
        id: display,
        path: path.display().to_string(),
        text,
    })
}

#[tauri::command]
pub fn skill_delete(state: Env<'_>, id: String) -> Result<(), String> {
    let env = lock(&state)?;
    let dir = skill_dir(&env, &id)?;
    let path = dir.join("SKILL.md");
    if path.exists() {
        let fsapi = fsapi(&env)?;
        let mut journal = fsapi
            .new_journal("skill-delete")
            .map_err(|e| e.to_string())?;
        fsapi
            .remove_file(&mut journal, &path)
            .map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_dir(&dir);
    Ok(())
}

fn mcp_path(env: &AppEnv) -> PathBuf {
    env.ctx.data_dir.join("mcp.json")
}

fn parse_servers(text: &str) -> Result<Vec<McpServer>, String> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if value.is_array() {
        return serde_json::from_value(value).map_err(|e| e.to_string());
    }
    if let Some(servers) = value.get("servers") {
        return serde_json::from_value(servers.clone()).map_err(|e| e.to_string());
    }
    if let Some(map) = value.as_object() {
        let mut out = Vec::new();
        for (id, cfg) in map {
            let mut server: McpServer =
                serde_json::from_value(cfg.clone()).map_err(|e| e.to_string())?;
            if server.id.is_empty() {
                server.id = id.clone();
            }
            out.push(server);
        }
        return Ok(out);
    }
    Err("registro MCP deve ser uma lista ou um objeto".into())
}

#[tauri::command]
pub fn mcp_load(state: Env<'_>) -> Result<McpView, String> {
    let env = lock(&state)?;
    let path = mcp_path(&env);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| "[]\n".to_string());
    let count = parse_servers(&text).map(|s| s.len()).unwrap_or(0);
    Ok(McpView {
        path: path.display().to_string(),
        text,
        count,
    })
}

#[tauri::command]
pub fn mcp_save(state: Env<'_>, text: String) -> Result<McpView, String> {
    let env = lock(&state)?;
    let servers = parse_servers(&text)?;
    let pretty = serde_json::to_string_pretty(&servers).map_err(|e| e.to_string())? + "\n";
    let path = mcp_path(&env);
    let fsapi = fsapi(&env)?;
    let mut journal = fsapi.new_journal("mcp").map_err(|e| e.to_string())?;
    fsapi
        .write_with_backup(&mut journal, &path, pretty.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(McpView {
        path: path.display().to_string(),
        text: pretty,
        count: servers.len(),
    })
}

#[tauri::command]
pub fn mcp_apply(state: Env<'_>, client: String) -> Result<String, String> {
    let env = lock(&state)?;
    let config = match client.as_str() {
        "claude-desktop" => env
            .ctx
            .appdata
            .join("Claude")
            .join("claude_desktop_config.json"),
        "cursor" => env.ctx.cursor_home().join("mcp.json"),
        "opencode" => env.ctx.opencode_home().join("mcp.json"),
        other => return Err(format!("cliente MCP desconhecido: {other}")),
    };
    let registry = std::fs::read_to_string(mcp_path(&env))
        .map_err(|_| "salve o registro MCP antes de aplicar".to_string())?;
    let servers = parse_servers(&registry)?;
    let existing = std::fs::read_to_string(&config).unwrap_or_default();
    let merged = zx_core::merge_mcp_servers(&existing, &servers).map_err(|e| e.to_string())?;

    let fsapi = fsapi(&env)?;
    let mut journal = fsapi.new_journal("mcp-apply").map_err(|e| e.to_string())?;
    fsapi
        .write_with_backup(&mut journal, &config, merged.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "{} servidores mesclados em {} (journal {})",
        servers.len(),
        config.display(),
        journal.id()
    ))
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("só URLs http(s) são permitidas".into());
    }
    Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", &url])
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn open_path(state: Env<'_>, kind: String) -> Result<(), String> {
    let env = lock(&state)?;
    let path = match kind.as_str() {
        "memory" => env.ctx.memory_dir.clone(),
        "skills" => env.ctx.skills_source.clone(),
        "data" => env.ctx.data_dir.clone(),
        "journal" => env.ctx.data_dir.join("journal"),
        other => return Err(format!("pasta desconhecida: {other}")),
    };
    std::fs::create_dir_all(&path).map_err(io_msg)?;
    Command::new("explorer")
        .arg(&path)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn win_minimize(window: tauri::WebviewWindow) -> Result<(), String> {
    window.minimize().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn win_close(window: tauri::WebviewWindow) -> Result<(), String> {
    window.close().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn win_toggle_maximize(window: tauri::WebviewWindow) -> Result<bool, String> {
    let maximized = window.is_maximized().map_err(|e| e.to_string())?;
    if maximized {
        window.unmaximize().map_err(|e| e.to_string())?;
    } else {
        window.maximize().map_err(|e| e.to_string())?;
    }
    Ok(!maximized)
}
