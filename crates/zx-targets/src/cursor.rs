use std::path::PathBuf;

use zx_core::{discover_prompt, TargetId};

use crate::{Ctx, DetectReport, Op, Plan, Result, Step, Target, VerifyReport};

/// Cursor usa arquivos `.mdc` em `~/.cursor/rules/`.
pub struct CursorTarget;

impl CursorTarget {
    fn rule_file(ctx: &Ctx) -> PathBuf {
        ctx.cursor_home().join("rules").join("zero-x.mdc")
    }
}

impl Target for CursorTarget {
    fn id(&self) -> TargetId {
        TargetId::Cursor
    }

    fn root(&self, ctx: &Ctx) -> PathBuf {
        ctx.cursor_home()
    }

    fn detect(&self, ctx: &Ctx) -> DetectReport {
        let root = ctx.cursor_home();
        let present = root.exists();
        DetectReport {
            target: TargetId::Cursor,
            present,
            root,
            detail: if present {
                "diretório do Cursor encontrado".into()
            } else {
                "diretório ~/.cursor não encontrado".into()
            },
        }
    }

    fn plan(&self, ctx: &Ctx, op: Op) -> Result<Plan> {
        let file = Self::rule_file(ctx);
        let mut plan = Plan::new(TargetId::Cursor, op);
        match op {
            Op::Install { mode } => {
                let prompt = discover_prompt(
                    &ctx.memory_dir,
                    Some(&ctx.skills_source),
                    TargetId::Cursor,
                    mode,
                )?;
                let body = prompt.read_text()?;
                plan.prompt = Some(prompt);
                let text = format!(
                    "---\ndescription: ZERO-X prompt\noutput: prompt\nalwaysApply: true\n---\n\n{}\n",
                    body.trim_end()
                );
                plan.steps.push(Step::EnsureDir {
                    path: ctx.cursor_home().join("rules"),
                });
                plan.steps.push(Step::WriteText { path: file, text });
                plan.notes
                    .push("Cursor não tem mecanismo de skills; apenas a regra é escrita".into());
            }
            Op::Uninstall | Op::RestoreMemory => {
                plan.steps.push(Step::RemoveFile { path: file });
            }
        }
        Ok(plan)
    }

    fn verify(&self, ctx: &Ctx) -> VerifyReport {
        let file = Self::rule_file(ctx);
        VerifyReport {
            target: TargetId::Cursor,
            checked: true,
            found: file.exists(),
            files: vec![file.clone()],
            note: if file.exists() {
                String::new()
            } else {
                "regra não encontrada".into()
            },
        }
    }
}
