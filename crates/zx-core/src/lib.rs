//! Domínio puro do ZERO-X: tipos, descoberta de prompts, motor de blocos
//! marcados e modelos de estado. Nada aqui toca o disco.

pub mod block;
pub mod mcp;
pub mod prompt;
pub mod skills;
pub mod state;
pub mod target;

pub use block::{upsert_block, BlockSpec, StripOutcome};
pub use mcp::{merge_mcp_servers, McpServer};
pub use prompt::{discover_prompt, PromptRef};
pub use skills::{is_reserved_windows_name, parse_skill_header, SkillMeta};
pub use state::{AppState, InstallState};
pub use target::{InjectMode, TargetId, TARGET_IDS};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("alvo desconhecido: {0}")]
    UnknownTarget(String),
    #[error("prompt não encontrado em {0} (modo {1})")]
    PromptMissing(String, &'static str),
    #[error("caminho inválido: {0}")]
    InvalidPath(String),
    #[error("estado inválido: {0}")]
    InvalidState(String),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Normaliza quebras de linha para comparação textual.
pub fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// Compara dois textos ignorando CRLF e espaços nas pontas.
pub fn text_eq(a: &str, b: &str) -> bool {
    normalize_newlines(a).trim() == normalize_newlines(b).trim()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn timestamp_slug() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}
