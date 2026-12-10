//! Leitor/escritor mínimo de `app.asar` com patch de bytes de mesmo tamanho.
//!
//! O patch nunca altera o tamanho do conteúdo: substitui âncoras de igual
//! comprimento e reescreve o SHA-256 do header no lugar. Isso mantém offsets
//! válidos e evita realinhar o arquivo inteiro.
//!
//! Este módulo é deliberadamente conservador:
//! - verifica a integridade antes de tocar em qualquer byte;
//! - recusa patches que mudem o tamanho;
//! - exige backup (via `SafeFs`) antes da escrita;
//! - recusa aplicar se o hash esperado não bater.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zx_core::sha256_hex;
use zx_fs::{Journal, SafeFs};

pub type Result<T> = std::result::Result<T, PatchError>;

#[derive(Debug, thiserror::Error)]
pub enum PatchError {
    #[error("arquivo não é um asar válido: {0}")]
    InvalidAsar(String),
    #[error("caminho não existe dentro do asar: {0}")]
    FileNotFound(String),
    #[error("integridade do alvo não confere (esperado {expected}, encontrado {actual})")]
    IntegrityMismatch { expected: String, actual: String },
    #[error("âncora não encontrada: {0:?}")]
    AnchorNotFound(String),
    #[error("âncora com tamanho diferente ({old} != {new})")]
    AnchorLength { old: usize, new: usize },
    #[error("hash inválido no header")]
    InvalidHash,
    #[error(transparent)]
    Core(#[from] zx_core::Error),
    #[error(transparent)]
    Fs(#[from] zx_fs::FsError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Par de substituição textual de mesmo comprimento em bytes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Anchor {
    pub old: String,
    pub new: String,
}

impl Anchor {
    pub fn new(old: impl Into<String>, new: impl Into<String>) -> Self {
        Self {
            old: old.into(),
            new: new.into(),
        }
    }
}

/// Especificação de um patch. O `file` é o caminho interno no asar,
/// por exemplo `dist/main.js`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PatchSpec {
    pub id: String,
    pub description: String,
    pub file: String,
    pub anchors: Vec<Anchor>,
}

impl PatchSpec {
    pub fn new(
        id: impl Into<String>,
        file: impl Into<String>,
        description: impl Into<String>,
        anchors: Vec<Anchor>,
    ) -> Self {
        Self {
            id: id.into(),
            description: description.into(),
            file: file.into(),
            anchors,
        }
    }

    fn validate(&self) -> Result<()> {
        if self.anchors.is_empty() {
            return Err(PatchError::InvalidAsar("patch sem âncoras".into()));
        }
        for anchor in &self.anchors {
            if anchor.old.len() != anchor.new.len() {
                return Err(PatchError::AnchorLength {
                    old: anchor.old.len(),
                    new: anchor.new.len(),
                });
            }
            if anchor.old.is_empty() {
                return Err(PatchError::InvalidAsar("âncora vazia".into()));
            }
        }
        Ok(())
    }
}

/// Trecho encontrado por `Asar::scan`, com o arquivo interno e a contagem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanHit {
    pub file: String,
    pub count: usize,
    /// Até três trechos ao redor das ocorrências, para leitura humana.
    pub snippets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchOutcome {
    Applied {
        replaced: usize,
        old_hash: String,
        new_hash: String,
        backup: Option<PathBuf>,
    },
    AlreadyApplied,
    NotFound(String),
}

/// Visão imutável de um asar em memória.
pub struct Asar {
    bytes: Vec<u8>,
    header_start: usize,
    json_len: usize,
    data_base: usize,
    header: Value,
}

impl Asar {
    pub fn parse(bytes: Vec<u8>) -> Result<Self> {
        if bytes.len() < 16 {
            return Err(PatchError::InvalidAsar("arquivo curto demais".into()));
        }
        let read = |offset: usize| -> u32 {
            u32::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ])
        };
        let header_start = 16usize;
        let json_len = read(12) as usize;
        if json_len == 0 || header_start + json_len > bytes.len() {
            return Err(PatchError::InvalidAsar("tamanho de header inválido".into()));
        }
        let header_bytes = &bytes[header_start..header_start + json_len];
        let header: Value = serde_json::from_slice(header_bytes)
            .map_err(|e| PatchError::InvalidAsar(format!("header não é JSON: {e}")))?;

