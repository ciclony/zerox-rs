//! Camada de I/O seguro: escrita atômica, backup obrigatório e journal.
//!
//! Regra do projeto: nenhum arquivo do usuário é sobrescrito sem uma
//! pré-imagem gravada antes, e toda operação destrutiva passa por um
//! `Journal` que pode ser revertido.

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use zx_core::{sha256_hex, timestamp_slug, Error as CoreError};

pub type Result<T> = std::result::Result<T, FsError>;

#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("caminho contém `..` e foi recusado: {0}")]
    ParentTraversal(PathBuf),
    #[error("backup obrigatório falhou para {0}")]
    BackupFailed(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Create,
    Modify,
    Delete,
    Copy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalEntry {
    pub action: Action,
    pub path: PathBuf,
    pub existed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JournalFile {
    id: String,
    started_at: String,
    entries: Vec<JournalEntry>,
}

/// Diário de uma operação. Cada passo é persistido imediatamente, para que um
/// crash no meio deixe rastro suficiente para rollback.
pub struct Journal {
    id: String,
    dir: PathBuf,
    entries: Vec<JournalEntry>,
}

impl Journal {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn entries(&self) -> &[JournalEntry] {
        &self.entries
    }

    pub fn record(&mut self, entry: JournalEntry) -> Result<()> {
        self.entries.push(entry);
        self.save()
    }

    fn save(&self) -> Result<()> {
        let payload = JournalFile {
            id: self.id.clone(),
            started_at: self.id.clone(),
            entries: self.entries.clone(),
        };
        fs::write(
            self.dir.join("journal.json"),
            serde_json::to_vec_pretty(&payload)?,
        )?;
        Ok(())
    }
}

/// Fachada de sistema de arquivos usada por todos os alvos.
#[derive(Debug, Clone)]
pub struct SafeFs {
    journal_root: PathBuf,
}

impl SafeFs {
    pub fn new(journal_root: impl Into<PathBuf>) -> Result<Self> {
        let journal_root = journal_root.into();
        fs::create_dir_all(&journal_root)?;
        Ok(Self { journal_root })
    }

    pub fn journal_root(&self) -> &Path {
        &self.journal_root
    }

    /// Cria um journal novo em `<root>/<slug>-<n>/`.
    pub fn new_journal(&self, label: &str) -> Result<Journal> {
        let label = label
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect::<String>();
        let mut n = 0u32;
        loop {
            let id = if n == 0 {
                format!("{}-{label}", timestamp_slug())
            } else {
                format!("{}-{label}-{n}", timestamp_slug())
            };
            let dir = self.journal_root.join(&id);
            match fs::create_dir(&dir) {
                Ok(()) => {
                    return Ok(Journal {
                        id,
                        dir,
                        entries: Vec::new(),
                    })
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    n += 1;
                    continue;
                }
                Err(err) => return Err(err.into()),
            }
        }
    }

    pub fn read_bytes(&self, path: &Path) -> Result<Vec<u8>> {
        Ok(fs::read(path)?)
    }

    pub fn read_string(&self, path: &Path) -> Result<String> {
        let bytes = self.read_bytes(path)?;
        Ok(zx_core::prompt::decode_utf8(&bytes))
    }

    pub fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    pub fn ensure_dir(&self, path: &Path) -> Result<()> {
        guard(path)?;
        fs::create_dir_all(path)?;
        Ok(())
    }

    /// Grava bytes de forma atômica: temporário no mesmo diretório, `sync_all`
    /// e `rename` (que no Windows usa `MOVEFILE_REPLACE_EXISTING`).
    pub fn write_atomic(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        guard(path)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        make_writable(path);

        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let file_name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "arquivo".into());
        let tmp = parent.join(format!(
            ".zerox-tmp-{}-{}-{}",
            std::process::id(),
            timestamp_slug(),
            file_name
        ));

        let write_result = (|| -> Result<()> {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, path)?;
            Ok(())
        })();

        if write_result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        write_result
    }

    pub fn write_string(&self, path: &Path, text: &str) -> Result<()> {
        self.write_atomic(path, text.as_bytes())
    }

    /// Copia a pré-imagem para o journal. Devolve `None` se o arquivo não existia.
    pub fn backup(&self, journal: &mut Journal, path: &Path) -> Result<Option<PathBuf>> {
        if !path.exists() {
            return Ok(None);
        }
        guard(path)?;
        if !path.is_file() {
            return Ok(None);
        }
        let bytes = fs::read(path)?;
        let index = journal.entries.len();
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "arquivo".into());
        let backup_dir = journal.dir.join("backups");
        fs::create_dir_all(&backup_dir)?;
        let backup = backup_dir.join(format!("{index:04}-{name}"));
        fs::write(&backup, &bytes)?;
        Ok(Some(backup))
    }

    /// Lê, faz backup e grava. Recusa-se a prosseguir se o backup falhar.
    pub fn write_with_backup(
        &self,
        journal: &mut Journal,
        path: &Path,
        bytes: &[u8],
    ) -> Result<()> {
        let existed = path.exists();
        let backup = self.backup(journal, path)?;
        if existed && backup.is_none() {
            return Err(FsError::BackupFailed(path.to_path_buf()));
        }
        self.write_atomic(path, bytes)?;
        journal.record(JournalEntry {
            action: if existed {
                Action::Modify
            } else {
                Action::Create
            },
            path: path.to_path_buf(),
            existed,
            backup,
            sha256: Some(sha256_hex(bytes)),
        })
    }

    pub fn remove_file(&self, journal: &mut Journal, path: &Path) -> Result<()> {
        if !path.exists() {
            return Ok(());
        }
        guard(path)?;
        let backup = self.backup(journal, path)?;
        if backup.is_none() {
            return Err(FsError::BackupFailed(path.to_path_buf()));
        }
        make_writable(path);
        fs::remove_file(path)?;
        journal.record(JournalEntry {
            action: Action::Delete,
            path: path.to_path_buf(),
            existed: true,
            backup,
            sha256: None,
        })
    }

    /// Copia arquivos de `from` para `to`, sobrescrevendo com backup.
    ///
    /// Diferente de `robocopy /MIR`, **não apaga** o que existe apenas no
    /// destino: arquivos de skills do usuário nunca somem por engano.
    pub fn copy_tree(&self, journal: &mut Journal, from: &Path, to: &Path) -> Result<Vec<PathBuf>> {
        let mut copied = Vec::new();
        if !from.exists() {
            return Ok(copied);
        }
        for entry in walkdir::WalkDir::new(from).follow_links(false) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => continue,
            };
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = match entry.path().strip_prefix(from) {
                Ok(rel) => rel,
                Err(_) => continue,
            };
            let dest = to.join(rel);
            let bytes = fs::read(entry.path())?;
            self.write_with_backup(journal, &dest, &bytes)?;
            copied.push(dest);
        }
        Ok(copied)
    }
}

