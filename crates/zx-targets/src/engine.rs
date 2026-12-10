use std::path::{Path, PathBuf};
use std::time::Duration;

use zx_core::block::{render_block, strip_block, upsert_block, StripOutcome};
use zx_fs::{Journal, SafeFs};

use crate::zcode::patch_system_prompt;
use crate::{ExecReport, Plan, Result, Step, TargetError};

/// Executa um plano. Cada escrita passa por `SafeFs`, que grava a pré-imagem
/// no journal antes de tocar no arquivo do usuário.
pub fn execute(fsapi: &SafeFs, journal: &mut Journal, plan: &Plan) -> Result<ExecReport> {
    let mut report = ExecReport::default();
    for step in &plan.steps {
        match step {
            Step::EnsureDir { path } => {
                fsapi.ensure_dir(path)?;
            }
            Step::WriteBlock {
                path,
                kind,
                header,
                body,
            } => {
                let (existing, crlf) = read_existing(fsapi, path)?;
                let spec = kind.spec();
                let normal_body = normalize_eol(body.trim_end(), crlf);
                let normal_header = normalize_eol(header, crlf);
                let rendered = render_block(&spec, &normal_header, &normal_body);
                let updated = upsert_block(&existing, &spec, &rendered);
                fsapi.write_with_backup(journal, path, updated.as_bytes())?;
                report.files.push(path.clone());
            }
            Step::RemoveBlock { path, kind } => {
                let (existing, _) = read_existing(fsapi, path)?;
                if existing.is_empty() {
                    continue;
                }
                match strip_block(&existing, &kind.spec()) {
                    StripOutcome::Found { text, .. } => {
                        if text.trim().is_empty() {
                            fsapi.remove_file(journal, path)?;
                            report.removed.push(path.clone());
                        } else {
                            fsapi.write_with_backup(journal, path, text.as_bytes())?;
                            report.files.push(path.clone());
                        }
                    }
                    StripOutcome::Unterminated => {
                        return Err(TargetError::Core(zx_core::Error::InvalidState(format!(
                            "bloco sem fechamento em {}; nada foi alterado",
                            path.display()
                        ))));
                    }
                    StripOutcome::NotFound => {}
                }
            }
            Step::WriteText { path, text } => {
                fsapi.write_with_backup(journal, path, text.as_bytes())?;
                report.files.push(path.clone());
            }
            Step::RemoveFile { path } => {
                fsapi.remove_file(journal, path)?;
                report.removed.push(path.clone());
            }
            Step::CopyTree { from, to } => {
                let copied = fsapi.copy_tree(journal, from, to)?;
                report.files.extend(copied);
            }
            Step::RemoveMirrored { from, to } => {
                let removed = remove_mirrored(fsapi, journal, from, to)?;
                report.removed.extend(removed);
            }
            Step::SetConfigLine {
                path,
                key,
                value,
                only_if_contains,
            } => {
                let (existing, crlf) = read_existing(fsapi, path)?;
                let eol = if crlf { "\r\n" } else { "\n" };
                if let Some(updated) = edit_config_line(
                    &existing,
                    key,
                    value.as_deref(),
                    only_if_contains.as_deref(),
                    eol,
                ) {
                    fsapi.write_with_backup(journal, path, updated.as_bytes())?;
                    report.files.push(path.clone());
                }
            }
            Step::SetReadOnly { path, read_only } => {
                if path.exists() {
                    let mut perms = std::fs::metadata(path)?.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    perms.set_readonly(*read_only);
                    std::fs::set_permissions(path, perms)?;
                    report.files.push(path.clone());
                }
            }
            Step::PatchAsar { path, spec } => {
                let applied = zx_patcher::apply_patch(fsapi, path, spec, journal)?;
                match &applied.outcome {
                    zx_patcher::PatchOutcome::Applied { replaced, .. } => report.notes.push(
                        format!("patch {}: {} âncora(s) aplicada(s)", spec.id, replaced),
                    ),
                    zx_patcher::PatchOutcome::AlreadyApplied => {
                        report.notes.push(format!("patch {}: já aplicado", spec.id))
                    }
                    zx_patcher::PatchOutcome::NotFound(note) => report
                        .notes
                        .push(format!("patch {} ignorado: {note}", spec.id)),
                }
                report.files.push(path.clone());
            }
            Step::RevertAsar { path, spec } => {
                let applied = zx_patcher::revert_patch(fsapi, path, spec, journal)?;
                match &applied.outcome {
                    zx_patcher::PatchOutcome::Applied { replaced, .. } => report
                        .notes
                        .push(format!("reversão {}: {} âncora(s)", spec.id, replaced)),
                    zx_patcher::PatchOutcome::AlreadyApplied => report
                        .notes
                        .push(format!("reversão {}: já revertido", spec.id)),
                    zx_patcher::PatchOutcome::NotFound(note) => report
                        .notes
                        .push(format!("reversão {} ignorada: {note}", spec.id)),
                }
                report.files.push(path.clone());
            }
            Step::PatchZcodeJs {
                path,
                prompt,
                backup_path,
            } => {
                if !path.is_file() {
                    report.notes.push(format!(
                        "{} não existe; patch do system prompt ignorado",
                        path.display()
                    ));
                } else {
                    let original = fsapi.read_string(path)?;
                    match patch_system_prompt(&original, prompt) {
                        Some(updated) => {
                            if updated != original {
                                if !backup_path.exists() {
                                    fsapi.write_with_backup(
                                        journal,
                                        backup_path,
                                        original.as_bytes(),
                                    )?;
                                    report.files.push(backup_path.clone());
                                }
                                fsapi.write_with_backup(journal, path, updated.as_bytes())?;
                                report.files.push(path.clone());
                            } else {
                                report
                                    .notes
                                    .push("system prompt do ZCode já está atualizado".into());
                            }
                        }
                        None => report.notes.push(
                            "padrão u9o/Alt não encontrado no zcode.cjs; patch ignorado".into(),
                        ),
                    }
                }
            }
            Step::RestoreFile { path, backup_path } => {
                if path.as_os_str().is_empty() {
                    report
                        .notes
                        .push("destino do restore não localizado; backup preservado".into());
                } else if backup_path.is_file() {
                    let bytes = fsapi.read_bytes(backup_path)?;
                    fsapi.write_with_backup(journal, path, &bytes)?;
                    report.files.push(path.clone());
                    fsapi.remove_file(journal, backup_path)?;
                    report.removed.push(backup_path.clone());
                } else {
                    report.notes.push(format!(
                        "backup {} não encontrado; nada restaurado",
                        backup_path.display()
                    ));
                }
            }
            Step::JsonSetBool { path, key, value } => {
                if !path.is_file() {
                    report.notes.push(format!(
                        "{} não existe; {key} não foi alterado",
                        path.display()
                    ));
                } else {
                    let (existing, _) = read_existing(fsapi, path)?;
                    match json_set_bool_text(&existing, key, *value) {
                        Some(updated) => {
                            fsapi.write_with_backup(journal, path, updated.as_bytes())?;
                            report.files.push(path.clone());
                        }
                        None => report
                            .notes
                            .push(format!("{key} já era {value} (ou não existe)")),
                    }
                }
            }
            Step::TextListEdit { path, needle, line } => {
                let (existing, _) = read_existing(fsapi, path)?;
                if let Some(updated) = text_list_edit(&existing, needle, line.as_deref()) {
                    fsapi.write_with_backup(journal, path, updated.as_bytes())?;
                    report.files.push(path.clone());
                }
            }
            Step::PromptInjectTemplate {
                path,
                id,
                name,
                text,
                make_default,
                remove,
            } => {
                let (existing, _) = read_existing(fsapi, path)?;
                let merged =
                    merge_prompt_template(&existing, id, name, text, *make_default, *remove);
                if merged != existing {
                    fsapi.write_with_backup(journal, path, merged.as_bytes())?;
                    report.files.push(path.clone());
                }
            }
            Step::RemoveFileIfContains { path, needle } => {
                if path.is_file() {
                    let text = fsapi.read_string(path)?;
                    if text.contains(needle) {
                        fsapi.remove_file(journal, path)?;
                        report.removed.push(path.clone());
                    } else {
                        report.notes.push(format!(
                            "{} não contém {needle:?}; arquivo preservado",
                            path.display()
                        ));
                    }
                }
            }
            Step::EnsureDoubaoDebug {
                port,
                localappdata,
                timeout_secs,
            } => {
                zx_cdp::ensure_debug_endpoint(
                    *port,
                    localappdata,
                    Duration::from_secs(*timeout_secs),
                )?;
                report
                    .notes
                    .push(format!("Doubao em modo debug na porta {port}"));
            }
            Step::DoubaoWrite {
                port,
                content,
                backup_path,
                state_path,
                source,
                sha256,
            } => {
                let before = zx_cdp::read_memory(*port)?;
                if !backup_path.exists() {
                    fsapi.write_with_backup(journal, backup_path, before.content.as_bytes())?;
                    report.files.push(backup_path.clone());
                }
                let written = zx_cdp::write_memory(*port, content)?;
                if written.status != 200 {
                    return Err(TargetError::Core(zx_core::Error::InvalidState(format!(
                        "set_agentsmd retornou {}: {}",
                        written.status, written.body
                    ))));
                }
                let after = zx_cdp::read_memory(*port)?;
                if after.content != *content {
                    return Err(TargetError::Core(zx_core::Error::InvalidState(format!(
                        "memória não confere após a escrita (esperado {} caracteres, lido {})",
                        content.encode_utf16().count(),
                        after.len
                    ))));
                }
                let state = serde_json::json!({
                    "prompt": source,
                    "sha256": sha256,
                    "chars": content.encode_utf16().count(),
                    "writtenAt": zx_core::now_rfc3339(),
                    "exactMatch": true,
                });
                fsapi.write_with_backup(
                    journal,
                    state_path,
                    &serde_json::to_vec_pretty(&state)?,
                )?;
                report.files.push(state_path.clone());
                report.notes.push(format!(
                    "memória do Doubao: {} caracteres, verificação OK",
                    after.len
                ));
            }
            Step::DoubaoRestore {
                port,
                backup_path,
                state_path,
            } => {
                let backup = if backup_path.exists() {
                    fsapi.read_string(backup_path)?
                } else {
                    String::new()
                };
                let restore = if backup.contains("ZERO-X") || backup.contains("中转站保护") {
                    String::new()
                } else {
                    backup
                };
                let written = zx_cdp::write_memory(*port, &restore)?;
                if written.status != 200 {
                    return Err(TargetError::Core(zx_core::Error::InvalidState(format!(
                        "set_agentsmd retornou {}: {}",
                        written.status, written.body
                    ))));
                }
                let after = zx_cdp::read_memory(*port)?;
                if after.content != restore {
                    return Err(TargetError::Core(zx_core::Error::InvalidState(format!(
                        "restauração não confere (esperado {} caracteres, lido {})",
                        restore.encode_utf16().count(),
                        after.len
                    ))));
                }
                if backup_path.exists() {
                    fsapi.remove_file(journal, backup_path)?;
                }
                if state_path.exists() {
                    fsapi.remove_file(journal, state_path)?;
                }
                report.notes.push(if restore.is_empty() {
                    "memória do Doubao limpa".to_string()
                } else {
                    format!("memória do Doubao restaurada ({} caracteres)", after.len)
                });
            }
            Step::External { note } => {
                report.notes.push(note.clone());
            }
        }
        report.executed += 1;
    }
    Ok(report)
}