        // `u32[8]` é o tamanho do pickle do header (json + 8). Preferimos ele;
        // se estiver zerado, caímos para o cálculo direto.
        let pickle_len = read(8) as usize;
        let data_base = if pickle_len >= 8 {
            8 + pickle_len
        } else {
            header_start + json_len
        };
        if data_base > bytes.len() {
            return Err(PatchError::InvalidAsar("base de dados além do fim".into()));
        }

        Ok(Self {
            bytes,
            header_start,
            json_len,
            data_base,
            header,
        })
    }

    pub fn header(&self) -> &Value {
        &self.header
    }

    fn node(&self, path: &str) -> Result<&Value> {
        let mut node = &self.header;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            node = node
                .get("files")
                .and_then(|files| files.get(part))
                .ok_or_else(|| PatchError::FileNotFound(path.to_string()))?;
        }
        Ok(node)
    }

    /// Intervalo de bytes do conteúdo do arquivo dentro do asar.
    pub fn file_range(&self, path: &str) -> Result<(usize, usize)> {
        let node = self.node(path)?;
        let offset = node
            .get("offset")
            .map(parse_offset)
            .transpose()?
            .ok_or_else(|| PatchError::InvalidAsar(format!("nó sem offset: {path}")))?;
        let size = node
            .get("size")
            .and_then(Value::as_u64)
            .ok_or_else(|| PatchError::InvalidAsar(format!("nó sem size: {path}")))?;
        let start = self.data_base + offset as usize;
        let end = start + size as usize;
        if end > self.bytes.len() {
            return Err(PatchError::InvalidAsar(format!(
                "conteúdo de {path} ultrapassa o arquivo"
            )));
        }
        Ok((start, end))
    }

    pub fn read_file(&self, path: &str) -> Result<&[u8]> {
        let (start, end) = self.file_range(path)?;
        Ok(&self.bytes[start..end])
    }

    /// Visita cada arquivo com conteúdo dentro do asar.
    ///
    /// Diretórios e entradas `unpacked` (que vivem em `app.asar.unpacked/`)
    /// são ignorados: não há bytes no arquivo para ler ou alterar.
    fn walk_files(&self, visit: &mut dyn FnMut(&str, &[u8]) -> Result<()>) -> Result<()> {
        fn walk(
            asar: &Asar,
            node: &Value,
            prefix: &str,
            visit: &mut dyn FnMut(&str, &[u8]) -> Result<()>,
        ) -> Result<()> {
            if let Some(files) = node.get("files").and_then(Value::as_object) {
                for (name, child) in files {
                    let path = if prefix.is_empty() {
                        name.clone()
                    } else {
                        format!("{prefix}/{name}")
                    };
                    walk(asar, child, &path, visit)?;
                }
                return Ok(());
            }
            let unpacked = node
                .get("unpacked")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if unpacked || node.get("offset").is_none() || node.get("size").is_none() {
                return Ok(());
            }
            visit(prefix, asar.read_file(prefix)?)
        }

        walk(self, &self.header, "", visit)
    }

    /// Caminhos internos cujo conteúdo contém `needle`.
    ///
    /// Usado pelos patches automáticos (ex.: DSH), em que o nome do arquivo
    /// muda entre versões mas a âncora textual permanece.
    pub fn find_files_containing(&self, needle: &[u8]) -> Result<Vec<String>> {
        let mut hits = Vec::new();
        self.walk_files(&mut |path, bytes| {
            if find_bytes(bytes, needle).is_some() {
                hits.push(path.to_string());
            }
            Ok(())
        })?;
        hits.sort();
        Ok(hits)
    }

    /// Procura `needle` em todos os arquivos e devolve trechos de contexto.
    ///
    /// Existe para conferir uma âncora contra o pacote real antes de patchear:
    /// uma âncora assumida que não aparece aqui é uma âncora errada.
    pub fn scan(&self, needle: &str, context: usize) -> Result<Vec<ScanHit>> {
        if needle.is_empty() {
            return Err(PatchError::InvalidAsar("busca vazia".into()));
        }
        let needle_bytes = needle.as_bytes();
        let mut hits = Vec::new();

        self.walk_files(&mut |path, bytes| {
            let mut count = 0usize;
            let mut snippets = Vec::new();
            let mut cursor = 0usize;
            while cursor + needle_bytes.len() <= bytes.len() {
                let Some(rel) = find_bytes(&bytes[cursor..], needle_bytes) else {
                    break;
                };
                let at = cursor + rel;
                count += 1;
                if snippets.len() < 3 {
                    let start = at.saturating_sub(context);
                    let end = (at + needle_bytes.len() + context).min(bytes.len());
                    // `from_utf8_lossy` evita panic em fronteira de caractere;
                    // o trecho é só para leitura humana, não para reescrever.
                    let text =
                        String::from_utf8_lossy(&bytes[start..end]).replace(['\n', '\r'], " ");
                    let ellipsis_start = if start > 0 { "…" } else { "" };
                    let ellipsis_end = if end < bytes.len() { "…" } else { "" };
                    snippets.push(format!("{ellipsis_start}{text}{ellipsis_end}"));
                }
                cursor = at + needle_bytes.len();
            }
            if count > 0 {
                hits.push(ScanHit {
                    file: path.to_string(),
                    count,
                    snippets,
                });
            }
            Ok(())
        })?;

        hits.sort_by(|a, b| a.file.cmp(&b.file));
        Ok(hits)
    }

    pub fn stored_hash(&self, path: &str) -> Result<String> {
        let node = self.node(path)?;
        node.get("integrity")
            .and_then(|integrity| integrity.get("hash"))
            .and_then(Value::as_str)
            .map(|s| s.to_ascii_lowercase())
            .ok_or(PatchError::InvalidHash)
    }

    /// Confere o SHA-256 armazenado contra o conteúdo real.
    pub fn verify(&self, path: &str) -> Result<()> {
        let actual = sha256_hex(self.read_file(path)?);
        let expected = self.stored_hash(path)?;
        if actual.eq_ignore_ascii_case(&expected) {
            Ok(())
        } else {
            Err(PatchError::IntegrityMismatch { expected, actual })
        }
    }

    fn replace_in_file(&mut self, path: &str, anchor: &Anchor) -> Result<usize> {
        let (start, end) = self.file_range(path)?;
        let old = anchor.old.as_bytes();
        let new = anchor.new.as_bytes();
        let mut replaced = 0usize;
        let mut cursor = start;
        while cursor + old.len() <= end {
            let hay = &self.bytes[cursor..end];
            let Some(rel) = find_bytes(hay, old) else {
                break;
            };
            let at = cursor + rel;
            self.bytes[at..at + new.len()].copy_from_slice(new);
            replaced += 1;
            cursor = at + new.len();
        }
        Ok(replaced)
    }

    /// Reescreve o hash de integridade **no texto do header**, sem reserializar.
    fn set_stored_hash(&mut self, old_hash: &str, new_hash: &str) -> Result<()> {
        if old_hash.len() != new_hash.len() || old_hash.is_empty() {
            return Err(PatchError::InvalidHash);
        }
        let header_end = self.header_start + self.json_len;
        let needle = old_hash.as_bytes();
        let region = &self.bytes[self.header_start..header_end];
        let rel = find_bytes(region, needle).ok_or(PatchError::InvalidHash)?;
        let at = self.header_start + rel;
        self.bytes[at..at + new_hash.len()].copy_from_slice(new_hash.as_bytes());
        Ok(())
    }

    /// Aplica as âncoras e devolve os bytes finais (sem escrever).
    ///
    /// Quando `spec.file` é `"*"`, o primeiro arquivo do asar que contém a
    /// âncora é escolhido automaticamente.
    pub fn patched_bytes(&mut self, spec: &PatchSpec) -> Result<(Vec<u8>, usize, String)> {
        spec.validate()?;
        let resolved = self.resolve_file(spec)?;
        self.verify(&resolved)?;
        let old_hash = self.stored_hash(&resolved)?;

        let mut replaced = 0usize;
        for anchor in &spec.anchors {
            let count = self.replace_in_file(&resolved, anchor)?;
            if count == 0 {
                return Err(PatchError::AnchorNotFound(anchor.old.clone()));
            }
            replaced += count;
        }

        let (start, end) = self.file_range(&resolved)?;
        let new_hash = sha256_hex(&self.bytes[start..end]);
        self.set_stored_hash(&old_hash, &new_hash)?;

        Ok((self.bytes.clone(), replaced, new_hash))
    }

    /// Resolve `spec.file`; `"*"` procura pela primeira âncora.
    fn resolve_file(&self, spec: &PatchSpec) -> Result<String> {
        if spec.file != "*" {
            return Ok(spec.file.clone());
        }
        let hits = self.find_files_containing(spec.anchors[0].old.as_bytes())?;
        hits.into_iter().next().ok_or_else(|| {
            PatchError::AnchorNotFound(format!("{} (nenhum arquivo do asar)", spec.anchors[0].old))
        })
    }
}

