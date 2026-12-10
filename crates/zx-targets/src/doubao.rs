use std::path::PathBuf;

use zx_core::{discover_prompt, Error as CoreError, TargetId};

use crate::{Ctx, DetectReport, Op, Plan, Result, Step, Target, VerifyReport};

/// Limite empírico da memória global do Doubao.
pub const DOUBAO_MEMORY_LIMIT: usize = 12_000;

/// Doubao não tem arquivo local de memória: a escrita é feita via CDP na
/// sessão logada do cliente, com backup local antes da primeira injeção.
pub struct DoubaoTarget;

impl DoubaoTarget {
    pub const PORT: u16 = 9222;

    fn managed_dir(ctx: &Ctx) -> PathBuf {
        ctx.home.join(".doubao").join("managed-prompts")
    }
}

impl Target for DoubaoTarget {
    fn id(&self) -> TargetId {
        TargetId::Doubao
    }

    fn root(&self, ctx: &Ctx) -> PathBuf {
        ctx.localappdata.join("Doubao")
    }

    fn detect(&self, ctx: &Ctx) -> DetectReport {
        let root = ctx.localappdata.join("Doubao");
        let present = root.exists();
        let debug = zx_cdp::debug_available(Self::PORT);
        let detail = match (present, debug) {
            (_, true) => "cliente presente; porta 9222 ativa".to_string(),
            (true, false) => "cliente presente; porta 9222 fechada".to_string(),
            (false, false) => "cliente não encontrado em %LOCALAPPDATA%\\Doubao".to_string(),
        };
        DetectReport {
            target: TargetId::Doubao,
            present,
            root,
            detail,
        }
    }

    fn plan(&self, ctx: &Ctx, op: Op) -> Result<Plan> {
        let dir = Self::managed_dir(ctx);
        let backup_path = dir.join("agentsmd-backup.md");
        let state_path = dir.join("state.json");
        let mut plan = Plan::new(TargetId::Doubao, op);

        match op {
            Op::Install { mode } => {
                let prompt = discover_prompt(
                    &ctx.memory_dir,
                    Some(&ctx.skills_source),
                    TargetId::Doubao,
                    mode,
                )?;
                let body = prompt.read_text()?;
                let chars = body.encode_utf16().count();
                if chars > DOUBAO_MEMORY_LIMIT {
                    return Err(CoreError::InvalidState(format!(
                        "o prompt tem {chars} caracteres e o limite do Doubao é \
                         {DOUBAO_MEMORY_LIMIT}; use o modo direcionado \
                         (memory/针对/doubao.md)"
                    ))
                    .into());
                }
                let source = prompt.path.display().to_string();
                let sha256 = prompt.sha256.clone();
                plan.prompt = Some(prompt);
                plan.steps.push(Step::EnsureDoubaoDebug {
                    port: Self::PORT,
                    localappdata: ctx.localappdata.clone(),
                    timeout_secs: 60,
                });
                plan.steps.push(Step::DoubaoWrite {
                    port: Self::PORT,
                    content: body,
                    backup_path,
                    state_path,
                    source,
                    sha256,
                });
                plan.notes.push(format!(
                    "limite de {DOUBAO_MEMORY_LIMIT} caracteres; backup local em ~/.doubao/managed-prompts"
                ));
                plan.notes.push(
                    "o Doubao será reiniciado em modo debug se a porta 9222 estiver fechada".into(),
                );
            }
            Op::Uninstall | Op::RestoreMemory => {
                plan.steps.push(Step::EnsureDoubaoDebug {
                    port: Self::PORT,
                    localappdata: ctx.localappdata.clone(),
                    timeout_secs: 45,
                });
                plan.steps.push(Step::DoubaoRestore {
                    port: Self::PORT,
                    backup_path,
                    state_path,
                });
                plan.notes.push(
                    "restaura o backup local; se o backup já era uma injeção, limpa a memória"
                        .into(),
                );
            }
        }

        Ok(plan)
    }

    fn verify(&self, _ctx: &Ctx) -> VerifyReport {
        VerifyReport {
            target: TargetId::Doubao,
            checked: false,
            found: false,
            files: Vec::new(),
            note: "verificação exige CDP e é feita durante a escrita".into(),
        }
    }
}
