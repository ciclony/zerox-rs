//! Cliente CDP mínimo para o Doubao.
//!
//! O Doubao guarda a memória global na nuvem. O único jeito de escrevê-la é
//! usar a sessão logada do próprio cliente via DevTools Protocol:
//!
//! 1. o cliente roda com `--remote-debugging-port=9222`;
//! 2. `GET /json/list` devolve as páginas abertas;
//! 3. escolhemos a página de chat e avaliamos JavaScript nela;
//! 4. o JavaScript chama `get_agentsmd` / `set_agentsmd` com `credentials:include`.
//!
//! Todo tráfego é loopback; o único host externo é `www.doubao.com`, dentro da
//! própria página já logada. Nada é enviado para servidores do ZERO-X.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub type Result<T> = std::result::Result<T, CdpError>;

#[derive(Debug, thiserror::Error)]
pub enum CdpError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    WebSocket(#[from] tungstenite::Error),
    #[error("HTTP inválido: {0}")]
    Http(String),
    #[error("resposta inesperada: {0}")]
    Protocol(String),
    #[error("timeout: {0}")]
    Timeout(String),
    #[error("cliente Doubao não encontrado; instale e abra o Doubao uma vez")]
    ClientNotFound,
}

/// Uma aba inspecionável devolvida por `/json/list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CdpTarget {
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    pub url: String,
    #[serde(rename = "webSocketDebuggerUrl", default)]
    pub web_socket_url: String,
}

/// Resultado de `get_agentsmd`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryState {
    pub ok: bool,
    pub status: i64,
    pub len: usize,
    pub content: String,
    #[serde(default)]
    pub raw: String,
}

/// Resultado de `set_agentsmd`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WriteState {
    pub status: i64,
    pub body: String,
}

const JS_GET: &str = r#"
(async()=>{
  try {
    const r = await fetch("https://www.doubao.com/alice/generaltask/memory/get_agentsmd", {
      method:"POST", headers:{"content-type":"application/json"}, body:"{}", credentials:"include"
    });
    const txt = await r.text();
    let j = null; try { j = JSON.parse(txt); } catch(e) {}
    const c = (j && j.data && j.data.content) || "";
    return JSON.stringify({ok: r.status === 200 && !!j, status: r.status, len: c.length,
                           content: c, raw: j ? "" : txt.slice(0, 200)});
  } catch(e) { return JSON.stringify({ok:false, status:-1, len:0, content:"", raw:"ERR "+e.message}); }
})()
"#;

fn js_set(content: &str) -> String {
    // `serde_json` gera um literal JS válido, o que evita qualquer injeção no
    // script avaliado (o prompt do usuário é dado, não código).
    let literal = serde_json::to_string(content).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"
(async()=>{{
  try {{
    const content = {literal};
    const r = await fetch("https://www.doubao.com/alice/generaltask/memory/set_agentsmd", {{
      method:"POST", headers:{{"content-type":"application/json"}},
      body: JSON.stringify({{content}}), credentials:"include"
    }});
    const t = await r.text();
    return JSON.stringify({{status: r.status, body: t.slice(0, 300)}});
  }} catch(e) {{
    return JSON.stringify({{status:-1, body:"ERR "+e.message}});
  }}
}})()
"#
    )
}

/// `GET /json/version` responde? Usado como sinal de que o modo debug está ativo.
pub fn debug_available(port: u16) -> bool {
    http_get_json(port, "/json/version", Duration::from_millis(800)).is_ok()
}

/// Lê a lista de abas.
pub fn list_targets(port: u16) -> Result<Vec<CdpTarget>> {
    let value = http_get_json(port, "/json/list", Duration::from_secs(5))?;
    let targets: Vec<CdpTarget> = serde_json::from_value(value)?;
    Ok(targets)
}

/// Escolhe a página de chat do Doubao na ordem documentada pelo script original.
pub fn select_target(targets: &[CdpTarget]) -> Option<CdpTarget> {
    for pattern in ["doubao-chat/chat", "doubao-launcher/chat"] {
        if let Some(target) = targets
            .iter()
            .find(|t| t.url.contains(pattern) && !t.web_socket_url.is_empty())
        {
            return Some(target.clone());
        }
    }
    if let Some(target) = targets.iter().find(|t| {
        t.kind == "iframe" && t.url.contains("www.doubao.com") && !t.web_socket_url.is_empty()
    }) {
        return Some(target.clone());
    }
    targets
        .iter()
        .find(|t| t.url.contains("www.doubao.com") && !t.web_socket_url.is_empty())
        .cloned()
}

