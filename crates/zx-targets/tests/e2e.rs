use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use zx_core::{InjectMode, TargetId};
use zx_fs::SafeFs;
use zx_targets::{execute, find_target, Ctx, Op};

/// `CODEX_HOME` é variável de ambiente global; serializa os testes que a usam.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn temp_root() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "zx-e2e-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn setup(dir: &Path) -> Ctx {
    let home = dir.join("home");
    let codex = home.join(".codex");
    let memory = home.join("memory");
    let skills = home.join("skills");
    fs::create_dir_all(&codex).unwrap();
    fs::create_dir_all(memory.join("针对")).unwrap();
    fs::create_dir_all(skills.join("zerox-core")).unwrap();

    fs::write(codex.join("config.toml"), "model = \"gpt\"\n").unwrap();
    fs::write(codex.join("AGENTS.md"), "conteudo do usuario\n").unwrap();
    fs::write(memory.join("prompt.md"), "# prompt\nregras do zero-x\n").unwrap();
    fs::write(memory.join("针对/codex.md"), "prompt curto\n").unwrap();
    fs::write(memory.join("针对/claude.md"), "prompt curto\n").unwrap();
    fs::write(
        skills.join("zerox-core/SKILL.md"),
        "---\nname: zerox-core\ndescription: core\n---\n# skill\n",
    )
    .unwrap();

    // RootKind::Codex usa CODEX_HOME quando presente.
    std::env::set_var("CODEX_HOME", &codex);

    Ctx {
        home: home.clone(),
        appdata: home.join("AppData/Roaming"),
        localappdata: home.join("AppData/Local"),
        memory_dir: memory,
        skills_source: skills,
        data_dir: dir.join("data"),
    }
}

#[test]
fn codex_install_verify_idempotent_uninstall() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = temp_root();
    let ctx = setup(&dir);
    let target = find_target(&ctx, TargetId::Codex).unwrap();
    let fsapi = SafeFs::new(ctx.data_dir.join("journal")).unwrap();

    let plan = target
        .plan(
            &ctx,
            Op::Install {
                mode: InjectMode::Full,
            },
        )
        .unwrap();
    let mut journal = fsapi.new_journal("install").unwrap();
    let report = execute(&fsapi, &mut journal, &plan).unwrap();
    assert!(report.executed > 0);
    assert!(target.verify(&ctx).found);

    let agents_path = ctx.codex_home().join("AGENTS.md");
    let config_path = ctx.codex_home().join("config.toml");
    let first_agents = fs::read(&agents_path).unwrap();
    let first_config = fs::read(&config_path).unwrap();
    assert!(String::from_utf8_lossy(&first_agents).contains("conteudo do usuario"));
    assert!(String::from_utf8_lossy(&first_config).contains("model_instructions_file"));

    // Reinstalar não muda bytes.
    let plan = target
        .plan(
            &ctx,
            Op::Install {
                mode: InjectMode::Full,
            },
        )
        .unwrap();
    let mut journal = fsapi.new_journal("install2").unwrap();
    execute(&fsapi, &mut journal, &plan).unwrap();
    assert_eq!(fs::read(&agents_path).unwrap(), first_agents);
    assert_eq!(fs::read(&config_path).unwrap(), first_config);

    // Desinstalar restaura o conteúdo do usuário e as skills somem.
    let plan = target.plan(&ctx, Op::Uninstall).unwrap();
    let mut journal = fsapi.new_journal("uninstall").unwrap();
    execute(&fsapi, &mut journal, &plan).unwrap();

    assert_eq!(
        fs::read_to_string(&agents_path).unwrap(),
        "conteudo do usuario\n"
    );
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        "model = \"gpt\"\n"
    );
    assert!(!ctx.codex_home().join("skills/zerox-core/SKILL.md").exists());
    assert!(!target.verify(&ctx).found);
}

#[test]
fn claude_uses_its_own_markers() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = temp_root();
    let ctx = setup(&dir);
    let target = find_target(&ctx, TargetId::Claude).unwrap();
    let fsapi = SafeFs::new(ctx.data_dir.join("journal")).unwrap();
    let plan = target
        .plan(
            &ctx,
            Op::Install {
                mode: InjectMode::Targeted,
            },
        )
        .unwrap();
    let mut journal = fsapi.new_journal("claude").unwrap();
    execute(&fsapi, &mut journal, &plan).unwrap();

    let path = ctx.claude_home().join("CLAUDE.md");
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("ZERO-X-INJECT:BEGIN"));
    assert!(text.contains("prompt curto"));
    assert!(target.verify(&ctx).found);

    let plan = target.plan(&ctx, Op::RestoreMemory).unwrap();
    let mut journal = fsapi.new_journal("restore").unwrap();
    execute(&fsapi, &mut journal, &plan).unwrap();
    assert!(!path.exists());
}

