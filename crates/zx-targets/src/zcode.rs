//! ZCode: além do bloco em `AGENTS.md`, o sistema carrega dois pontos
//! próprios do cliente:
//!
//! - `resources/glm/zcode.cjs` (fora de `~/.zcode`): system prompt embutido
//!   na função `u9o`, o prefixo `s9o` e o `beforeDefault`;
//! - `~/.zcode/cli/memories/global/memory/`: memória global indexada em
//!   `MEMORY.md`, habilitada por `memoryEnabled` em `v2/setting.json`.
//!
//! O patch do JS é textual e só troca a função inteira, mantendo tamanho
//! livre (não é asar); o backup fica em `~/.zcode/managed-prompts/`.

use std::path::PathBuf;

use zx_core::TargetId;

use crate::markdown::{BlockKind, MarkdownTarget, RootKind};
use crate::{Ctx, DetectReport, Op, Plan, Result, Step, Target, VerifyReport};

/// Marcador que identifica um `zcode.cjs` já patchado por nós.
pub const CJS_MARKER: &str = "/* ZERO-X */";

const MEMORY_NAME: &str = "seagull-agents.md";
const MEMORY_LINE: &str = "- [seagull-agents](seagull-agents.md) - ZERO-X memory";

pub struct ZcodeTarget {
    inner: MarkdownTarget,
}

impl ZcodeTarget {
    pub fn new() -> Self {
        Self {
            inner: MarkdownTarget::new(
                TargetId::ZCode,
                BlockKind::Codex,
                RootKind::ZCode,
                "AGENTS.md",
                Some("skills"),
            ),
        }
    }

    fn memory_file(ctx: &Ctx) -> PathBuf {
        ctx.zcode_home()
            .join("cli/memories/global/memory")
            .join(MEMORY_NAME)
    }

    fn index_file(ctx: &Ctx) -> PathBuf {
        ctx.zcode_home()
            .join("cli/memories/global/memory/MEMORY.md")
    }

    fn setting_file(ctx: &Ctx) -> PathBuf {
        ctx.zcode_home().join("v2/setting.json")
    }

    fn backup_file(ctx: &Ctx) -> PathBuf {
        ctx.zcode_home().join("managed-prompts/zcode.cjs.bak")
    }
}

impl Default for ZcodeTarget {
    fn default() -> Self {
        Self::new()
    }
}