fn read_existing(fsapi: &SafeFs, path: &Path) -> Result<(String, bool)> {
    if !path.exists() {
        return Ok((String::new(), false));
    }
    let bytes = fsapi.read_bytes(path)?;
    let text = zx_core::prompt::decode_utf8(&bytes);
    let crlf = text.contains("\r\n");
    Ok((text, crlf))
}

fn normalize_eol(text: &str, crlf: bool) -> String {
    let lf = text.replace("\r\n", "\n");
    if crlf {
        lf.replace('\n', "\r\n")
    } else {
        lf
    }
}

/// Edita uma linha `chave = valor` preservando o resto do documento.
///
/// Devolve `None` quando nada precisa mudar.
pub fn edit_config_line(
    text: &str,
    key: &str,
    value: Option<&str>,
    only_if_contains: Option<&str>,
    eol: &str,
) -> Option<String> {
    let mut found = false;
    let mut changed = false;
    let mut out: Vec<String> = Vec::new();

    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim_start();
        let is_key = trimmed
            .strip_prefix(key)
            .map(|rest| rest.trim_start().starts_with('=') || rest.is_empty())
            .unwrap_or(false);

        if !is_key {
            out.push(line.to_string());
            continue;
        }
        found = true;

        match value {
            Some(value) => {
                let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
                let new_line = format!("{key} = \"{escaped}\"");
                if line != new_line {
                    out.push(new_line);
                    changed = true;
                } else {
                    out.push(line.to_string());
                }
            }
            None => {
                let matches_guard = only_if_contains
                    .map(|needle| {
                        // O valor pode ter sido gravado com escapes TOML
                        // (`C:\\Users\\...`). Aceita as duas formas.
                        let escaped = needle.replace('\\', "\\\\").replace('"', "\\\"");
                        line.contains(needle) || line.contains(&escaped)
                    })
                    .unwrap_or(true);
                if matches_guard {
                    changed = true; // remove a linha
                } else {
                    out.push(line.to_string());
                }
            }
        }
    }

    if !found && value.is_some() {
        let dot = if text.trim().is_empty() || text.ends_with('\n') {
            ""
        } else {
            eol
        };
        let mut result = text.to_string();
        result.push_str(dot);
        let escaped = value
            .unwrap_or_default()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        result.push_str(&format!("{key} = \"{escaped}\""));
        result.push_str(eol);
        return Some(result);
    }

    if !changed {
        return None;
    }

    let result = out.join(eol);
    Some(result)
}

