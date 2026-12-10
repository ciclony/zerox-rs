use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Metadados lidos de um `SKILL.md`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillMeta {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
}

/// Lê `name` e `description` do frontmatter YAML simples usado pelas skills.
///
/// O formato aceito é deliberadamente restrito: um bloco entre `---` no topo,
/// com pares `chave: valor`. Linhas desconhecidas são ignoradas, o que evita
/// depender de um parser YAML completo.
pub fn parse_skill_header(text: &str) -> Option<(String, String)> {
    let trimmed = text.trim_start_matches('\u{feff}');
    let mut lines = trimmed.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }

    let mut name = None;
    let mut description = None;
    for line in lines {
        let line = line.trim_end();
        if line.trim() == "---" {
            break;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_string();
        match key.trim() {
            "name" => name = Some(value),
            "description" => description = Some(value),
            _ => {}
        }
    }

    let name = name?;
    Some((name, description.unwrap_or_default()))
}

/// Nome de arquivo/diretório seguro para uma skill.
///
/// Mantém letras Unicode (incluindo CJK), dígitos, `-`, `_` e `.`; troca o
/// restante por `-`. Rejeita `.` e `..` para impedir traversal.
/// Nomes de dispositivo reservados pelo Windows, mesmo com extensão.
///
/// `CON.md`, `NUL.txt` e afins continuam sendo dispositivos; gravar neles não
/// cria arquivo e pode travar a operação. A checagem é feita no radical.
pub fn is_reserved_windows_name(name: &str) -> bool {
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    let stem = name.split('.').next().unwrap_or(name).trim();
    RESERVED
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

pub fn sanitize_skill_name(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else if ch.is_whitespace() {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty()
        || out == "."
        || out == ".."
        || out.contains("..")
        || out.ends_with('.')
        || out.starts_with('.')
        || is_reserved_windows_name(&out)
    {
        return None;
    }
    Some(out)
}

/// Extrai o nome da skill a partir do diretório quando não há frontmatter.
pub fn skill_name_from_path(path: &std::path::Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "skill".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontmatter() {
        let text = "---\nname: zerox-core\ndescription: \"Core rules\"\n---\n# body\n";
        assert_eq!(
            parse_skill_header(text),
            Some(("zerox-core".to_string(), "Core rules".to_string()))
        );
    }

    #[test]
    fn rejects_missing_frontmatter() {
        assert_eq!(parse_skill_header("# sem frontmatter"), None);
    }

    #[test]
    fn sanitizes_names() {
        assert_eq!(
            sanitize_skill_name("minha skill!").as_deref(),
            Some("minha-skill")
        );
        assert_eq!(sanitize_skill_name("../etc/passwd"), None);
        assert_eq!(sanitize_skill_name(".."), None);
        assert_eq!(sanitize_skill_name("技能 01").as_deref(), Some("技能-01"));
    }

    #[test]
    fn rejects_windows_device_names() {
        for name in [
            "CON",
            "nul",
            "COM1",
            "LPT9",
            "con.md",
            ".hidden",
            "trailing.",
        ] {
            assert_eq!(sanitize_skill_name(name), None, "aceitou {name}");
        }
        assert!(is_reserved_windows_name("CON.md"));
        assert!(!is_reserved_windows_name("console"));
    }
}