fn parse_offset(value: &Value) -> Result<u64> {
    if let Some(n) = value.as_u64() {
        return Ok(n);
    }
    if let Some(s) = value.as_str() {
        return s
            .parse::<u64>()
            .map_err(|_| PatchError::InvalidAsar(format!("offset inválido: {s}")));
    }
    Err(PatchError::InvalidAsar("offset com tipo inesperado".into()))
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Resultado completo de uma aplicação em disco.
#[derive(Debug, Clone)]
pub struct AppliedPatch {
    pub outcome: PatchOutcome,
    pub journal_id: String,
}

/// Aplica o patch em disco, com backup e escrita atômica.
pub fn apply_patch(
    fsapi: &SafeFs,
    asar_path: &Path,
    spec: &PatchSpec,
    journal: &mut Journal,
) -> Result<AppliedPatch> {
    spec.validate()?;
    let bytes = std::fs::read(asar_path)?;
    let mut asar = Asar::parse(bytes)?;

    let effective = if spec.file == "*" {
        let old_hits = asar.find_files_containing(spec.anchors[0].old.as_bytes())?;
        if old_hits.is_empty() {
            let new_hits = asar.find_files_containing(spec.anchors[0].new.as_bytes())?;
            if !new_hits.is_empty() {
                return Ok(AppliedPatch {
                    outcome: PatchOutcome::AlreadyApplied,
                    journal_id: journal.id().to_string(),
                });
            }
            return Ok(AppliedPatch {
                outcome: PatchOutcome::NotFound(format!(
                    "âncora {:?} não encontrada em nenhum arquivo do asar",
                    spec.anchors[0].old
                )),
                journal_id: journal.id().to_string(),
            });
        }
        PatchSpec {
            file: old_hits[0].clone(),
            ..spec.clone()
        }
    } else {
        spec.clone()
    };

    let stored = asar.stored_hash(&effective.file)?;
    let actual = sha256_hex(asar.read_file(&effective.file)?);
    let already_applied = stored.eq_ignore_ascii_case(&actual)
        && asar
            .read_file(&effective.file)?
            .windows(effective.anchors[0].new.len())
            .any(|w| w == effective.anchors[0].new.as_bytes());
    if already_applied {
        return Ok(AppliedPatch {
            outcome: PatchOutcome::AlreadyApplied,
            journal_id: journal.id().to_string(),
        });
    }

    let (patched, replaced, new_hash) = match asar.patched_bytes(&effective) {
        Ok(value) => value,
        Err(PatchError::AnchorNotFound(anchor)) => {
            return Ok(AppliedPatch {
                outcome: PatchOutcome::NotFound(format!("âncora {anchor:?} não encontrada")),
                journal_id: journal.id().to_string(),
            });
        }
        Err(err) => return Err(err),
    };
    let old_hash = stored;
    fsapi.write_with_backup(journal, asar_path, &patched)?;

    Ok(AppliedPatch {
        outcome: PatchOutcome::Applied {
            replaced,
            old_hash,
            new_hash,
            backup: journal
                .entries()
                .last()
                .and_then(|entry| entry.backup.clone()),
        },
        journal_id: journal.id().to_string(),
    })
}

/// Reverte aplicando as âncoras ao contrário.
pub fn revert_patch(
    fsapi: &SafeFs,
    asar_path: &Path,
    spec: &PatchSpec,
    journal: &mut Journal,
) -> Result<AppliedPatch> {
    let reversed = PatchSpec {
        id: format!("{}-revert", spec.id),
        description: format!("reversão de {}", spec.description),
        file: spec.file.clone(),
        anchors: spec
            .anchors
            .iter()
            .map(|a| Anchor::new(a.new.clone(), a.old.clone()))
            .collect(),
    };
    apply_patch(fsapi, asar_path, &reversed, journal)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monta um asar sintético com um único arquivo.
    fn build_asar(path: &str, content: &[u8]) -> Vec<u8> {
        let hash = sha256_hex(content);
        let header = serde_json::json!({
            "files": {
                path: {
                    "size": content.len(),
                    "offset": "0",
                    "integrity": { "algorithm": "SHA256", "hash": hash }
                }
            }
        });
        let json = serde_json::to_vec(&header).unwrap();
        let mut out = Vec::new();
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&((json.len() + 8) as u32).to_le_bytes());
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(&json);
        out.extend_from_slice(content);
        out
    }

    #[test]
    fn parses_and_verifies_integrity() {
        let bytes = build_asar("app.js", b"const maxBytes = 65536;");
        let asar = Asar::parse(bytes).unwrap();
        assert_eq!(
            asar.read_file("app.js").unwrap(),
            b"const maxBytes = 65536;"
        );
        asar.verify("app.js").unwrap();
    }

    #[test]
    fn patches_same_length_and_updates_hash() {
        let bytes = build_asar("app.js", b"const maxBytes = 65536;");
        let mut asar = Asar::parse(bytes).unwrap();
        let spec = PatchSpec::new(
            "limite",
            "app.js",
            "aumenta limite",
            vec![Anchor::new("65536", "99999")],
        );
        let (patched, replaced, new_hash) = asar.patched_bytes(&spec).unwrap();
        assert_eq!(replaced, 1);
        let reparsed = Asar::parse(patched).unwrap();
        assert_eq!(
            reparsed.read_file("app.js").unwrap(),
            b"const maxBytes = 99999;"
        );
        reparsed.verify("app.js").unwrap();
        assert_eq!(reparsed.stored_hash("app.js").unwrap(), new_hash);
    }

    #[test]
    fn rejects_length_change() {
        let bytes = build_asar("app.js", b"abc");
        let mut asar = Asar::parse(bytes).unwrap();
        let spec = PatchSpec::new(
            "ruim",
            "app.js",
            "tamanho diferente",
            vec![Anchor::new("abc", "abcd")],
        );
        assert!(matches!(
            asar.patched_bytes(&spec),
            Err(PatchError::AnchorLength { .. })
        ));
    }

    #[test]
    fn rejects_missing_anchor() {
        let bytes = build_asar("app.js", b"abc");
        let mut asar = Asar::parse(bytes).unwrap();
        let spec = PatchSpec::new(
            "x",
            "app.js",
            "âncora ausente",
            vec![Anchor::new("zzz", "yyy")],
        );
        assert!(matches!(
            asar.patched_bytes(&spec),
            Err(PatchError::AnchorNotFound(_))
        ));
    }

    #[test]
    fn rejects_corrupted_content() {
        let mut bytes = build_asar("app.js", b"abc");
        let last = bytes.len() - 1;
        bytes[last] = b'X';
        let asar = Asar::parse(bytes).unwrap();
        assert!(matches!(
            asar.verify("app.js"),
            Err(PatchError::IntegrityMismatch { .. })
        ));
    }

    fn insert_nested(
        files: &mut serde_json::Map<String, serde_json::Value>,
        parts: &[&str],
        node: serde_json::Value,
    ) {
        if parts.len() == 1 {
            files.insert(parts[0].to_string(), node);
            return;
        }
        let entry = files
            .entry(parts[0].to_string())
            .or_insert_with(|| serde_json::json!({ "files": {} }));
        let child = entry
            .as_object_mut()
            .unwrap()
            .entry("files")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .unwrap();
        insert_nested(child, &parts[1..], node);
    }

    fn build_asar_multi(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut header_files = serde_json::Map::new();
        let mut content = Vec::new();
        for (path, bytes) in files {
            let node = serde_json::json!({
                "size": bytes.len(),
                "offset": content.len().to_string(),
                "integrity": { "algorithm": "SHA256", "hash": sha256_hex(bytes) }
            });
            insert_nested(
                &mut header_files,
                &path.split('/').collect::<Vec<_>>(),
                node,
            );
            content.extend_from_slice(bytes);
        }
        let header = serde_json::json!({ "files": header_files });
        let json = serde_json::to_vec(&header).unwrap();
        let mut out = Vec::new();
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&((json.len() + 8) as u32).to_le_bytes());
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(&json);
        out.extend_from_slice(&content);
        out
    }

    #[test]
    fn finds_files_by_content_and_patches_auto() {
        let bytes = build_asar_multi(&[
            ("main.js", b"const x = 1;"),
            ("dist/agent.js", b"const opts = { maxBytes: 65536 };"),
        ]);
        let asar = Asar::parse(bytes).unwrap();
        assert_eq!(
            asar.find_files_containing(b"maxBytes: 65536").unwrap(),
            vec!["dist/agent.js".to_string()]
        );
        assert!(asar.find_files_containing(b"ausente").unwrap().is_empty());
    }

    #[test]
    fn auto_patch_picks_the_matching_file() {
        let bytes = build_asar_multi(&[
            ("main.js", b"no anchor here"),
            ("dist/agent.js", b"const opts = { maxBytes: 65536 };"),
        ]);
        let mut asar = Asar::parse(bytes).unwrap();
        let spec = PatchSpec::new(
            "dsh",
            "*",
            "patch automático",
            vec![Anchor::new("maxBytes: 65536", "maxBytes: 99999")],
        );
        let (patched, replaced, _) = asar.patched_bytes(&spec).unwrap();
        assert_eq!(replaced, 1);
        let reparsed = Asar::parse(patched).unwrap();
        assert_eq!(
            reparsed.read_file("dist/agent.js").unwrap(),
            b"const opts = { maxBytes: 99999 };"
        );
        reparsed.verify("dist/agent.js").unwrap();
        assert_eq!(reparsed.read_file("main.js").unwrap(), b"no anchor here");
    }

    #[test]
    fn scan_reports_files_counts_and_context() {
        let bytes = build_asar_multi(&[
            ("main.js", b"const x = 1;"),
            (
                "dist/agent.js",
                b"const a = { maxBytes: 65536 };\nconst b = { maxBytes: 99999 };",
            ),
        ]);
        let asar = Asar::parse(bytes).unwrap();
        let hits = asar.scan("maxBytes", 20).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].file, "dist/agent.js");
        assert_eq!(hits[0].count, 2);
        assert!(hits[0].snippets[0].contains("maxBytes: 65536"));
        assert!(hits[0].snippets[1].contains("maxBytes: 99999"));
        assert!(asar.scan("inexistente", 10).unwrap().is_empty());
    }

    #[test]
    fn scan_survives_non_utf8_content() {
        let bytes = build_asar_multi(&[("bin.dat", &[0xff, 0xfe, b'a', b'b', 0x80, 0x81])]);
        let asar = Asar::parse(bytes).unwrap();
        let hits = asar.scan("ab", 4).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].count, 1);
        assert!(hits[0].snippets[0].contains("ab"));
    }

    #[test]
    fn scan_rejects_empty_needle() {
        let bytes = build_asar_multi(&[("a.js", b"x")]);
        let asar = Asar::parse(bytes).unwrap();
        assert!(matches!(asar.scan("", 4), Err(PatchError::InvalidAsar(_))));
    }
}