/// Espera a página de chat aparecer (o cliente demora alguns segundos).
pub fn wait_for_target(port: u16, timeout: Duration) -> Result<CdpTarget> {
    let deadline = Instant::now() + timeout;
    let mut last_error = None;
    while Instant::now() < deadline {
        match list_targets(port) {
            Ok(targets) => {
                if let Some(target) = select_target(&targets) {
                    return Ok(target);
                }
            }
            Err(err) => last_error = Some(err),
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    Err(last_error.unwrap_or_else(|| CdpError::Timeout("página de chat não apareceu".into())))
}

/// Avalia uma expressão na aba e devolve o valor retornado (`returnByValue`).
pub fn evaluate(ws_url: &str, expression: &str, timeout: Duration) -> Result<Value> {
    use tungstenite::client::IntoClientRequest;

    let request = ws_url
        .into_client_request()
        .map_err(|e| CdpError::Protocol(format!("URL WebSocket inválida: {e}")))?;
    let uri = request.uri();
    let host = uri
        .host()
        .ok_or_else(|| CdpError::Protocol("URL sem host".into()))?
        .to_string();
    let port = uri.port_u16().unwrap_or(80);
    let addr = (host.as_str(), port)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| CdpError::Protocol("host não resolvido".into()))?;
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;

    let (mut socket, _response) = tungstenite::client::client(request, stream)
        .map_err(|e| CdpError::Protocol(format!("handshake CDP falhou: {e}")))?;

    let payload = json!({
        "id": 1,
        "method": "Runtime.evaluate",
        "params": {
            "expression": expression,
            "awaitPromise": true,
            "returnByValue": true,
            "userGesture": true,
            "timeout": timeout.as_millis() as u64,
        }
    });
    socket.send(tungstenite::Message::Text(payload.to_string()))?;

    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() > deadline {
            return Err(CdpError::Timeout("Runtime.evaluate sem resposta".into()));
        }
        let message = socket.read()?;
        match message {
            tungstenite::Message::Text(text) => {
                let value: Value = serde_json::from_str(text.as_str())?;
                if value.get("id").and_then(Value::as_u64) != Some(1) {
                    continue;
                }
                if let Some(error) = value.get("error") {
                    return Err(CdpError::Protocol(format!("CDP: {error}")));
                }
                let result = value.get("result").cloned().unwrap_or(Value::Null);
                if let Some(exception) = result.get("exceptionDetails") {
                    let text = exception
                        .get("exception")
                        .and_then(|e| e.get("description"))
                        .and_then(Value::as_str)
                        .or_else(|| exception.get("text").and_then(Value::as_str))
                        .unwrap_or("exceção na página");
                    return Err(CdpError::Protocol(format!("página: {text}")));
                }
                return Ok(result
                    .get("result")
                    .and_then(|r| r.get("value"))
                    .cloned()
                    .unwrap_or(Value::Null));
            }
            tungstenite::Message::Ping(payload) => {
                socket.send(tungstenite::Message::Pong(payload))?;
            }
            tungstenite::Message::Close(_) => {
                return Err(CdpError::Protocol("conexão CDP fechada".into()))
            }
            _ => {}
        }
    }
}

pub fn read_memory(port: u16) -> Result<MemoryState> {
    let target = wait_for_target(port, Duration::from_secs(10))?;
    let value = evaluate(&target.web_socket_url, JS_GET, Duration::from_secs(60))?;
    let text = value
        .as_str()
        .ok_or_else(|| CdpError::Protocol("get_agentsmd não devolveu texto".into()))?;
    Ok(serde_json::from_str(text)?)
}

pub fn write_memory(port: u16, content: &str) -> Result<WriteState> {
    let target = wait_for_target(port, Duration::from_secs(10))?;
    let value = evaluate(
        &target.web_socket_url,
        &js_set(content),
        Duration::from_secs(90),
    )?;
    let text = value
        .as_str()
        .ok_or_else(|| CdpError::Protocol("set_agentsmd não devolveu texto".into()))?;
    Ok(serde_json::from_str(text)?)
}

/// Garante que o Doubao está rodando em modo debug.
///
/// Se já estiver, não faz nada. Se não, encerra as instâncias atuais e sobe o
/// binário correto (`app\Doubao.exe`) com `--remote-debugging-port`.
pub fn ensure_debug_endpoint(port: u16, localappdata: &Path, timeout: Duration) -> Result<()> {
    if debug_available(port) {
        return Ok(());
    }

    let exe = find_doubao_exe(localappdata).ok_or(CdpError::ClientNotFound)?;
    let app_exe = exe
        .parent()
        .map(|p| p.join("app").join("Doubao.exe"))
        .filter(|p| p.exists())
        .unwrap_or(exe);

    // `taskkill` é um executável, não um shell; falhar aqui não é fatal.
    let _ = Command::new("taskkill")
        .args(["/IM", "Doubao.exe", "/F"])
        .status();
    std::thread::sleep(Duration::from_secs(2));

    Command::new(&app_exe)
        .arg(format!("--remote-debugging-port={port}"))
        .spawn()?;

    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if debug_available(port) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(600));
    }
    Err(CdpError::Timeout(format!(
        "porta {port} não abriu; se o Doubao estiver na tela de login, entre e tente de novo"
    )))
}

