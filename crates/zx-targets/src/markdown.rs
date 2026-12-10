use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use zx_core::block::{BlockSpec, CLAUDE_BLOCK, CODEX_BLOCK};
use zx_core::{discover_prompt, TargetId};

use crate::{Ctx, DetectReport, Op, Plan, Result, Step, Target, VerifyReport};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    Codex,
    Claude,
}

impl BlockKind {
    pub fn spec(self) -> BlockSpec {
        match self {
            BlockKind::Codex => CODEX_BLOCK,
            BlockKind::Claude => CLAUDE_BLOCK,
        }
    }
}

/// Onde o alvo guarda a configuração.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootKind {
    Codex,
    Claude,
    OpenCode,
    ZCode,
    Dsh,
}

impl RootKind {
    pub fn resolve(self, ctx: &Ctx) -> PathBuf {
        match self {
            RootKind::Codex => ctx.codex_home(),
            RootKind::Claude => ctx.claude_home(),
            RootKind::OpenCode => ctx.opencode_home(),
            RootKind::ZCode => ctx.zcode_home(),
            RootKind::Dsh => ctx.dsh_home(),
        }
    }
}

/// Alvo cuja instalação consiste em um bloco marcado em um arquivo markdown
/// (AGENTS.md / CLAUDE.md), opcionalmente acompanhado da biblioteca de skills.
pub struct MarkdownTarget {
    id: TargetId,
    block: BlockKind,
    root_kind: RootKind,
    file_name: &'static str,
    skills_subdir: Option<&'static str>,
}

impl MarkdownTarget {
    pub fn new(
        id: TargetId,
        block: BlockKind,
        root_kind: RootKind,
        file_name: &'static str,
        skills_subdir: Option<&'static str>,
    ) -> Self {
        Self {
            id,
            block,
            root_kind,
            file_name,
            skills_subdir,
        }
    }

    fn instruction_file(&self, ctx: &Ctx) -> PathBuf {
        self.root_kind.resolve(ctx).join(self.file_name)
    }
}

impl Target for MarkdownTarget {
    fn id(&self) -> TargetId {
        self.id
    }

    fn root(&self, ctx: &Ctx) -> PathBuf {
        self.root_kind.resolve(ctx)
    }

    fn detect(&self, ctx: &Ctx) -> DetectReport {
        let root = self.root_kind.resolve(ctx);
        let file = root.join(self.file_name);
        let present = root.exists();
        let detail = if file.exists() {
            format!("{} encontrado", file.display())
        } else if present {
            format!("{} existe; {} ainda não", root.display(), self.file_name)
        } else {
            format!("{} não encontrado", root.display())
        };
        DetectReport {
            target: self.id,
            present,
            root,
            detail,
        }
    }

    fn plan(&self, ctx: &Ctx, op: Op) -> Result<Plan> {
        let root = self.root_kind.resolve(ctx);
        let file = root.join(self.file_name);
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
                    kind: self.block,
                    header: format!(" · {} -->", prompt.name),
                    body,
                });

                if let Some(subdir) = self.skills_subdir {
                    if ctx.skills_source.exists() {
                        plan.steps.push(Step::CopyTree {
                            from: ctx.skills_source.clone(),
                            to: root.join(subdir),
                        });
                    } else {
                        plan.notes.push(format!(
                            "biblioteca de skills não encontrada em {}",
                            ctx.skills_source.display()
                        ));
                    }
                }

                if self.id == TargetId::Codex {
                    plan.steps.push(Step::SetConfigLine {
                        path: root.join("config.toml"),
                        key: "model_instructions_file".into(),
                        value: Some(prompt.path.display().to_string()),
                        only_if_contains: None,
                    });
                }

                plan.notes.push(
                    "conteúdo fora dos marcadores é preservado; reinstalar é idempotente".into(),
                );
            }
            Op::Uninstall => {
                plan.steps.push(Step::RemoveBlock {
                    path: file,
                    kind: self.block,
                });
                if let Some(subdir) = self.skills_subdir {
                    plan.steps.push(Step::RemoveMirrored {
                        from: ctx.skills_source.clone(),
                        to: root.join(subdir),
                    });
                    plan.notes.push(
                        "apenas arquivos espelhados da biblioteca são removidos; skills do usuário ficam"
                            .into(),
                    );
                }
                if self.id == TargetId::Codex {
                    plan.steps.push(Step::SetConfigLine {
                        path: root.join("config.toml"),
                        key: "model_instructions_file".into(),
                        value: None,
                        only_if_contains: Some(ctx.memory_dir.display().to_string()),
                    });
                }
            }
            Op::RestoreMemory => {
                plan.steps.push(Step::RemoveBlock {
                    path: file,
                    kind: self.block,
                });
                plan.notes
                    .push("skills e configurações não foram alteradas".into());
            }
        }

        Ok(plan)
    }

    fn verify(&self, ctx: &Ctx) -> VerifyReport {
        let file = self.instruction_file(ctx);
        let mut report = VerifyReport {
            target: self.id,
            checked: true,
            found: false,
            files: vec![file.clone()],
            note: String::new(),
        };
        if !file.exists() {
            report.note = "arquivo de instruções não existe".into();
            return report;
        }
        match std::fs::read(&file) {
            Ok(bytes) => {
                let text = zx_core::prompt::decode_utf8(&bytes);
                report.found = zx_core::block::find_block(&text, &self.block.spec()).is_some();
                if !report.found {
                    report.note = "marcadores não encontrados".into();
                }
            }
            Err(err) => report.note = format!("falha ao ler: {err}"),
        }
        report
    }
}