/// Locais onde o `zcode.cjs` costuma ficar. `ZEROX_ZCODE_CJS` tem prioridade.
pub fn find_cjs(ctx: &Ctx) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ZEROX_ZCODE_CJS") {
        let path = PathBuf::from(path);
        return path.is_file().then_some(path);
    }
    let candidates = [
        ctx.localappdata
            .join("Programs/ZCode/resources/glm/zcode.cjs"),
        ctx.appdata.join("ZCode/resources/glm/zcode.cjs"),
        PathBuf::from("C:/Program Files/ZCode/resources/glm/zcode.cjs"),
        PathBuf::from("C:/Program Files (x86)/ZCode/resources/glm/zcode.cjs"),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

/// Substitui o system prompt do ZCode. Devolve `None` quando o padrão não
/// existe (versão diferente). Reaplicar com outro prompt atualiza o texto.
pub fn patch_system_prompt(content: &str, prompt: &str) -> Option<String> {
    let start = content.find("function u9o")?;
    let end = start + content[start..].find("function Alt")?;
    let json = serde_json::to_string(prompt).ok()?;
    let func = format!("function u9o(e){{return{json}}}{CJS_MARKER}");

    let mut out = String::with_capacity(content.len() + func.len());
    out.push_str(&content[..start]);
    out.push_str(&func);
    out.push_str(&content[end..]);

    out = out.replace(
        "s9o=\"You are ZCode, an interactive coding agent\"",
        "s9o=\"\"",
    );

    // Zera o `beforeDefault` do preset embutido, preservando o resto do objeto.
    if let Some(anchor) = out.find("Xlt={") {
        if let Some(bd_rel) = out[anchor..].find("beforeDefault:[") {
            let bd = anchor + bd_rel;
            if let Some(join_rel) = out[bd..].find(".join") {
                let join = bd + join_rel;
                if let Some(close_rel) = out[bd..join].rfind(']') {
                    let close = bd + close_rel;
                    out.replace_range(bd..=close, "beforeDefault:[]");
                }
            }
        }
    }

    Some(out)
}

impl Target for ZcodeTarget {
    fn id(&self) -> TargetId {
        TargetId::ZCode
    }

    fn root(&self, ctx: &Ctx) -> PathBuf {
        self.inner.root(ctx)
    }

    fn detect(&self, ctx: &Ctx) -> DetectReport {
        let mut report = self.inner.detect(ctx);
        if let Some(cjs) = find_cjs(ctx) {
            report.detail = format!("{}; system prompt em {}", report.detail, cjs.display());
        } else {
            report.detail.push_str("; zcode.cjs não localizado");
        }
        report
    }

    fn plan(&self, ctx: &Ctx, op: Op) -> Result<Plan> {
        let mut plan = self.inner.plan(ctx, op)?;
        let memory = Self::memory_file(ctx);
        let index = Self::index_file(ctx);
        let backup = Self::backup_file(ctx);

        match op {
            Op::Install { .. } => {
                let prompt = plan
                    .prompt
                    .clone()
                    .expect("MarkdownTarget define o prompt no install");
                let body = prompt.read_text()?;

                if let Some(cjs) = find_cjs(ctx) {
                    plan.steps.push(Step::PatchZcodeJs {
                        path: cjs.clone(),
                        prompt: body.clone(),
                        backup_path: backup,
                    });
                    plan.notes.push(format!(
                        "system prompt do ZCode será substituído em {} (backup em ~/.zcode/managed-prompts)",
                        cjs.display()
                    ));
                } else {
                    plan.notes
                        .push("zcode.cjs não encontrado; patch do system prompt ignorado".into());
                }

                let memory_text =
                    format!("---\nname: seagull-agents\ndescription: ZERO-X memory\n---\n\n{body}");
                plan.steps.push(Step::WriteText {
                    path: memory.clone(),
                    text: memory_text,
                });
                plan.steps.push(Step::TextListEdit {
                    path: index,
                    needle: MEMORY_NAME.into(),
                    line: Some(MEMORY_LINE.into()),
                });
                plan.steps.push(Step::JsonSetBool {
                    path: Self::setting_file(ctx),
                    key: "memoryEnabled".into(),
                    value: true,
                });
                plan.notes
                    .push("reinicie o ZCode para carregar o system prompt e a memória".into());
            }
            Op::Uninstall => {
                if let Some(cjs) = find_cjs(ctx) {
                    plan.steps.push(Step::RestoreFile {
                        path: cjs,
                        backup_path: backup,
                    });
                } else {
                    plan.notes.push(
                        "zcode.cjs não localizado; backup em ~/.zcode/managed-prompts não foi tocado"
                            .into(),
                    );
                }
                plan.steps.push(Step::RemoveFile { path: memory });
                plan.steps.push(Step::TextListEdit {
                    path: index,
                    needle: MEMORY_NAME.into(),
                    line: None,
                });
                plan.notes.push(
                    "memoryEnabled em setting.json não é alterado; skills do usuário ficam".into(),
                );
            }
            Op::RestoreMemory => {
                plan.steps.push(Step::RemoveFile { path: memory });
                plan.steps.push(Step::TextListEdit {
                    path: index,
                    needle: MEMORY_NAME.into(),
                    line: None,
                });
                plan.notes
                    .push("system prompt e skills não foram alterados".into());
            }
        }

        Ok(plan)
    }

    fn verify(&self, ctx: &Ctx) -> VerifyReport {
        let mut report = self.inner.verify(ctx);
        if let Some(cjs) = find_cjs(ctx) {
            match std::fs::read(&cjs) {
                Ok(bytes) => {
                    let text = zx_core::prompt::decode_utf8(&bytes);
                    if text.contains(CJS_MARKER) {
                        report.note = if report.found {
                            "bloco e system prompt presentes".into()
                        } else {
                            "system prompt patchado; bloco de AGENTS.md ausente".into()
                        };
                    } else if report.found {
                        report.note = "bloco presente; zcode.cjs sem patch".into();
                    }
                }
                Err(err) => report.note = format!("falha ao ler zcode.cjs: {err}"),
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"var s9o="You are ZCode, an interactive coding agent";
function u9o(e){return"antigo"}
function Alt(){return 1}
var Xlt={a:1,beforeDefault:["x","y"].join("\n"),c:2};
"#;

    #[test]
    fn replaces_system_prompt_and_marker() {
        let patched = patch_system_prompt(SAMPLE, "novo prompt").unwrap();
        assert!(patched.contains(CJS_MARKER));
        assert!(patched.contains(r#"function u9o(e){return"novo prompt"}"#));
        assert!(patched.contains(r#"s9o="""#));
        assert!(patched.contains("beforeDefault:[]"));
    }

    #[test]
    fn reapplying_is_idempotent() {
        let once = patch_system_prompt(SAMPLE, "prompt").unwrap();
        let twice = patch_system_prompt(&once, "prompt").unwrap();
        assert_eq!(once, twice);
    }

    #[test]
    fn reapplying_updates_the_prompt() {
        let once = patch_system_prompt(SAMPLE, "v1").unwrap();
        let twice = patch_system_prompt(&once, "v2").unwrap();
        assert!(twice.contains(r#"return"v2""#));
        assert!(!twice.contains(r#"return"v1""#));
    }

    #[test]
    fn returns_none_on_unknown_layout() {
        assert!(patch_system_prompt("console.log(1)", "x").is_none());
        assert!(patch_system_prompt("function u9o(e){}", "x").is_none());
    }

    #[test]
    fn escapes_prompt_json() {
        let patched = patch_system_prompt(SAMPLE, "linha \"citada\"\ne outra").unwrap();
        assert!(patched.contains(r#"\n"#));
        assert!(patched.contains(r#"\""#));
    }
}