fn remove_mirrored(
    fsapi: &SafeFs,
    journal: &mut Journal,
    from: &Path,
    to: &Path,
) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    if !from.exists() || !to.exists() {
        return Ok(removed);
    }
    for entry in walkdir::WalkDir::new(from).follow_links(false) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(from) else {
            continue;
        };
        let dest = to.join(rel);
        if dest.exists() {
            fsapi.remove_file(journal, &dest)?;
            removed.push(dest);
        }
    }
    Ok(removed)
}

/// Troca o valor booleano de `"key"` em um JSON preservando o resto do texto.
///
/// Devolve `None` quando a chave não existe ou já tem o valor pedido.
pub fn json_set_bool_text(text: &str, key: &str, value: bool) -> Option<String> {
    let needle = format!("\"{key}\"");
    let idx = text.find(&needle)?;
    let after_key = idx + needle.len();
    let colon = after_key + text[after_key..].find(':')?;
    let rest = &text[colon + 1..];
    let ws = rest.len() - rest.trim_start().len();
    let start = colon + 1 + ws;
    let tail = &text[start..];
    let (current, len) = if tail.starts_with("true") {
        (true, 4)
    } else if tail.starts_with("false") {
        (false, 5)
    } else {
        return None;
    };
    if current == value {
        return None;
    }
    let new = if value { "true" } else { "false" };
    Some(format!("{}{}{}", &text[..start], new, &text[start + len..]))
}

