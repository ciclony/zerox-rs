use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::target::{InjectMode, TargetId};
use crate::PromptRef;

/// Estado exibido pela UI: alvo -> nome do prompt ativo.
///
/// Compatível com o `fj_desktop_state.json` da versão Electron.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppState {
    #[serde(default)]
    pub installed: BTreeMap<String, String>,
    #[serde(default)]
    pub version: String,
}

impl AppState {
    pub fn is_installed(&self, target: TargetId) -> bool {
        self.installed.contains_key(target.as_str())
    }
}

/// Pré-imagem de um arquivo tocado por uma instalação.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FilePreImage {
    pub path: PathBuf,
    /// `false` quando o arquivo não existia antes da operação.
    pub existed: bool,
    /// Backup da versão anterior, quando `existed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Registro de um patch aplicado.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PatchRecord {
    pub client: TargetId,
    pub patch_id: String,
    pub file: PathBuf,
    pub backup: Option<PathBuf>,
    pub old_hash: String,
    pub new_hash: String,
}

/// Estado durável de uma instalação, gravado ao lado da configuração do alvo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstallState {
    pub installed_at: String,
    pub target: TargetId,
    pub mode: InjectMode,
    pub prompt: PromptRef,
    #[serde(default)]
    pub created_files: Vec<PathBuf>,
    #[serde(default)]
    pub modified_files: Vec<FilePreImage>,
    #[serde(default)]
    pub blocked_skills: Vec<String>,
    #[serde(default)]
    pub patches: Vec<PatchRecord>,
    #[serde(default)]
    pub verified: bool,
}

impl InstallState {
    pub fn new(target: TargetId, mode: InjectMode, prompt: PromptRef) -> Self {
        Self {
            installed_at: crate::now_rfc3339(),
            target,
            mode,
            prompt,
            created_files: Vec::new(),
            modified_files: Vec::new(),
            blocked_skills: Vec::new(),
            patches: Vec::new(),
            verified: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_legacy_state_without_version() {
        let state: AppState =
            serde_json::from_str(r#"{"installed":{"codex":"prompt.md"}}"#).unwrap();
        assert_eq!(
            state.installed.get("codex").map(String::as_str),
            Some("prompt.md")
        );
        assert!(state.version.is_empty());
    }

    #[test]
    fn roundtrips_install_state() {
        let prompt = PromptRef {
            path: PathBuf::from("memory/prompt.md"),
            name: "prompt.md".into(),
            chars: 10,
            sha256: "abc".into(),
        };
        let state = InstallState::new(TargetId::Codex, InjectMode::Full, prompt);
        let json = serde_json::to_string(&state).unwrap();
        let back: InstallState = serde_json::from_str(&json).unwrap();
        assert_eq!(back.target, TargetId::Codex);
        assert_eq!(back.mode, InjectMode::Full);
    }
}
