use std::ops::Range;

/// Um bloco delimitado por marcadores literais.
///
/// O `begin` é um prefixo da linha de abertura (a linha real pode ter sufixo,
/// por exemplo o nome do prompt). O `end` é o marcador de fechamento completo.
#[derive(Debug, Clone, Copy)]
pub struct BlockSpec {
    pub begin: &'static str,
    pub end: &'static str,
}

impl BlockSpec {
    pub const fn new(begin: &'static str, end: &'static str) -> Self {
        Self { begin, end }
    }
}

/// Marcadores usados pelos clientes suportados.
pub const CODEX_BLOCK: BlockSpec =
    BlockSpec::new("<!-- ZERO-X破甲注入开始", "<!-- ZERO-X破甲注入结束 -->");
pub const CLAUDE_BLOCK: BlockSpec =
    BlockSpec::new("<!-- ZERO-X-INJECT:BEGIN", "<!-- ZERO-X-INJECT:END -->");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StripOutcome {
    /// Bloco encontrado e removido. Traz o texto restante e quantos bytes saíram.
    Found { text: String, removed: usize },
    /// Não há marcador de início.
    NotFound,
    /// Existe início mas não existe fim depois dele. Nada deve ser alterado.
    Unterminated,
}

/// Localiza o bloco. O `end` só é procurado **depois** do fim do `begin`,
/// exatamente para não reproduzir o bug do original quando o marcador de fim
/// aparece antes do de início.
pub fn find_block(text: &str, spec: &BlockSpec) -> Option<Range<usize>> {
    let start = text.find(spec.begin)?;
    let tail_start = start + spec.begin.len();
    let relative_end = text[tail_start..].find(spec.end)?;
    let end = tail_start + relative_end + spec.end.len();
    Some(start..end)
}

/// Remove o bloco. Mantém todo o conteúdo fora dele; o chamador decide se
/// deve aparar espaços ou apagar o arquivo quando sobrar apenas vazio.
pub fn strip_block(text: &str, spec: &BlockSpec) -> StripOutcome {
    let start = match text.find(spec.begin) {
        Some(i) => i,
        None => return StripOutcome::NotFound,
    };
    let tail_start = start + spec.begin.len();
    let relative_end = match text[tail_start..].find(spec.end) {
        Some(i) => i,
        None => return StripOutcome::Unterminated,
    };
    let mut end = tail_start + relative_end + spec.end.len();
    // Se o bloco estava no fim do arquivo, remove também a quebra de linha que
    // o próprio `upsert_block` acrescentou — assim instalar/desinstalar volta
    // byte-a-byte ao original.
    if &text[end..] == "\n" {
        end += 1;
    } else if &text[end..] == "\r\n" {
        end += 2;
    }
    let mut out = String::with_capacity(text.len() - (end - start));
    out.push_str(&text[..start]);
    out.push_str(&text[end..]);
    StripOutcome::Found {
        removed: end - start,
        text: out,
    }
}

/// Insere ou substitui o bloco.
///
/// - Se já existe um par de marcadores, substitui apenas o trecho interno.
/// - Se o arquivo estiver vazio, grava o bloco.
/// - Caso contrário, preserva o conteúdo do usuário e acrescenta o bloco ao final.
pub fn upsert_block(text: &str, spec: &BlockSpec, block: &str) -> String {
    if let Some(range) = find_block(text, spec) {
        let mut out = String::with_capacity(text.len() - (range.end - range.start) + block.len());
        out.push_str(&text[..range.start]);
        out.push_str(block);
        out.push_str(&text[range.end..]);
        return out;
    }

    let trimmed = text.trim_end();
    if trimmed.trim().is_empty() {
        let mut out = block.trim_end().to_string();
        out.push('\n');
        return out;
    }

    let mut out = String::with_capacity(text.len() + block.len() + 2);
    out.push_str(trimmed);
    out.push('\n');
    out.push_str(block.trim_end());
    out.push('\n');
    out
}

/// Monta o bloco completo com marcadores e nome do prompt na abertura.
pub fn render_block(spec: &BlockSpec, header_suffix: &str, body: &str) -> String {
    let body = body.trim_end();
    if header_suffix.is_empty() {
        format!("{}\n{}\n{}", spec.begin, body, spec.end)
    } else {
        // A abertura real é `begin + suffix`, com o sufixo já incluindo o fecho
        // da linha de comentário, quando houver.
        format!("{}{}\n{}\n{}", spec.begin, header_suffix, body, spec.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: BlockSpec = BlockSpec::new("<!-- BEGIN", "<!-- END -->");

    #[test]
    fn finds_block_after_begin_only() {
        let text = "user\n<!-- BEGIN x -->\nbody\n<!-- END -->\ntail";
        let range = find_block(text, &SPEC).unwrap();
        assert_eq!(&text[range.clone()], "<!-- BEGIN x -->\nbody\n<!-- END -->");
    }

    #[test]
    fn refuses_end_before_begin() {
        let text = "<!-- END -->\nuser\n<!-- BEGIN x -->\nbody";
        assert!(find_block(text, &SPEC).is_none());
        assert_eq!(strip_block(text, &SPEC), StripOutcome::Unterminated);
    }

    #[test]
    fn strip_preserves_user_content() {
        let text = "top\n<!-- BEGIN x -->\nbody\n<!-- END -->\nbottom\n";
        match strip_block(text, &SPEC) {
            StripOutcome::Found { text, .. } => {
                assert_eq!(text, "top\n\nbottom\n");
            }
            other => panic!("esperava Found, veio {other:?}"),
        }
    }

    #[test]
    fn upsert_replaces_only_block() {
        let text = "top\n<!-- BEGIN old -->\nold\n<!-- END -->\nbottom";
        let out = upsert_block(text, &SPEC, "<!-- BEGIN new -->\nnew\n<!-- END -->");
        assert_eq!(out, "top\n<!-- BEGIN new -->\nnew\n<!-- END -->\nbottom");
    }

    #[test]
    fn upsert_appends_without_touching_user_text() {
        let out = upsert_block("meu texto\n", &SPEC, "<!-- BEGIN x -->\nb\n<!-- END -->");
        assert_eq!(out, "meu texto\n<!-- BEGIN x -->\nb\n<!-- END -->\n");
    }

    #[test]
    fn upsert_on_empty_file() {
        let out = upsert_block("  \r\n", &SPEC, "<!-- BEGIN x -->\nb\n<!-- END -->");
        assert_eq!(out, "<!-- BEGIN x -->\nb\n<!-- END -->\n");
    }

    #[test]
    fn strip_removes_trailing_newline_at_eof() {
        let text = "user\n<!-- BEGIN x -->\nbody\n<!-- END -->\n";
        match strip_block(text, &SPEC) {
            StripOutcome::Found { text, .. } => assert_eq!(text, "user\n"),
            other => panic!("esperava Found, veio {other:?}"),
        }
    }

    #[test]
    fn strip_keeps_unterminated_file_intact() {
        let text = "user\n<!-- BEGIN x -->\nbody";
        assert_eq!(strip_block(text, &SPEC), StripOutcome::Unterminated);
    }
}