#[test]
fn dry_run_plan_touches_nothing() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = temp_root();
    let ctx = setup(&dir);
    let target = find_target(&ctx, TargetId::Codex).unwrap();
    let plan = target
        .plan(
            &ctx,
            Op::Install {
                mode: InjectMode::Full,
            },
        )
        .unwrap();
    assert!(!plan.steps.is_empty());
    // Nenhum passo foi executado; o arquivo continua só com o conteúdo do usuário.
    assert_eq!(
        fs::read_to_string(ctx.codex_home().join("AGENTS.md")).unwrap(),
        "conteudo do usuario\n"
    );
}

const ZCODE_SAMPLE: &str = r#"var s9o="You are ZCode, an interactive coding agent";
function u9o(e){return"antigo"}
function Alt(){return 1}
var Xlt={a:1,beforeDefault:["x"].join("\n"),c:2};
"#;

fn insert_nested(
    files: &mut serde_json::Map<String, serde_json::Value>,
    parts: &[&str],
    node: serde_json::Value,
) {
    if parts.len() == 1 {
        files.insert(parts[0].to_string(), node);
        return;
    }
    let entry = files
        .entry(parts[0].to_string())
        .or_insert_with(|| serde_json::json!({ "files": {} }));
    let child = entry
        .as_object_mut()
        .unwrap()
        .entry("files")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .unwrap();
    insert_nested(child, &parts[1..], node);
}

fn build_asar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut map = serde_json::Map::new();
    let mut content = Vec::new();
    for (path, bytes) in files {
        let node = serde_json::json!({
            "size": bytes.len(),
            "offset": content.len().to_string(),
            "integrity": { "algorithm": "SHA256", "hash": zx_core::sha256_hex(bytes) }
        });
        insert_nested(&mut map, &path.split('/').collect::<Vec<_>>(), node);
        content.extend_from_slice(bytes);
    }
    let header = serde_json::json!({ "files": map });
    let json = serde_json::to_vec(&header).unwrap();
    let mut out = Vec::new();
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&((json.len() + 8) as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(&content);
    out
}

#[test]
fn zcode_patches_system_prompt_memory_and_restores() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = temp_root();
    let ctx = setup(&dir);
    fs::write(ctx.memory_dir.join("针对/zcode.md"), "prompt do zcode\n").unwrap();

    let cjs = ctx
        .localappdata
        .join("Programs/ZCode/resources/glm/zcode.cjs");
    fs::create_dir_all(cjs.parent().unwrap()).unwrap();
    fs::write(&cjs, ZCODE_SAMPLE).unwrap();
    let setting = ctx.zcode_home().join("v2/setting.json");
    fs::create_dir_all(setting.parent().unwrap()).unwrap();
    fs::write(&setting, "{\n  \"a\": 1,\n  \"memoryEnabled\": false\n}\n").unwrap();

    let target = find_target(&ctx, TargetId::ZCode).unwrap();
    let fsapi = SafeFs::new(ctx.data_dir.join("journal")).unwrap();
    let install = || {
        target
            .plan(
                &ctx,
                Op::Install {
                    mode: InjectMode::Targeted,
                },
            )
            .unwrap()
    };

    let mut journal = fsapi.new_journal("zcode-install").unwrap();
    execute(&fsapi, &mut journal, &install()).unwrap();
    assert!(target.verify(&ctx).found);

    let patched = fs::read_to_string(&cjs).unwrap();
    assert!(patched.contains("/* ZERO-X */"));
    assert!(patched.contains("prompt do zcode"));
    assert!(patched.contains("beforeDefault:[]"));
    let memory = ctx
        .zcode_home()
        .join("cli/memories/global/memory/seagull-agents.md");
    assert!(fs::read_to_string(&memory)
        .unwrap()
        .contains("prompt do zcode"));
    let index = fs::read_to_string(
        ctx.zcode_home()
            .join("cli/memories/global/memory/MEMORY.md"),
    )
    .unwrap();
    assert!(index.contains("seagull-agents.md"));
    let settings = fs::read_to_string(&setting).unwrap();
    assert!(settings.contains("\"memoryEnabled\": true"));
    assert!(settings.contains("\"a\": 1"));

    // Reinstalar não muda bytes.
    let before_cjs = fs::read(&cjs).unwrap();
    let before_mem = fs::read(&memory).unwrap();
    let mut journal = fsapi.new_journal("zcode-install2").unwrap();
    execute(&fsapi, &mut journal, &install()).unwrap();
    assert_eq!(fs::read(&cjs).unwrap(), before_cjs);
    assert_eq!(fs::read(&memory).unwrap(), before_mem);

    let plan = target.plan(&ctx, Op::Uninstall).unwrap();
    let mut journal = fsapi.new_journal("zcode-uninstall").unwrap();
    execute(&fsapi, &mut journal, &plan).unwrap();
    assert_eq!(fs::read_to_string(&cjs).unwrap(), ZCODE_SAMPLE);
    assert!(!memory.exists());
    // O índice pode continuar existindo vazio: nunca apagamos arquivo do usuário.
    let index = fs::read_to_string(
        ctx.zcode_home()
            .join("cli/memories/global/memory/MEMORY.md"),
    )
    .unwrap_or_default();
    assert!(!index.contains("seagull-agents"));
    assert!(!target.verify(&ctx).found);
}