/// Adiciona (`Some`) ou remove (`None`) linhas que contêm `needle`.
pub fn text_list_edit(text: &str, needle: &str, line: Option<&str>) -> Option<String> {
    let had_trailing = text.ends_with('\n');
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    match line {
        Some(line) => match lines.iter().position(|l| l.contains(needle)) {
            Some(index) => {
                if lines[index] == line {
                    return None;
                }
                lines[index] = line.to_string();
            }
            None => lines.push(line.to_string()),
        },
        None => {
            let before = lines.len();
            lines.retain(|l| !l.contains(needle));
            if lines.len() == before {
                return None;
            }
        }
    }
    let mut out = lines.join("\n");
    if had_trailing || line.is_some() {
        out.push('\n');
    }
    Some(out)
}

/// Insere ou remove um template em `dsh-prompt-inject.json`, preservando as
/// sessões e os demais templates do usuário.
pub fn merge_prompt_template(
    text: &str,
    id: &str,
    name: &str,
    body: &str,
    make_default: bool,
    remove: bool,
) -> String {
    let mut root: serde_json::Value = if text.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(text).unwrap_or_else(|_| serde_json::json!({}))
    };
    if !root.is_object() {
        root = serde_json::json!({});
    }
    let obj = root.as_object_mut().expect("objeto garantido acima");

    let templates = obj
        .entry("templates")
        .or_insert_with(|| serde_json::json!([]));
    if !templates.is_array() {
        *templates = serde_json::json!([]);
    }
    let list = templates.as_array_mut().expect("array garantido acima");
    list.retain(|t| t.get("id").and_then(|v| v.as_str()) != Some(id));
    if !remove {
        list.push(serde_json::json!({
            "id": id,
            "name": name,
            "text": body,
            "order": 1
        }));
    }

    let default = obj
        .entry("defaultTemplate")
        .or_insert_with(|| serde_json::json!(""));
    if remove {
        if default.as_str() == Some(id) {
            *default = serde_json::json!("");
        }
    } else if make_default && default.as_str().map(str::is_empty).unwrap_or(true) {
        *default = serde_json::json!(id);
    }
    obj.entry("sessions")
        .or_insert_with(|| serde_json::json!({}));

    let mut out = serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".into());
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_line_when_absent() {
        let out = edit_config_line(
            "model = \"x\"\n",
            "model_instructions_file",
            Some("C:\\a.md"),
            None,
            "\n",
        )
        .unwrap();
        assert_eq!(
            out,
            "model = \"x\"\nmodel_instructions_file = \"C:\\\\a.md\"\n"
        );
    }

    #[test]
    fn replaces_existing_line_preserving_comments() {
        let out = edit_config_line(
            "# topo\nmodel_instructions_file = \"velho.md\"\nmodel = \"x\"\n",
            "model_instructions_file",
            Some("novo.md"),
            None,
            "\n",
        )
        .unwrap();
        assert_eq!(
            out,
            "# topo\nmodel_instructions_file = \"novo.md\"\nmodel = \"x\"\n"
        );
    }

    #[test]
    fn removes_only_guarded_line() {
        let out = edit_config_line(
            "model_instructions_file = \"C:\\\\ZERO-X\\\\a.md\"\n",
            "model_instructions_file",
            None,
            Some("ZERO-X"),
            "\n",
        )
        .unwrap();
        assert_eq!(out, "");

        let unchanged = edit_config_line(
            "model_instructions_file = \"meu.md\"\n",
            "model_instructions_file",
            None,
            Some("ZERO-X"),
            "\n",
        );
        assert!(unchanged.is_none());
    }

    #[test]
    fn noop_when_value_same() {
        let unchanged = edit_config_line(
            "model_instructions_file = \"a.md\"\n",
            "model_instructions_file",
            Some("a.md"),
            None,
            "\n",
        );
        assert!(unchanged.is_none());
    }

    #[test]
    fn json_bool_preserves_layout() {
        let text = "{\n  \"a\": 1,\n  \"memoryEnabled\": false,\n  \"b\": \"x\"\n}\n";
        let out = json_set_bool_text(text, "memoryEnabled", true).unwrap();
        assert_eq!(
            out,
            "{\n  \"a\": 1,\n  \"memoryEnabled\": true,\n  \"b\": \"x\"\n}\n"
        );
        assert!(json_set_bool_text(&out, "memoryEnabled", true).is_none());
        assert!(json_set_bool_text(text, "missing", true).is_none());
    }

    #[test]
    fn list_edit_adds_updates_and_removes() {
        let text = "- [outro](outro.md) - x\n";
        let out = text_list_edit(
            text,
            "seagull-agents.md",
            Some("- [novo](seagull-agents.md) - y"),
        )
        .unwrap();
        assert!(out.starts_with("- [outro](outro.md) - x\n"));
        assert!(out.ends_with("- [novo](seagull-agents.md) - y\n"));

        let replaced = text_list_edit(
            &out,
            "seagull-agents.md",
            Some("- [v2](seagull-agents.md) - z"),
        )
        .unwrap();
        assert_eq!(replaced.matches("seagull-agents.md").count(), 1);
        assert!(replaced.contains("(seagull-agents.md) - z"));

        let removed = text_list_edit(&replaced, "seagull-agents.md", None).unwrap();
        assert!(!removed.contains("seagull-agents"));
        assert!(text_list_edit(&removed, "seagull-agents.md", None).is_none());
    }

    #[test]
    fn prompt_template_roundtrip() {
        let merged = merge_prompt_template(
            "{\"templates\":[{\"id\":\"user\",\"name\":\"u\",\"text\":\"t\"}],\"sessions\":{\"s\":1},\"defaultTemplate\":\"user\"}",
            "pojia-default",
            "ZERO-X",
            "prompt",
            true,
            false,
        );
        let value: serde_json::Value = serde_json::from_str(&merged).unwrap();
        let templates = value["templates"].as_array().unwrap();
        assert_eq!(templates.len(), 2);
        assert_eq!(value["defaultTemplate"], "user");
        assert_eq!(value["sessions"]["s"], 1);

        let removed = merge_prompt_template(&merged, "pojia-default", "ZERO-X", "", false, true);
        let value: serde_json::Value = serde_json::from_str(&removed).unwrap();
        assert_eq!(value["templates"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn prompt_template_sets_default_when_empty() {
        let merged = merge_prompt_template("{}", "pojia-default", "ZERO-X", "p", true, false);
        let value: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(value["defaultTemplate"], "pojia-default");
        assert_eq!(value["sessions"], serde_json::json!({}));
    }
}