fn find_doubao_exe(localappdata: &Path) -> Option<PathBuf> {
    let mut candidates = Vec::new();

    for var in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
        if let Some(dir) = std::env::var_os(var) {
            let dir = PathBuf::from(dir);
            candidates.push(dir.join("Doubao").join("Doubao.exe"));
            candidates.push(dir.join("Doubao").join("app").join("Doubao.exe"));
        }
    }
    candidates.push(localappdata.join("Doubao").join("Doubao.exe"));
    candidates.push(localappdata.join("Doubao").join("app").join("Doubao.exe"));
    candidates.push(PathBuf::from(r"E:\Doubao\Doubao.exe"));

    #[cfg(windows)]
    candidates.extend(registry_candidates());

    candidates.into_iter().find(|candidate| candidate.is_file())
}

#[cfg(windows)]
fn registry_candidates() -> Vec<PathBuf> {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;

    let mut out = Vec::new();
    let roots = [
        (
            HKEY_LOCAL_MACHINE,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            winreg::enums::HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];

    for (hive, path) in roots {
        let Ok(key) = RegKey::predef(hive).open_subkey(path) else {
            continue;
        };
        for subkey in key.enum_keys().flatten() {
            let Ok(entry) = key.open_subkey(&subkey) else {
                continue;
            };
            let name: String = entry.get_value("DisplayName").unwrap_or_default();
            if !(name.contains("豆包") || name.to_ascii_lowercase().contains("doubao")) {
                continue;
            }
            let Ok(location) = entry.get_value::<String, _>("InstallLocation") else {
                continue;
            };
            let location = location.trim_matches('"').trim_end_matches('\\');
            if location.is_empty() {
                continue;
            }
            out.push(PathBuf::from(location).join("Doubao.exe"));
        }
    }
    out
}

fn http_get_json(port: u16, path: &str, timeout: Duration) -> Result<Value> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;

    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| CdpError::Http("sem cabeçalho HTTP".into()))?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let body = &raw[split + 4..];

    let status_line = head.lines().next().unwrap_or_default();
    if !status_line.contains(" 200") {
        return Err(CdpError::Http(format!("status: {status_line}")));
    }

    let chunked = head.lines().any(|line| {
        line.to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
    });
    let body = if chunked {
        dechunk(body)?
    } else {
        body.to_vec()
    };

    Ok(serde_json::from_slice(&body)?)
}

fn dechunk(mut data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = data
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| CdpError::Http("chunk sem CRLF".into()))?;
        let size_text = String::from_utf8_lossy(&data[..line_end]);
        let size = usize::from_str_radix(size_text.trim(), 16)
            .map_err(|_| CdpError::Http(format!("chunk inválido: {size_text}")))?;
        data = &data[line_end + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size {
            return Err(CdpError::Http("chunk truncado".into()));
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_chat_before_iframe() {
        let targets = vec![
            CdpTarget {
                id: "1".into(),
                kind: "iframe".into(),
                url: "https://www.doubao.com/chat/".into(),
                web_socket_url: "ws://a".into(),
            },
            CdpTarget {
                id: "2".into(),
                kind: "page".into(),
                url: "https://www.doubao.com/doubao-chat/chat?x=1".into(),
                web_socket_url: "ws://b".into(),
            },
        ];
        let selected = select_target(&targets).unwrap();
        assert_eq!(selected.id, "2");
    }

    #[test]
    fn ignores_background_page() {
        let targets = vec![CdpTarget {
            id: "bg".into(),
            kind: "page".into(),
            url: "doubao://doubao-background/index.html".into(),
            web_socket_url: "ws://bg".into(),
        }];
        assert!(select_target(&targets).is_none());
    }

    #[test]
    fn decodes_chunked_body() {
        let raw = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(dechunk(raw).unwrap(), b"hello world");
    }

    #[test]
    fn js_set_escapes_user_content() {
        let js = js_set("linha \"perigosa\"\nsegunda");
        assert!(js.contains("linha \\\"perigosa\\\""));
        assert!(js.contains("\\nsegunda"));
    }
}