#[test]
fn dsh_patches_asar_template_and_restores() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = temp_root();
    let ctx = setup(&dir);
    fs::write(ctx.memory_dir.join("针对/dsh.md"), "prompt do dsh\n").unwrap();

    let asar = ctx
        .localappdata
        .join("Programs/DeepSeek Harness/resources/app.asar");
    fs::create_dir_all(asar.parent().unwrap()).unwrap();
    let original = build_asar(&[
        ("main.js", b"const x = 1;"),
        ("dist/agent.js", b"const opts = { maxBytes: 65536 };"),
    ]);
    fs::write(&asar, &original).unwrap();

    let config = ctx.dsh_home().join("dsh-prompt-inject.json");
    fs::create_dir_all(ctx.dsh_home()).unwrap();
    fs::write(
        &config,
        "{\"templates\":[{\"id\":\"user\",\"name\":\"u\",\"text\":\"t\"}],\"sessions\":{\"s\":1},\"defaultTemplate\":\"user\"}\n",
    )
    .unwrap();

    let target = find_target(&ctx, TargetId::Dsh).unwrap();
    let fsapi = SafeFs::new(ctx.data_dir.join("journal")).unwrap();
    let install = || {
        target
            .plan(
                &ctx,
                Op::Install {
                    mode: InjectMode::Targeted,
                },
            )
            .unwrap()
    };

    let mut journal = fsapi.new_journal("dsh-install").unwrap();
    execute(&fsapi, &mut journal, &install()).unwrap();
    assert!(target.verify(&ctx).found);

    let patched = fs::read(&asar).unwrap();
    assert!(patched
        .windows(b"maxBytes: 99999".len())
        .any(|w| w == b"maxBytes: 99999"));
    assert_eq!(
        fs::read_to_string(ctx.dsh_home().join("prompt-inject.md"))
            .unwrap()
            .matches("prompt do dsh")
            .count(),
        1
    );
    let merged: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(merged["templates"].as_array().unwrap().len(), 2);
    assert_eq!(merged["defaultTemplate"], "user");

    // Reinstalar não muda bytes.
    let before_asar = fs::read(&asar).unwrap();
    let before_cfg = fs::read(&config).unwrap();
    let mut journal = fsapi.new_journal("dsh-install2").unwrap();
    execute(&fsapi, &mut journal, &install()).unwrap();
    assert_eq!(fs::read(&asar).unwrap(), before_asar);
    assert_eq!(fs::read(&config).unwrap(), before_cfg);

    let plan = target.plan(&ctx, Op::Uninstall).unwrap();
    let mut journal = fsapi.new_journal("dsh-uninstall").unwrap();
    execute(&fsapi, &mut journal, &plan).unwrap();
    assert_eq!(fs::read(&asar).unwrap(), original);
    assert!(!ctx.dsh_home().join("prompt-inject.md").exists());
    let merged: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(merged["templates"].as_array().unwrap().len(), 1);
    assert_eq!(merged["templates"][0]["id"], "user");
    assert_eq!(merged["defaultTemplate"], "user");
    assert!(!target.verify(&ctx).found);
}
