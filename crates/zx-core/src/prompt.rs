use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::target::{InjectMode, TargetId};
use crate::{sha256_hex, Error};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptRef {
    pub path: PathBuf,
    pub name: String,
    pub chars: usize,
    pub sha256: String,
}

impl PromptRef {
    pub fn from_path(path: impl Into<PathBuf>) -> Result<Self, Error> {
        let path = path.into();
        let bytes = std::fs::read(&path)?;
        let text = decode_utf8(&bytes);
        let chars = text.trim().chars().count();
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "prompt.md".to_string());
        Ok(Self {
            path,
            name,
            chars,
            sha256: sha256_hex(bytes.as_slice()),
        })
    }

    pub fn read_text(&self) -> Result<String, Error> {
        let bytes = std::fs::read(&self.path)?;
        Ok(decode_utf8(&bytes))
    }
}

/// Decodifica UTF-8 tolerando BOM.
pub fn decode_utf8(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// Descobre o prompt a usar, seguindo a regra do projeto original:
///
/// - modo `Full`: primeiro `.md` não vazio em `memory/`, exceto `README.md`;
/// - modo `Targeted`: `memory/针对/<alvo>.md` (e `workbuddy-2k.md` para
///   WorkBuddy), depois `memory/针对/默认.md`;
/// - fallback final: `skills/zerox-core/SKILL.md`.
pub fn discover_prompt(
    memory_dir: &Path,
    skills_dir: Option<&Path>,
    target: TargetId,
    mode: InjectMode,
) -> Result<PromptRef, Error> {
    match mode {
        InjectMode::Full => {
            let mut names = list_md(memory_dir)?;
            names.retain(|n| !n.eq_ignore_ascii_case("README.md"));
            for name in names {
                let path = memory_dir.join(&name);
                if is_non_empty(&path) {
                    return PromptRef::from_path(path);
                }
            }
            Err(Error::PromptMissing(
                memory_dir.display().to_string(),
                "full",
            ))
        }
        InjectMode::Targeted => {
            let dir = memory_dir.join("针对");
            let mut candidates: Vec<String> = Vec::new();
            if matches!(target, TargetId::WorkBuddy | TargetId::WorkBuddyCn) {
                candidates.push("workbuddy-2k.md".to_string());
            }
            candidates.push(format!("{}.md", target.as_str()));
            candidates.push("默认.md".to_string());

            for name in candidates {
                let path = dir.join(&name);
                if is_non_empty(&path) {
                    return PromptRef::from_path(path);
                }
            }

            if let Some(skills) = skills_dir {
                let core = skills.join("zerox-core").join("SKILL.md");
                if is_non_empty(&core) {
                    return PromptRef::from_path(core);
                }
            }

            Err(Error::PromptMissing(dir.display().to_string(), "targeted"))
        }
    }
}

fn list_md(dir: &Path) -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("md"))
            .unwrap_or(false)
        {
            names.push(entry.file_name().to_string_lossy().to_string());
        }
    }
    names.sort();
    Ok(names)
}

fn is_non_empty(path: &Path) -> bool {
    match std::fs::read(path) {
        Ok(bytes) => !decode_utf8(&bytes).trim().is_empty(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn full_prefers_first_non_empty_non_readme() {
        let dir = tempfile_dir();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("README.md"), "ignorar").unwrap();
        fs::write(dir.join("10-vazio.md"), "   ").unwrap();
        fs::write(dir.join("20-ok.md"), "conteudo").unwrap();
        let p = discover_prompt(&dir, None, TargetId::Codex, InjectMode::Full).unwrap();
        assert_eq!(p.name, "20-ok.md");
        assert_eq!(p.chars, 8);
    }

    #[test]
    fn full_errors_when_empty() {
        let dir = tempfile_dir();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("README.md"), "x").unwrap();
        assert!(discover_prompt(&dir, None, TargetId::Codex, InjectMode::Full).is_err());
    }

    #[test]
    fn targeted_uses_target_file_then_default() {
        let dir = tempfile_dir();
        let t = dir.join("针对");
        fs::create_dir_all(&t).unwrap();
        fs::write(t.join("codex.md"), "curto").unwrap();
        fs::write(t.join("默认.md"), "padrao").unwrap();
        let p = discover_prompt(&dir, None, TargetId::Codex, InjectMode::Targeted).unwrap();
        assert_eq!(p.name, "codex.md");

        let p = discover_prompt(&dir, None, TargetId::Claude, InjectMode::Targeted).unwrap();
        assert_eq!(p.name, "默认.md");
    }

    #[test]
    fn targeted_prefers_workbuddy_2k() {
        let dir = tempfile_dir();
        let t = dir.join("针对");
        fs::create_dir_all(&t).unwrap();
        fs::write(t.join("workbuddy-2k.md"), "2k").unwrap();
        fs::write(t.join("workbuddy.md"), "longo").unwrap();
        let p = discover_prompt(&dir, None, TargetId::WorkBuddy, InjectMode::Targeted).unwrap();
        assert_eq!(p.name, "workbuddy-2k.md");
    }

    fn tempfile_dir() -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "zx-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        base
    }
}
