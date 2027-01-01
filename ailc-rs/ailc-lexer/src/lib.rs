//! AIL v4.2.0 Rust Lexer (`ailc-lexer`) — 1:1 token-compatible with Python `ailc/lexer.py`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: String,
    pub value: String,
    pub span: Span,
}

fn keyword_kind(ident: &str) -> Option<&'static str> {
    match ident {
        "fn" => Some("FN"),
        "let" => Some("LET"),
        "mut" => Some("MUT"),
        "struct" => Some("STRUCT"),
        "impl" => Some("IMPL"),
        "enum" => Some("ENUM"),
        "use" => Some("USE"),
        "pub" => Some("PUB"),
        "extern" => Some("EXTERN"),
        "return" => Some("RETURN"),
        "if" => Some("IF"),
        "else" => Some("ELSE"),
        "while" => Some("WHILE"),
        "for" => Some("FOR"),
        "in" => Some("IN"),
        "break" => Some("BREAK"),
        "continue" => Some("CONTINUE"),
        "true" => Some("TRUE"),
        "false" => Some("FALSE"),
        "async" => Some("ASYNC"),
        "await" => Some("AWAIT"),
        "spawn" => Some("SPAWN"),
        "as" => Some("AS"),
        "launch" => Some("LAUNCH"),
        "const" => Some("CONST"),
        "trait" => Some("TRAIT"),
        "match" => Some("MATCH"),
        "loop" => Some("LOOP"),
        _ => None,
    }
}

