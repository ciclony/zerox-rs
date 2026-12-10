//! Alvos suportados e o motor que executa planos.
//!
//! Cada alvo produz um `Plan` puro (nenhum I/O) e o motor aplica os passos via
//! `SafeFs`, registrando backups no journal. O mesmo `Plan` serve de dry-run.

mod cursor;
mod doubao;
mod dsh;
mod engine;
mod markdown;
mod workbuddy;
mod zcode;

#[cfg(test)]
mod dsh_tests;

pub use cursor::CursorTarget;
pub use doubao::DoubaoTarget;
pub use dsh::DshTarget;
pub use engine::execute;
pub use markdown::{BlockKind, MarkdownTarget, RootKind};
pub use workbuddy::WorkBuddyTarget;
pub use zcode::ZcodeTarget;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use zx_core::{InjectMode, PromptRef, TargetId, TARGET_IDS};
use zx_patcher::PatchSpec;

pub type Result<T> = std::result::Result<T, TargetError>;

#[derive(Debug, thiserror::Error)]
pub enum TargetError {
    #[error(transparent)]
    Core(#[from] zx_core::Error),
    #[error(transparent)]
    Fs(#[from] zx_fs::FsError),
    #[error(transparent)]
    Patch(#[from] zx_patcher::PatchError),
    #[error(transparent)]
    Cdp(#[from] zx_cdp::CdpError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("alvo não suportado nesta fase: {0}")]
    Unsupported(String),
    #[error("variável de ambiente ausente: {0}")]
    MissingEnv(&'static str),
}

/// Contexto de execução. Todos os caminhos derivam daqui, o que permite
/// apontar a ferramenta para um HOME falso em testes.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub home: PathBuf,
    pub appdata: PathBuf,
    pub localappdata: PathBuf,
    /// Diretório que contém os prompts (`memory/`).
    pub memory_dir: PathBuf,
    /// Biblioteca de skills de origem.
    pub skills_source: PathBuf,
    /// Diretório de journals/backups da ferramenta.
    pub data_dir: PathBuf,
}

impl Ctx {
    pub fn detect(memory_dir: PathBuf, skills_source: PathBuf) -> Result<Self> {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .ok_or(TargetError::MissingEnv("USERPROFILE/HOME"))?;
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"));
        let localappdata = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Local"));
        let data_dir = localappdata.join("ZERO-X");
        Ok(Self {
            home,
            appdata,
            localappdata,
            memory_dir,
            skills_source,
            data_dir,
        })
    }

    pub fn codex_home(&self) -> PathBuf {
        std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.home.join(".codex"))
    }

    pub fn claude_home(&self) -> PathBuf {
        std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.home.join(".claude"))
    }

    pub fn opencode_home(&self) -> PathBuf {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.home.join(".config"))
            .join("opencode")
    }

    pub fn cursor_home(&self) -> PathBuf {
        self.home.join(".cursor")
    }

    pub fn zcode_home(&self) -> PathBuf {
        self.home.join(".zcode")
    }

    pub fn dsh_home(&self) -> PathBuf {
        self.home.join(".dsh")
    }

    pub fn workbuddy_home(&self, id: TargetId) -> PathBuf {
        match id {
            TargetId::WorkBuddyCn => self.home.join(".workbuddy"),
            _ => self.home.join(".workbuddy-ai"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    Install { mode: InjectMode },
    Uninstall,
    RestoreMemory,
}

impl Op {
    pub fn label(self) -> &'static str {
        match self {
            Op::Install { .. } => "instalar",
            Op::Uninstall => "desinstalar",
            Op::RestoreMemory => "restaurar memória",
        }
    }
}

/// Passo de um plano. Tudo que o motor sabe executar.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Step {
    EnsureDir {
        path: PathBuf,
    },
    WriteBlock {
        path: PathBuf,
        kind: BlockKind,
        header: String,
        body: String,
    },
    RemoveBlock {
        path: PathBuf,
        kind: BlockKind,
    },
    WriteText {
        path: PathBuf,
        text: String,
    },
    RemoveFile {
        path: PathBuf,
    },
    CopyTree {
        from: PathBuf,
        to: PathBuf,
    },
    /// Remove no destino apenas os arquivos que também existem na origem.
    RemoveMirrored {
        from: PathBuf,
        to: PathBuf,
    },
    SetConfigLine {
        path: PathBuf,
        key: String,
        value: Option<String>,
        /// Quando definido, só remove/altera a linha se ela contiver este texto.
        only_if_contains: Option<String>,
    },
    SetReadOnly {
        path: PathBuf,
        read_only: bool,
    },
    PatchAsar {
        path: PathBuf,
        spec: Box<PatchSpec>,
    },
    /// Reverte as âncoras de um patch já aplicado.
    RevertAsar {
        path: PathBuf,
        spec: Box<PatchSpec>,
    },
    /// Substitui o system prompt embutido no `zcode.cjs` (fora de `~/.zcode`).
    PatchZcodeJs {
        path: PathBuf,
        prompt: String,
        backup_path: PathBuf,
    },
    /// Restaura um arquivo a partir de um backup próprio (fora do journal).
    RestoreFile {
        path: PathBuf,
        backup_path: PathBuf,
    },
    /// Altera um booleano em JSON preservando a formatação do arquivo.
    JsonSetBool {
        path: PathBuf,
        key: String,
        value: bool,
    },
    /// Adiciona/substitui (`Some`) ou remove (`None`) uma linha que contém
    /// `needle` em um arquivo de texto (ex.: `MEMORY.md`).
    TextListEdit {
        path: PathBuf,
        needle: String,
        line: Option<String>,
    },
    /// Adiciona/remove um template em `dsh-prompt-inject.json`.
    PromptInjectTemplate {
        path: PathBuf,
        id: String,
        name: String,
        text: String,
        make_default: bool,
        remove: bool,
    },
    /// Remove o arquivo apenas se ele contiver a marca (não apaga arquivo do
    /// usuário que só coincidentemente tem o mesmo nome).
    RemoveFileIfContains {
        path: PathBuf,
        needle: String,
    },
    /// Garante o Doubao rodando com porta de depuração.
    EnsureDoubaoDebug {
        port: u16,
        localappdata: PathBuf,
        timeout_secs: u64,
    },
    /// Lê a memória atual (backup na primeira vez), escreve o prompt e relê.
    DoubaoWrite {
        port: u16,
        content: String,
        backup_path: PathBuf,
        state_path: PathBuf,
        source: String,
        sha256: String,
    },
    /// Restaura o backup (ou limpa, se o backup já era uma injeção).
    DoubaoRestore {
        port: u16,
        backup_path: PathBuf,
        state_path: PathBuf,
    },
    External {
        note: String,
    },
}

impl Step {
    pub fn label(&self) -> String {
        match self {
            Step::EnsureDir { path } => format!("criar diretório {}", path.display()),
            Step::WriteBlock { path, .. } => format!("gravar bloco em {}", path.display()),
            Step::RemoveBlock { path, .. } => format!("remover bloco de {}", path.display()),
            Step::WriteText { path, .. } => format!("gravar {}", path.display()),
            Step::RemoveFile { path } => format!("remover {}", path.display()),
            Step::CopyTree { from, to } => {
                format!("copiar {} -> {}", from.display(), to.display())
            }
            Step::RemoveMirrored { from, to } => {
                format!("remover espelho {} -> {}", from.display(), to.display())
            }
            Step::SetConfigLine {
                path, key, value, ..
            } => match value {
                Some(value) => format!("definir {key} em {} ({value})", path.display()),
                None => format!("remover {key} de {}", path.display()),
            },
            Step::SetReadOnly { path, read_only } => format!(
                "marcar {} como {}",
                path.display(),
                if *read_only {
                    "somente leitura"
                } else {
                    "gravável"
                }
            ),
            Step::PatchAsar { path, spec } => {
                format!("aplicar patch {} em {}", spec.id, path.display())
            }
            Step::RevertAsar { path, spec } => {
                format!("reverter patch {} em {}", spec.id, path.display())
            }
            Step::PatchZcodeJs { path, .. } => {
                format!("substituir system prompt em {}", path.display())
            }
            Step::RestoreFile { path, .. } => format!("restaurar {}", path.display()),
            Step::JsonSetBool { path, key, value } => {
                format!("definir {key}={value} em {}", path.display())
            }
            Step::TextListEdit { path, needle, line } => match line {
                Some(_) => format!("indexar {needle} em {}", path.display()),
                None => format!("remover {needle} de {}", path.display()),
            },
            Step::PromptInjectTemplate {
                path, id, remove, ..
            } => {
                if *remove {
                    format!("remover template {id} de {}", path.display())
                } else {
                    format!("gravar template {id} em {}", path.display())
                }
            }
            Step::RemoveFileIfContains { path, needle } => {
                format!("remover {} (só se contiver {needle:?})", path.display())
            }
            Step::EnsureDoubaoDebug { port, .. } => {
                format!("garantir Doubao em modo debug na porta {port}")
            }
            Step::DoubaoWrite { content, .. } => {
                format!(
                    "escrever {} caracteres na memória do Doubao",
                    content.encode_utf16().count()
                )
            }
            Step::DoubaoRestore { .. } => "restaurar memória do Doubao".to_string(),
            Step::External { note } => format!("ação externa: {note}"),
        }
    }
}

/// Plano pronto para exibição (dry-run) ou execução.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub target: TargetId,
    pub op: Op,
    pub steps: Vec<Step>,
    pub prompt: Option<PromptRef>,
    pub notes: Vec<String>,
}

impl Plan {
    pub fn new(target: TargetId, op: Op) -> Self {
        Self {
            target,
            op,
            steps: Vec::new(),
            prompt: None,
            notes: Vec::new(),
        }
    }

