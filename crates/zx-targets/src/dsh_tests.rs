//! Testes ponta a ponta do alvo DSH: asar sintético, ciclo instalar →
//! verificar → desinstalar, e o caso em que a âncora não existe no pacote.
//!
//! Ficam num arquivo separado para não poluir `dsh.rs` com um builder de asar
//! que só serve a teste.

use std::path::PathBuf;

use zx_core::{sha256_hex, InjectMode};
use zx_fs::SafeFs;

use crate::dsh::{find_asar, INJECT_MARKER};
use crate::{execute, Ctx, DshTarget, Op, Plan, Step, Target};

struct Sandbox {
    root: PathBuf,
}

/// `ZEROX_DSH_ASAR` é global no processo; os testes que mexem nela precisam
/// rodar um de cada vez, senão um apaga a variável do outro.
static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn env_guard() -> std::sync::MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner())
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("zx-dsh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home/.dsh")).unwrap();
        std::fs::create_dir_all(root.join("memory/针对")).unwrap();
        std::fs::create_dir_all(root.join("data/journal")).unwrap();
        std::fs::write(root.join("memory/针对/dsh.md"), "# prompt do DSH\n").unwrap();
        Self { root }
    }

    fn ctx(&self) -> Ctx {
        Ctx {
            home: self.root.join("home"),
            appdata: self.root.join("appdata"),
            localappdata: self.root.join("local"),
            memory_dir: self.root.join("memory"),
            skills_source: self.root.join("skills"),
            data_dir: self.root.join("data"),
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn build_asar(files: &[(&str, &[u8])]) -> Vec<u8> {
    fn insert(
        files: &mut serde_json::Map<String, serde_json::Value>,
        parts: &[&str],
        node: serde_json::Value,
    ) {
        if parts.len() == 1 {
            files.insert(parts[0].to_string(), node);
            return;
        }
        let child = files
            .entry(parts[0].to_string())
            .or_insert_with(|| serde_json::json!({ "files": {} }))
            .as_object_mut()
            .unwrap()
            .entry("files")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .unwrap();
        insert(child, &parts[1..], node);
    }

    let mut header_files = serde_json::Map::new();
    let mut content = Vec::new();
    for (path, bytes) in files {
        insert(
            &mut header_files,
            &path.split('/').collect::<Vec<_>>(),
            serde_json::json!({
                "size": bytes.len(),
                "offset": content.len().to_string(),
                "integrity": { "algorithm": "SHA256", "hash": sha256_hex(bytes) }
            }),
        );
        content.extend_from_slice(bytes);
    }
    let json = serde_json::to_vec(&serde_json::json!({ "files": header_files })).unwrap();
    let mut out = Vec::new();
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&((json.len() + 8) as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(&content);
    out
}

fn run(ctx: &Ctx, plan: &Plan) {
    let fsapi = SafeFs::new(ctx.data_dir.join("journal")).unwrap();
    let mut journal = fsapi.new_journal("teste-dsh").unwrap();
    execute(&fsapi, &mut journal, plan).expect("execução do plano");
}

fn plan_for(ctx: &Ctx, op: Op) -> Plan {
    DshTarget::new().plan(ctx, op).expect("plano")
}

#[test]
fn install_patches_asar_and_uninstall_restores_it() {
    let _guard = env_guard();
    let sandbox = Sandbox::new("ciclo");
    let ctx = sandbox.ctx();

    let asar_path = sandbox.path("local/Programs/dsh/resources/app.asar");
    std::fs::create_dir_all(asar_path.parent().unwrap()).unwrap();
    let original = build_asar(&[
        ("main.js", b"console.log('agente');"),
        (
            "dist/instructions.js",
            b"const cfg = { maxBytes: 65536, strict: true };",
        ),
    ]);
    std::fs::write(&asar_path, &original).unwrap();

    // `ZEROX_DSH_ASAR` tem prioridade sobre os caminhos de instalação.
    std::env::set_var("ZEROX_DSH_ASAR", &asar_path);
    assert_eq!(find_asar(&ctx), Some(asar_path.clone()));

    run(
        &ctx,
        &plan_for(
            &ctx,
            Op::Install {
                mode: InjectMode::Targeted,
            },
        ),
    );

    let agents = std::fs::read_to_string(sandbox.path("home/.dsh/AGENTS.md")).unwrap();
    assert!(agents.contains("ZERO-X"), "AGENTS.md sem bloco: {agents}");

    let inject = std::fs::read_to_string(sandbox.path("home/.dsh/prompt-inject.md")).unwrap();
    assert!(inject.starts_with(INJECT_MARKER));
    assert!(inject.contains("# prompt do DSH"));

    let template =
        std::fs::read_to_string(sandbox.path("home/.dsh/dsh-prompt-inject.json")).unwrap();
    assert!(template.contains("pojia-default"));
    assert!(template.contains("ZERO-X"));

    let patched = std::fs::read(&asar_path).unwrap();
    assert_ne!(patched, original, "asar não foi alterado");
    let asar = zx_patcher::Asar::parse(patched).unwrap();
    assert_eq!(
        asar.read_file("dist/instructions.js").unwrap(),
        b"const cfg = { maxBytes: 99999, strict: true };"
    );
    // O hash do header tem que acompanhar o conteúdo, senão o Electron recusa.
    asar.verify("dist/instructions.js").unwrap();
    assert_eq!(
        asar.read_file("main.js").unwrap(),
        b"console.log('agente');"
    );

    let report = DshTarget::new().verify(&ctx);
    assert!(report.found, "verify não achou o bloco: {}", report.note);
    assert!(
        report.note.contains("app.asar"),
        "nota inesperada: {}",
        report.note
    );

    run(&ctx, &plan_for(&ctx, Op::Uninstall));

    let restored = std::fs::read(&asar_path).unwrap();
    assert_eq!(
        sha256_hex(&restored),
        sha256_hex(&original),
        "asar não voltou ao original"
    );
    assert!(
        !sandbox.path("home/.dsh/prompt-inject.md").exists(),
        "prompt-inject.md ficou para trás"
    );
    // O AGENTS.md não existia antes da instalação: sem conteúdo do usuário o
    // arquivo é removido junto com o bloco, em vez de ficar vazio.
    let agents_path = sandbox.path("home/.dsh/AGENTS.md");
    if agents_path.exists() {
        let agents_after = std::fs::read_to_string(&agents_path).unwrap();
        assert!(!agents_after.contains("ZERO-X"), "bloco não foi removido");
        assert!(
            agents_after.trim().is_empty(),
            "sobrou conteúdo: {agents_after}"
        );
    }
}

#[test]
fn install_without_asar_still_plans_and_warns() {
    let _guard = env_guard();
    let sandbox = Sandbox::new("sem-asar");
    let ctx = sandbox.ctx();
    std::env::remove_var("ZEROX_DSH_ASAR");
    // O `localappdata` do sandbox não tem o DSH instalado.
    assert!(find_asar(&ctx).is_none());

    let plan = plan_for(
        &ctx,
        Op::Install {
            mode: InjectMode::Targeted,
        },
    );
    let steps = plan.describe();
    assert!(
        steps
            .iter()
            .any(|l| l.contains("app.asar do DSH não encontrado")),
        "faltou o aviso: {steps:?}"
    );
    assert!(
        !plan
            .steps
            .iter()
            .any(|s| matches!(s, Step::PatchAsar { .. })),
        "não deveria patchear sem asar"
    );
}

#[test]
fn missing_anchor_is_detectable_before_patching() {
    let _guard = env_guard();
    let sandbox = Sandbox::new("ancora");
    let ctx = sandbox.ctx();
    let asar_path = sandbox.path("local/Programs/dsh/resources/app.asar");
    std::fs::create_dir_all(asar_path.parent().unwrap()).unwrap();
    // Pacote de outra versão: a âncora embutida não existe.
    std::fs::write(
        &asar_path,
        build_asar(&[("dist/instructions.js", b"const cfg = { maxBytes: 4096 };")]),
    )
    .unwrap();
    std::env::set_var("ZEROX_DSH_ASAR", &asar_path);

    let plan = plan_for(
        &ctx,
        Op::Install {
            mode: InjectMode::Targeted,
        },
    );
    let spec = plan
        .steps
        .iter()
        .find_map(|step| match step {
            Step::PatchAsar { spec, .. } => Some(spec.clone()),
            _ => None,
        })
        .expect("patch no plano");

    // É esse o teste que `zerox patch scan --needle maxBytes` faz manualmente.
    let bytes = std::fs::read(&asar_path).unwrap();
    let hits = zx_patcher::Asar::parse(bytes)
        .unwrap()
        .find_files_containing(spec.anchors[0].old.as_bytes())
        .unwrap();
    assert!(
        hits.is_empty(),
        "a âncora embutida não deveria existir neste pacote: {hits:?}"
    );
}