/// Tokenize. Span columns are 1-based UTF-8 **byte** columns on every
/// path (including inside string/char literals with non-ASCII text), so
/// consumers can slice source lines by column; the LSP server converts
/// to UTF-16 at its boundary.
pub fn tokenize(source: &str) -> Result<Vec<Token>, String> {
    let bytes = source.as_bytes();
    let n = bytes.len();
    let mut tokens: Vec<Token> = Vec::with_capacity(n / 4 + 16);
    let mut i: usize = if n >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF { 3 } else { 0 };
    let mut line: usize = 1;
    let mut col: usize = 1;

    while i < n {
        let ch = bytes[i];
        if ch == b' ' || ch == b'\t' || ch == b'\r' {
            i += 1;
            col += 1;
            continue;
        }
        if ch == b'\n' {
            i += 1;
            line += 1;
            col = 1;
            continue;
        }
        // Line / doc comment
        if ch == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            let start_col = col;
            let is_doc = i + 2 < n && bytes[i + 2] == b'/';
            let mut j = i + if is_doc { 3 } else { 2 };
            while j < n && bytes[j] != b'\n' {
                j += 1;
            }
            if is_doc {
                let text = source[i + 3..j].trim().to_string();
                tokens.push(Token {
                    kind: "DOC_COMMENT".to_string(),
                    value: text,
                    span: Span { line, col: start_col, end_line: line, end_col: start_col + (j - i) },
                });
            }
            col += j - i;
            i = j;
            continue;
        }
        // Block comment
        if ch == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            col += 2;
            let mut closed = false;
            while i + 1 < n {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    col += 2;
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                i += 1;
            }
            if !closed {
                return Err(format!("E0001: Unterminated block comment at {}:{}", line, col));
            }
            continue;
        }
        // Interpolated string literal f"..."
        if ch == b'f' && i + 1 < n && bytes[i + 1] == b'"' {
            let start_line = line;
            let start_col = col;
            i += 2;
            col += 2;
            let mut buf = String::new();
            let mut closed = false;
            while i < n {
                let c = bytes[i];
                if c == b'\\' && i + 1 < n {
                    let esc = bytes[i + 1];
                    match esc {
                        b'n' => buf.push('\n'),
                        b't' => buf.push('\t'),
                        b'r' => buf.push('\r'),
                        b'"' => buf.push('"'),
                        b'\\' => buf.push('\\'),
                        b'0' => buf.push('\0'),
                        b'\'' => buf.push('\''),
                        // Escaped braces stay distinguishable from
                        // interpolation braces in the template buffer:
                        // encode them as the `{{`/`}}` literal-brace
                        // spelling every downstream scanner already
                        // treats as literal text.
                        b'{' => buf.push_str("{{"),
                        b'}' => buf.push_str("}}"),
                        other => {
                            return Err(format!(
                                "E0001: Unknown escape sequence '\\{}' in string literal at {}:{}",
                                other as char, start_line, start_col
                            ))
                        }
                    }
                    i += 2;
                    col += 2;
                    continue;
                }
                if c == b'"' {
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == b'\n' {
                    line += 1;
                    col = 1;
                    buf.push('\n');
                    i += 1;
                } else if c < 0x80 {
                    col += 1;
                    buf.push(c as char);
                    i += 1;
                } else if let Some(ch_u) = source[i..].chars().next() {
                    col += ch_u.len_utf8();
                    buf.push(ch_u);
                    i += ch_u.len_utf8();
                } else {
                    col += 1;
                    i += 1;
                }
            }
            if !closed {
                return Err(format!("E0001: Unterminated interpolated string literal at {}:{}", start_line, start_col));
            }
            tokens.push(Token {
                kind: "FSTRING".to_string(),
                value: buf,
                span: Span { line: start_line, col: start_col, end_line: line, end_col: col },
            });
            continue;
        }
        // String literal
        if ch == b'"' {
            let start_col = col;
            i += 1;
            col += 1;
            let mut buf = String::new();
            let mut closed = false;
            while i < n {
                let c = bytes[i];
                if c == b'\\' && i + 1 < n {
                    let esc = bytes[i + 1];
                    match esc {
                        b'n' => buf.push('\n'),
                        b't' => buf.push('\t'),
                        b'r' => buf.push('\r'),
                        b'"' => buf.push('"'),
                        b'\\' => buf.push('\\'),
                        b'0' => buf.push('\0'),
                        b'\'' => buf.push('\''),
                        other => {
                            return Err(format!(
                                "E0001: Unknown escape sequence '\\{}' in string literal at {}:{}",
                                other as char, line, start_col
                            ))
                        }
                    }
                    i += 2;
                    col += 2;
                    continue;
                }
                if c == b'"' {
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == b'\n' {
                    line += 1;
                    col = 1;
                    buf.push('\n');
                    i += 1;
                } else if c < 0x80 {
                    col += 1;
                    buf.push(c as char);
                    i += 1;
                } else if let Some(ch_u) = source[i..].chars().next() {
                    col += ch_u.len_utf8();
                    buf.push(ch_u);
                    i += ch_u.len_utf8();
                } else {
                    col += 1;
                    i += 1;
                }
            }
            if !closed {
                return Err(format!("E0001: Unterminated string literal at {}:{}", line, start_col));
            }
            tokens.push(Token {
                kind: "STRING".to_string(),
                value: buf,
                span: Span { line, col: start_col, end_line: line, end_col: col },
            });
            continue;
        }
        // Lifetime ('a, 'static) vs char literal ('a'): a quote followed
        // by an identifier NOT closed by a quote is a lifetime token.
        if ch == b'\''
            && i + 1 < n
            && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
        {
            let mut j = i + 1;
            while j < n && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j >= n || bytes[j] != b'\'' {
                tokens.push(Token {
                    kind: "LIFETIME".to_string(),
                    value: source[i..j].to_string(),
                    span: Span { line, col, end_line: line, end_col: col + (j - i) },
                });
                col += j - i;
                i = j;
                continue;
            }
        }
        // Char literal ('a', '\n', etc.)
        if ch == b'\'' {
            let start_line = line;
            let start_col = col;
            i += 1;
            col += 1;
            if i >= n || bytes[i] == b'\'' {
                return Err(format!("E0001: Empty or unterminated character literal at {}:{}", start_line, start_col));
            }
            let ch_val: char = if bytes[i] == b'\\' {
                i += 1;
                col += 1;
                if i >= n {
                    return Err(format!("E0001: Unterminated character literal at {}:{}", start_line, start_col));
                }
                let esc = bytes[i];
                i += 1;
                col += 1;
                match esc {
                    b'n' => '\n',
                    b't' => '\t',
                    b'r' => '\r',
                    b'"' => '"',
                    b'\'' => '\'',
                    b'\\' => '\\',
                    b'0' => '\0',
                    other => return Err(format!("E0001: Unknown escape sequence '\\{}' in character literal at {}:{}", other as char, start_line, start_col)),
                }
            } else if bytes[i] == b'\n' {
                return Err(format!("E0001: Unterminated character literal at {}:{}", start_line, start_col));
            } else if let Some(ch_u) = source[i..].chars().next() {
                i += ch_u.len_utf8();
                col += ch_u.len_utf8();
                ch_u
            } else {
                return Err(format!("E0001: Unterminated character literal at {}:{}", start_line, start_col));
            };
            if i >= n || bytes[i] != b'\'' {
                return Err(format!("E0001: Character literal must contain exactly one character at {}:{}", start_line, start_col));
            }
            i += 1;
            col += 1;
            tokens.push(Token {
                kind: "CHAR".to_string(),
                value: (ch_val as u32).to_string(),
                span: Span { line: start_line, col: start_col, end_line: line, end_col: col },
            });
            continue;
        }
        // Number literal (INT or FLOAT)
        if ch.is_ascii_digit() {
            let start = i;
            let start_col = col;
            let mut is_float = false;
            if ch == b'0' && i + 1 < n && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O') {
                let prefix = bytes[i + 1].to_ascii_lowercase();
                i += 2; col += 2;
                let mut digit_count = 0usize;
                while i < n {
                    let b = bytes[i];
                    let ok = match prefix {
                        b'x' => b.is_ascii_hexdigit(),
                        b'b' => b == b'0' || b == b'1',
                        _ => (b'0'..=b'7').contains(&b),
                    };
                    if ok {
                        digit_count += 1;
                        i += 1; col += 1;
                    } else if b == b'_' {
                        i += 1; col += 1;
                    } else {
                        break;
                    }
                }
                if digit_count == 0 || (i < n && bytes[i].is_ascii_alphanumeric()) {
                    let base = if prefix == b'x' { 16 } else if prefix == b'b' { 2 } else { 8 };
                    return Err(format!("E0001: Malformed base-{} integer literal at {}:{}", base, line, start_col));
                }
                let raw: String = source[start..i].chars().filter(|&c| c != '_').collect();
                tokens.push(Token {
                    kind: "INT".to_string(),
                    value: raw,
                    span: Span { line, col: start_col, end_line: line, end_col: col },
                });
                continue;
            }
            while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
                col += 1;
            }
            if i + 1 < n && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                is_float = true;
                i += 1;
                col += 1;
                while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                    col += 1;
                }
            }
            if i < n && (bytes[i] == b'e' || bytes[i] == b'E') {
                is_float = true;
                i += 1;
                col += 1;
                if i < n && (bytes[i] == b'+' || bytes[i] == b'-') {
                    i += 1;
                    col += 1;
                }
                let exp_start = i;
                while i < n && bytes[i].is_ascii_digit() {
                    i += 1;
                    col += 1;
                }
                if i == exp_start {
                    return Err(format!(
                        "E0001: Malformed float literal: exponent has no digits at {}:{}",
                        line, start_col
                    ));
                }
            }
            let raw: String = source[start..i].chars().filter(|&c| c != '_').collect();
            tokens.push(Token {
                kind: if is_float { "FLOAT" } else { "INT" }.to_string(),
                value: raw,
                span: Span { line, col: start_col, end_line: line, end_col: col },
            });
            continue;
        }
        // Identifier / Keyword
        if ch.is_ascii_alphabetic() || ch == b'_' {
            let start = i;
            let start_col = col;
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
                col += 1;
            }
            let ident = &source[start..i];
            let kind = keyword_kind(ident).unwrap_or("IDENT");
            tokens.push(Token {
                kind: kind.to_string(),
                value: ident.to_string(),
                span: Span { line, col: start_col, end_line: line, end_col: col },
            });
            continue;
        }
        // 3-char operators (byte-slice match: UTF-8 boundary safe)
        if i + 3 <= n {
            let b3 = &bytes[i..i + 3];
            let k3 = match b3 {
                b"<<<" => Some(("LAUNCH_L", "<<<")),
                b">>>" => Some(("LAUNCH_R", ">>>")),
                b"<<=" => Some(("SHLEQ", "<<=")),
                b">>=" => Some(("SHREQ", ">>=")),
                b"..=" => Some(("DOTDOTEQ", "..=")),
                _ => None,
            };
            if let Some((k, v)) = k3 {
                tokens.push(Token {
                    kind: k.to_string(),
                    value: v.to_string(),
                    span: Span { line, col, end_line: line, end_col: col + 3 },
                });
                i += 3;
                col += 3;
                continue;
            }
        }
        // 2-char operators (byte-slice match: UTF-8 boundary safe)
        if i + 2 <= n {
            let b2 = &bytes[i..i + 2];
            let k2 = match b2 {
                b"->" => Some(("ARROW", "->")),
                b"=>" => Some(("FATARROW", "=>")),
                b"::" => Some(("COLONCOLON", "::")),
                b".." => Some(("DOTDOT", "..")),
                b"==" => Some(("EQEQ", "==")),
                b"!=" => Some(("NEQ", "!=")),
                b"<=" => Some(("LE", "<=")),
                b">=" => Some(("GE", ">=")),
                b"&&" => Some(("ANDAND", "&&")),
                b"||" => Some(("OROR", "||")),
                b"+=" => Some(("PLUSEQ", "+=")),
                b"-=" => Some(("MINUSEQ", "-=")),
                b"*=" => Some(("STAREQ", "*=")),
                b"/=" => Some(("SLASHEQ", "/=")),
                b"%=" => Some(("PERCENTEQ", "%=")),
                b"|=" => Some(("PIPEEQ", "|=")),
                b"&=" => Some(("AMPEQ", "&=")),
                b"^=" => Some(("CARETEQ", "^=")),
                b"<<" => Some(("SHL", "<<")),
                b">>" => Some(("SHR", ">>")),
                _ => None,
            };
            if let Some((k, v)) = k2 {
                tokens.push(Token {
                    kind: k.to_string(),
                    value: v.to_string(),
                    span: Span { line, col, end_line: line, end_col: col + 2 },
                });
                i += 2;
                col += 2;
                continue;
            }
        }
        // 1-char operators
        let k1 = match ch {
            b'(' => Some("LPAREN"),
            b')' => Some("RPAREN"),
            b'{' => Some("LBRACE"),
            b'}' => Some("RBRACE"),
            b'[' => Some("LBRACKET"),
            b']' => Some("RBRACKET"),
            b',' => Some("COMMA"),
            b':' => Some("COLON"),
            b';' => Some("SEMI"),
            b'.' => Some("DOT"),
            b'+' => Some("PLUS"),
            b'-' => Some("MINUS"),
            b'*' => Some("STAR"),
            b'/' => Some("SLASH"),
            b'%' => Some("PERCENT"),
            b'=' => Some("EQ"),
            b'<' => Some("LT"),
            b'>' => Some("GT"),
            b'!' => Some("BANG"),
            b'&' => Some("AMP"),
            b'|' => Some("PIPE"),
            b'^' => Some("CARET"),
            b'~' => Some("TILDE"),
            b'@' => Some("AT"),
            b'?' => Some("QUESTION"),
            _ => None,
        };
        if let Some(k) = k1 {
            tokens.push(Token {
                kind: k.to_string(),
                value: (ch as char).to_string(),
                span: Span { line, col, end_line: line, end_col: col + 1 },
            });
            i += 1;
            col += 1;
            continue;
        }
        let bad_ch = source[i..].chars().next().unwrap_or(ch as char);
        return Err(format!("E0001: Unexpected character '{}' at {}:{}", bad_ch, line, col));
    }

    tokens.push(Token {
        kind: "EOF".to_string(),
        value: String::new(),
        span: Span { line, col, end_line: line, end_col: col },
    });
    Ok(tokens)
}