/// Reverte um journal: arquivos criados são removidos, modificados voltam do
/// backup e removidos são restaurados.
pub fn rollback(fsapi: &SafeFs, journal: &Journal) -> Result<usize> {
    let mut reverted = 0usize;
    for entry in journal.entries().iter().rev() {
        match entry.action {
            Action::Create => {
                if entry.path.exists() {
                    make_writable(&entry.path);
                    let _ = fs::remove_file(&entry.path);
                    reverted += 1;
                }
            }
            Action::Modify | Action::Copy => {
                if let Some(backup) = &entry.backup {
                    let bytes = fs::read(backup)?;
                    fsapi.write_atomic(&entry.path, &bytes)?;
                    reverted += 1;
                }
            }
            Action::Delete => {
                if let Some(backup) = &entry.backup {
                    let bytes = fs::read(backup)?;
                    fsapi.write_atomic(&entry.path, &bytes)?;
                    reverted += 1;
                }
            }
        }
    }
    Ok(reverted)
}

/// Recusa caminhos com `..` — defesa simples contra traversal, suficiente
/// porque todos os caminhos são construídos a partir de raízes conhecidas.
pub fn guard(path: &Path) -> Result<()> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(FsError::ParentTraversal(path.to_path_buf()));
    }
    Ok(())
}

// No Windows o atributo somente-leitura é por arquivo; `set_readonly(false)`
// é a forma correta e não concede permissão extra como no Unix.
#[allow(clippy::permissions_set_readonly_false)]
fn make_writable(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            perms.set_readonly(false);
            let _ = fs::set_permissions(path, perms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zx-fs-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_is_atomic_and_leaves_no_temp() {
        let root = temp_root();
        let fsapi = SafeFs::new(root.join("journal")).unwrap();
        let file = root.join("a/b/c.txt");
        fsapi.write_string(&file, "conteudo").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "conteudo");
        let leftovers: Vec<_> = fs::read_dir(root.join("a/b"))
            .unwrap()
            .filter_map(std::result::Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".zerox-tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn backup_then_rollback_restores_bytes() {
        let root = temp_root();
        let fsapi = SafeFs::new(root.join("journal")).unwrap();
        let file = root.join("alvo.md");
        fs::write(&file, "original").unwrap();
        let mut journal = fsapi.new_journal("teste").unwrap();
        fsapi
            .write_with_backup(&mut journal, &file, b"modificado")
            .unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "modificado");
        let n = rollback(&fsapi, &journal).unwrap();
        assert_eq!(n, 1);
        assert_eq!(fs::read_to_string(&file).unwrap(), "original");
    }

    #[test]
    fn refuses_parent_traversal() {
        let root = temp_root();
        let fsapi = SafeFs::new(root.join("journal")).unwrap();
        let err = fsapi
            .write_string(&root.join("..").join("escape.txt"), "x")
            .unwrap_err();
        assert!(matches!(err, FsError::ParentTraversal(_)));
    }

    #[test]
    fn copy_tree_preserves_destination_extras() {
        let root = temp_root();
        let fsapi = SafeFs::new(root.join("journal")).unwrap();
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(src.join("skill")).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("skill/SKILL.md"), "novo").unwrap();
        fs::write(dst.join("meu.md"), "usuário").unwrap();
        let mut journal = fsapi.new_journal("skills").unwrap();
        fsapi.copy_tree(&mut journal, &src, &dst).unwrap();
        assert_eq!(
            fs::read_to_string(dst.join("skill/SKILL.md")).unwrap(),
            "novo"
        );
        assert_eq!(fs::read_to_string(dst.join("meu.md")).unwrap(), "usuário");
    }
}
