use std::path::PathBuf;

use zx_core::{discover_prompt, TargetId};

use crate::{BlockKind, Ctx, DetectReport, Op, Plan, Result, Step, Target, VerifyReport};

/// WorkBuddy (intl e CN): memória em arquivo + skills.
///
/// A memória de conta (`memory/<uid>_memory.md`) é específica da instalação do
/// usuário; nesta fase escrevemos apenas `MEMORY.md` (memória de arquivo, que a
/// própria documentação do WorkBuddy manda ler a cada turno). O arquivo de
/// conta exige descobrir o `uid` e é tratado como evolução futura.
pub struct WorkBuddyTarget {
    id: TargetId,
}

impl WorkBuddyTarget {
    pub fn new(id: TargetId) -> Self {
        Self { id }
    }

    fn memory_file(&self, ctx: &Ctx) -> PathBuf {
        ctx.workbuddy_home(self.id).join("MEMORY.md")
    }
}

impl Target for WorkBuddyTarget {
    fn id(&self) -> TargetId {
        self.id
    }

    fn root(&self, ctx: &Ctx) -> PathBuf {
        ctx.workbuddy_home(self.id)
    }

    fn detect(&self, ctx: &Ctx) -> DetectReport {
        let root = ctx.workbuddy_home(self.id);
        DetectReport {
            target: self.id,
            present: root.exists(),
            root: root.clone(),
            detail: if root.exists() {
                format!("{} encontrado", root.display())
            } else {
                format!("{} não encontrado", root.display())
            },
        }
    }

    fn plan(&self, ctx: &Ctx, op: Op) -> Result<Plan> {
        let root = ctx.workbuddy_home(self.id);
        let file = root.join("MEMORY.md");
        let mut plan = Plan::new(self.id, op);

        match op {
            Op::Install { mode } => {
                let prompt =
                    discover_prompt(&ctx.memory_dir, Some(&ctx.skills_source), self.id, mode)?;
                let body = prompt.read_text()?;
                plan.prompt = Some(prompt.clone());
                plan.steps.push(Step::EnsureDir { path: root.clone() });
                plan.steps.push(Step::WriteBlock {
                    path: file,
                    kind: BlockKind::Codex,
                    header: format!(" · {} -->", prompt.name),
                    body,
                });
                if ctx.skills_source.exists() {
                    plan.steps.push(Step::CopyTree {
                        from: ctx.skills_source.clone(),
                        to: root.join("skills"),
                    });
                }
                plan.notes.push(
                    "memória de conta (`memory/<uid>_memory.md`) não é tocada nesta fase".into(),
                );
            }
            Op::Uninstall => {
                plan.steps.push(Step::RemoveBlock {
                    path: file,
                    kind: BlockKind::Codex,
                });
                plan.steps.push(Step::RemoveMirrored {
                    from: ctx.skills_source.clone(),
                    to: root.join("skills"),
                });
            }
            Op::RestoreMemory => {
                plan.steps.push(Step::RemoveBlock {
                    path: file,
                    kind: BlockKind::Codex,
                });
            }
        }

        Ok(plan)
    }

    fn verify(&self, ctx: &Ctx) -> VerifyReport {
        let file = self.memory_file(ctx);
        let found = file
            .exists()
            .then(|| std::fs::read(&file).ok())
            .flatten()
            .map(|bytes| {
                let text = zx_core::prompt::decode_utf8(&bytes);
                zx_core::block::find_block(&text, &BlockKind::Codex.spec()).is_some()
            })
            .unwrap_or(false);
        VerifyReport {
            target: self.id,
            checked: true,
            found,
            files: vec![file],
            note: if found {
                String::new()
            } else {
                "MEMORY.md sem bloco ZERO-X".into()
            },
        }
    }
}