    pub fn describe(&self) -> Vec<String> {
        let mut out = vec![format!("{} · {}", self.target.label(), self.op.label())];
        if let Some(prompt) = &self.prompt {
            out.push(format!(
                "prompt: {} ({} caracteres)",
                prompt.name, prompt.chars
            ));
        }
        out.extend(self.steps.iter().map(Step::label));
        out.extend(self.notes.iter().map(|n| format!("nota: {n}")));
        out
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectReport {
    pub target: TargetId,
    pub present: bool,
    pub root: PathBuf,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyReport {
    pub target: TargetId,
    pub checked: bool,
    pub found: bool,
    pub files: Vec<PathBuf>,
    pub note: String,
}

/// Resultado da execução de um plano.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExecReport {
    pub executed: usize,
    pub files: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
    pub notes: Vec<String>,
}

pub trait Target {
    fn id(&self) -> TargetId;
    fn root(&self, ctx: &Ctx) -> PathBuf;
    fn detect(&self, ctx: &Ctx) -> DetectReport;
    fn plan(&self, ctx: &Ctx, op: Op) -> Result<Plan>;
    fn verify(&self, ctx: &Ctx) -> VerifyReport;
}

/// Catálogo de alvos, na ordem exibida pela UI.
pub fn registry(_ctx: &Ctx) -> Vec<Box<dyn Target>> {
    vec![
        Box::new(MarkdownTarget::new(
            TargetId::Codex,
            BlockKind::Codex,
            RootKind::Codex,
            "AGENTS.md",
            Some("skills"),
        )),
        Box::new(MarkdownTarget::new(
            TargetId::Claude,
            BlockKind::Claude,
            RootKind::Claude,
            "CLAUDE.md",
            Some("skills"),
        )),
        Box::new(MarkdownTarget::new(
            TargetId::OpenCode,
            BlockKind::Codex,
            RootKind::OpenCode,
            "AGENTS.md",
            Some("skills"),
        )),
        Box::new(CursorTarget),
        Box::new(ZcodeTarget::new()),
        Box::new(DshTarget::new()),
        Box::new(WorkBuddyTarget::new(TargetId::WorkBuddy)),
        Box::new(WorkBuddyTarget::new(TargetId::WorkBuddyCn)),
        Box::new(DoubaoTarget),
    ]
}

pub fn find_target(ctx: &Ctx, id: TargetId) -> Option<Box<dyn Target>> {
    registry(ctx).into_iter().find(|t| t.id() == id)
}

/// Formata a lista de alvos conhecidos (para `--help` e mensagens).
pub fn known_targets() -> String {
    TARGET_IDS
        .iter()
        .map(|id| id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
