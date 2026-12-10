use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

use crate::Error;

/// Servidor MCP mantido no registro da ferramenta.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpServer {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// Mescla os servidores habilitados em um documento JSON de configuração,
/// preservando tudo o que o usuário já tinha em `mcpServers`.
///
/// O documento pode ser vazio (nesse caso um objeto novo é criado) ou conter
/// qualquer JSON válido com uma chave `mcpServers` opcional.
pub fn merge_mcp_servers(existing: &str, servers: &[McpServer]) -> Result<String, Error> {
    let mut root: Value = if existing.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(existing).map_err(Error::Json)?
    };

    let obj = root
        .as_object_mut()
        .ok_or_else(|| Error::InvalidState("configuração MCP não é um objeto JSON".into()))?;

    let entry = obj
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()));
    let map = entry
        .as_object_mut()
        .ok_or_else(|| Error::InvalidState("`mcpServers` não é um objeto".into()))?;

    for server in servers.iter().filter(|s| s.enabled) {
        let mut cfg = Map::new();
        cfg.insert("command".into(), Value::String(server.command.clone()));
        if !server.args.is_empty() {
            cfg.insert(
                "args".into(),
                Value::Array(server.args.iter().cloned().map(Value::String).collect()),
            );
        }
        if !server.env.is_empty() {
            let env = server
                .env
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                .collect::<Map<String, Value>>();
            cfg.insert("env".into(), Value::Object(env));
        }
        map.insert(server.id.clone(), Value::Object(cfg));
    }

    let mut out = serde_json::to_string_pretty(&root)?;
    out.push('\n');
    Ok(out)
}

/// Remove entradas gerenciadas, mantendo servidores do usuário.
pub fn remove_mcp_servers(existing: &str, ids: &[String]) -> Result<String, Error> {
    let mut root: Value = serde_json::from_str(existing).map_err(Error::Json)?;
    if let Some(map) = root
        .get_mut("mcpServers")
        .and_then(|value| value.as_object_mut())
    {
        for id in ids {
            map.remove(id);
        }
    }
    let mut out = serde_json::to_string_pretty(&root)?;
    out.push('\n');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(id: &str) -> McpServer {
        McpServer {
            id: id.to_string(),
            name: id.to_string(),
            command: "npx".into(),
            args: vec![
                "-y".into(),
                "@modelcontextprotocol/server-everything".into(),
            ],
            env: BTreeMap::new(),
            enabled: true,
        }
    }

    #[test]
    fn creates_document_from_empty() {
        let out = merge_mcp_servers("", &[server("teste")]).unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["mcpServers"]["teste"]["command"], "npx");
    }

    #[test]
    fn preserves_user_servers_and_disabled_entries() {
        let existing = r#"{"mcpServers":{"meu":{"command":"foo"}},"other":42}"#;
        let mut disabled = server("off");
        disabled.enabled = false;
        let out = merge_mcp_servers(existing, &[server("novo"), disabled]).unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["mcpServers"]["meu"]["command"], "foo");
        assert_eq!(parsed["mcpServers"]["novo"]["command"], "npx");
        assert!(parsed["mcpServers"].get("off").is_none());
        assert_eq!(parsed["other"], 42);
    }

    #[test]
    fn removes_only_given_ids() {
        let existing = r#"{"mcpServers":{"a":{"command":"x"},"b":{"command":"y"}}}"#;
        let out = remove_mcp_servers(existing, &["a".to_string()]).unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert!(parsed["mcpServers"].get("a").is_none());
        assert!(parsed["mcpServers"].get("b").is_some());
    }
}
