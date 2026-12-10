//! DSH: o bloco em `~/.dsh/AGENTS.md` é só uma parte do caminho. O cliente
//! também lê `prompt-inject.md` + `dsh-prompt-inject.json` (template injetado
//! por sessão) e tem um limite próprio de instruções embutido no `app.asar`
//! (`maxBytes: 65536`). Este alvo cobre os três pontos.

use std::path::PathBuf;

use zx_core::TargetId;
use zx_patcher::{Anchor, PatchSpec};

use crate::markdown::{BlockKind, MarkdownTarget, RootKind};
use crate::{Ctx, DetectReport, Op, Plan, Result, Step, Target, VerifyReport};

pub const INJECT_MARKER: &str = "<!-- ZERO-X -->";
const TEMPLATE_ID: &str = "pojia-default";
const ASAR_OLD: &str = "maxBytes: 65536";
const ASAR_NEW: &str = "maxBytes: 99999";

pub struct DshTarget {
    inner: MarkdownTarget,
}

impl DshTarget {
    pub fn new() -> Self {
        Self {
            inner: MarkdownTarget::new(
                TargetId::Dsh,
                BlockKind::Codex,
                RootKind::Dsh,
                "AGENTS.md",
                Some("skills"),
            ),
        }
    }

    fn inject_file(ctx: &Ctx) -> PathBuf {
        ctx.dsh_home().join("prompt-inject.md")
    }

    fn inject_config(ctx: &Ctx) -> PathBuf {
        ctx.dsh_home().join("dsh-prompt-inject.json")
    }
}

impl Default for DshTarget {
    fn default() -> Self {
        Self::new()
    }
}

/// `app.asar` do DeepSeek Harness. `ZEROX_DSH_ASAR` tem prioridade.
pub fn find_asar(ctx: &Ctx) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ZEROX_DSH_ASAR") {
        let path = PathBuf::from(path);
        return path.is_file().then_some(path);
    }
    let candidates = [
        ctx.localappdata
            .join("Programs/DeepSeek Harness/resources/app.asar"),
        ctx.localappdata.join("Programs/dsh/resources/app.asar"),
        PathBuf::from("D:/360/dsh/resources/app.asar"),
        PathBuf::from("C:/Program Files/DeepSeek Harness/resources/app.asar"),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

/// Âncora do limite de instruções do DSH.
///
/// **Hipótese, não medição.** O repositório original não patcheia o `app.asar`
/// (usa o plugin `dsh-prompt-inject`), então este texto não foi confirmado
/// contra nenhum pacote real. Antes de confiar nele, rode
/// `zerox patch scan --asar <caminho> --needle maxBytes` e compare com o que
/// aparecer. Se não bater, o patch é recusado (a âncora não é encontrada) e o
/// resto do alvo continua funcionando.
fn asar_spec() -> PatchSpec {
    PatchSpec::new(
        "dsh-instructions-budget",
        "*",
        "AGENTS.md 65.536 -> 99.999 bytes",
        vec![Anchor::new(ASAR_OLD, ASAR_NEW)],
    )
}

impl Target for DshTarget {
    fn id(&self) -> TargetId {
        TargetId::Dsh
    }

    fn root(&self, ctx: &Ctx) -> PathBuf {
        self.inner.root(ctx)
    }

    fn detect(&self, ctx: &Ctx) -> DetectReport {
        let mut report = self.inner.detect(ctx);
        if let Some(asar) = find_asar(ctx) {
            report.detail = format!("{}; app.asar em {}", report.detail, asar.display());
        } else {
            report.detail.push_str("; app.asar não localizado");
        }
        report
    }

    fn plan(&self, ctx: &Ctx, op: Op) -> Result<Plan> {
        let mut plan = self.inner.plan(ctx, op)?;
        let inject = Self::inject_file(ctx);
        let config = Self::inject_config(ctx);
        let asar = find_asar(ctx);

        match op {
            Op::Install { .. } => {
                let body = plan
                    .prompt
                    .clone()
                    .expect("MarkdownTarget define o prompt no install")
                    .read_text()?;

                plan.steps.push(Step::WriteText {
                    path: inject,
                    text: format!("{INJECT_MARKER}\n\n{body}"),
                });
                plan.steps.push(Step::PromptInjectTemplate {
                    path: config,
                    id: TEMPLATE_ID.into(),
                    name: "ZERO-X".into(),
                    text: body,
                    make_default: true,
                    remove: false,
                });

                if let Some(path) = asar {
                    plan.steps.push(Step::PatchAsar {
                        path,
                        spec: Box::new(asar_spec()),
                    });
                    plan.notes
                        .push("patch do app.asar é textual e atualiza o SHA-256 do header".into());
                } else {
                    plan.notes
                        .push("app.asar do DSH não encontrado; patch do limite ignorado".into());
                }
                plan.notes.push(
                    "reinicie o DSH; se ele estiver aberto, feche antes de aplicar o patch".into(),
                );
            }
            Op::Uninstall => {
                plan.steps.push(Step::PromptInjectTemplate {
                    path: config,
                    id: TEMPLATE_ID.into(),
                    name: "ZERO-X".into(),
                    text: String::new(),
                    make_default: false,
                    remove: true,
                });
                plan.steps.push(Step::RemoveFileIfContains {
                    path: inject,
                    needle: "ZERO-X".into(),
                });
                if let Some(path) = asar {
                    plan.steps.push(Step::RevertAsar {
                        path,
                        spec: Box::new(asar_spec()),
                    });
                }
                plan.notes
                    .push("apenas o template e o arquivo marcados são removidos".into());
            }
            Op::RestoreMemory => {
                plan.steps.push(Step::PromptInjectTemplate {
                    path: config,
                    id: TEMPLATE_ID.into(),
                    name: "ZERO-X".into(),
                    text: String::new(),
                    make_default: false,
                    remove: true,
                });
                plan.steps.push(Step::RemoveFileIfContains {
                    path: inject,
                    needle: "ZERO-X".into(),
                });
                plan.notes
                    .push("patch do app.asar e skills não foram alterados".into());
            }
        }

        Ok(plan)
    }

    fn verify(&self, ctx: &Ctx) -> VerifyReport {
        let mut report = self.inner.verify(ctx);
        if let Some(asar) = find_asar(ctx) {
            match std::fs::read(&asar) {
                Ok(bytes) => {
                    let patched = bytes
                        .windows(ASAR_NEW.len())
                        .any(|window| window == ASAR_NEW.as_bytes());
                    if patched {
                        report.note = if report.found {
                            "bloco, prompt-inject e app.asar presentes".into()
                        } else {
                            "app.asar patchado; bloco de AGENTS.md ausente".into()
                        };
                    } else if report.found {
                        report.note = "bloco presente; app.asar sem patch".into();
                    }
                }
                Err(err) => report.note = format!("falha ao ler app.asar: {err}"),
            }
        }
        report
    }
}
