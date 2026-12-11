//! Markup: a message as one editable string. Text is itself; a tag is `{name}`, `{name:value}`,
//! `{g.t}` or `{g.t:hex}`; a closing tag is `{/name}` or `{/g.t}`; a tag with text in its
//! parameter is `{name|form|form}` (or `{name:prefix|form|form}`); a literal brace is `{{` or
//! `}}`.

use crate::lms::Token;
use crate::profile::{Profile, Value};

/// Where and why markup does not parse.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line}, column {column}: {what}")]
pub struct MarkupError {
    pub line: usize,
    pub column: usize,
    pub what: String,
}

/// The `{…}` pieces of markup, left to right: `{{` and `}}` are literal braces, any other `{`
/// opens a tag that runs to the next `}` (or the end).
pub fn tags(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            i += 2;
        } else if rest.starts_with('{') {
            let end = rest.find('}').map_or(text.len(), |e| i + e + 1);
            out.push(&text[i..end]);
            i = end;
        } else {
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

/// Whether `new` keeps every tag of `old`, unchanged and in order: an edit of the text alone.
pub fn protected_edit(old: &str, new: &str) -> bool {
    tags(old) == tags(new)
}

/// The markup of `tokens`, with the profile's names.
pub fn print(tokens: &[Token], profile: &Profile) -> String {
    let mut out = String::new();
    for token in tokens {
        match token {
            Token::Text(text) => {
                for c in text.chars() {
                    match c {
                        '{' => out.push_str("{{"),
                        '}' => out.push_str("}}"),
                        c => out.push(c),
                    }
                }
            }
            Token::Tag {
                group,
                kind,
                params,
            } => out.push_str(&print_tag(*group, *kind, params, profile)),
            Token::End { group, kind } => match profile.tag(*group, *kind) {
                Some(named) => out.push_str(&format!("{{/{}}}", named.name)),
                None => out.push_str(&format!("{{/{group}.{kind}}}")),
            },
            Token::Gf { code, params } => out.push_str(&format!("{{{}}}", gf_body(*code, params))),
            Token::Pua(u) => out.push_str(&format!("{{pua:{u:04X}}}")),
        }
    }
    out
}

/// `gf:XXXX` or `gf:XXXX:p1,p2,…`, every number in hex.
fn gf_body(code: u16, params: &[u16]) -> String {
    let mut out = format!("gf:{code:04X}");
    for (k, p) in params.iter().enumerate() {
        out.push(if k == 0 { ':' } else { ',' });
        out.push_str(&format!("{p:X}"));
    }
    out
}

/// A Game Freak token from a tag body starting with `gf:` or `pua:` (names no profile may take);
/// `None` for any other body.
fn parse_gf(body: &str) -> Option<Result<Token, String>> {
    let number = |text: &str, what: &str| -> Result<u16, String> {
        if text.is_empty() || text.len() > 4 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("`{text}` is not a {what} (1 to 4 hex digits)"));
        }
        u16::from_str_radix(text, 16).map_err(|e| e.to_string())
    };
    if let Some(rest) = body.strip_prefix("pua:") {
        return Some(number(rest, "character").and_then(|u| {
            if crate::gftext::PUA.contains(&u) {
                Ok(Token::Pua(u))
            } else {
                Err(format!("U+{u:04X} is not a private-use character"))
            }
        }));
    }
    let rest = body.strip_prefix("gf:")?;
    Some((|| {
        let (code, params) = match rest.split_once(':') {
            Some((c, p)) => (c, Some(p)),
            None => (rest, None),
        };
        // hex first (every file written so far holds it), then a name
        // what looks like a number is judged as one, so its error names the digits
        let hex = code.bytes().all(|b| b.is_ascii_hexdigit());
        let code = if hex {
            number(code, "code")?
        } else {
            crate::gfcodes::by_name(code).ok_or_else(|| format!("no code is called `{code}`"))?
        };
        let params = match params {
            None => Vec::new(),
            Some(p) => p
                .split(',')
                .map(|x| number(x, "parameter"))
                .collect::<Result<_, _>>()?,
        };
        Ok(Token::Gf { code, params })
    })())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn print_tag(group: u16, kind: u16, params: &[u8], profile: &Profile) -> String {
    let numbered = || {
        if params.is_empty() {
            format!("{{{group}.{kind}}}")
        } else {
            format!("{{{group}.{kind}:{}}}", hex(params))
        }
    };
    let Some(named) = profile.tag(group, kind) else {
        return numbered();
    };
    let name = &named.name;
    if params.is_empty() {
        return format!("{{{name}}}");
    }
    if let Some(forms) = named.strings_at.and_then(|at| forms(params, at)) {
        let mut out = format!("{{{name}");
        let prefix = &params[..named.strings_at.unwrap_or(0)];
        if !prefix.is_empty() {
            out.push(':');
            out.push_str(&hex(prefix));
        }
        for form in forms {
            out.push('|');
            for c in form.chars() {
                if matches!(c, '\\' | '|' | '}') {
                    out.push('\\');
                }
                out.push(c);
            }
        }
        out.push('}');
        return out;
    }
    match (named.value, params.len()) {
        (Value::U16, 2) => format!("{{{name}:{}}}", u16::from_le_bytes([params[0], params[1]])),
        (Value::U32, 4) => format!(
            "{{{name}:{}}}",
            u32::from_le_bytes([params[0], params[1], params[2], params[3]])
        ),
        (Value::Hex, _) => format!("{{{name}:{}}}", hex(params)),
        // a value of the wrong size is shown as it is
        _ => numbered(),
    }
}

/// The length-prefixed UTF-16 strings of `params` from `at` to its end, if that is what it holds.
fn forms(params: &[u8], at: usize) -> Option<Vec<String>> {
    let mut forms = Vec::new();
    let mut i = at;
    if i >= params.len() {
        return None;
    }
    while i < params.len() {
        let len = usize::from(u16::from_le_bytes([*params.get(i)?, *params.get(i + 1)?]));
        let bytes = params.get(i + 2..i + 2 + len)?;
        if len % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect();
        forms.push(String::from_utf16(&units).ok()?);
        i += 2 + len;
    }
    Some(forms)
}

/// The tokens of `text`.
pub fn parse(text: &str, profile: &Profile) -> Result<Vec<Token>, MarkupError> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut plain = String::new();
    let (mut line, mut column) = (1, 1);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let (at_line, at_column) = (line, column);
        let error = |what: String| MarkupError {
            line: at_line,
            column: at_column,
            what,
        };
        match c {
            '{' if chars.get(i + 1) == Some(&'{') => {
                plain.push('{');
                i += 2;
                column += 2;
            }
            '}' if chars.get(i + 1) == Some(&'}') => {
                plain.push('}');
                i += 2;
                column += 2;
            }
            '}' => return Err(error("a lone } (write }} for a brace)".into())),
            '{' => {
                let mut j = i + 1;
                let mut body = String::new();
                loop {
                    match chars.get(j) {
                        None | Some('\n') => {
                            return Err(error("this tag is not closed with }".into()));
                        }
                        Some('\\') if j + 1 < chars.len() => {
                            body.push('\\');
                            body.push(chars[j + 1]);
                            j += 2;
                        }
                        Some('}') => break,
                        Some(&c) => {
                            body.push(c);
                            j += 1;
                        }
                    }
                }
                if !plain.is_empty() {
                    tokens.push(Token::Text(std::mem::take(&mut plain)));
                }
                tokens.push(parse_tag(&body, profile).map_err(error)?);
                column += j + 1 - i;
                i = j + 1;
            }
            '\n' => {
                plain.push('\n');
                line += 1;
                column = 1;
                i += 1;
            }
            '\u{0}' | '\u{e}' | '\u{f}' => {
                return Err(error(format!(
                    "the control character U+{:04X} would break the message",
                    u32::from(c)
                )));
            }
            c => {
                plain.push(c);
                column += 1;
                i += 1;
            }
        }
    }
    if !plain.is_empty() {
        tokens.push(Token::Text(plain));
    }
    Ok(tokens)
}

/// Splits `body` at unescaped '|', removing the escapes.
fn split_forms(body: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let (Some(next), Some(part)) = (chars.next(), parts.last_mut()) {
                    part.push(next);
                }
            }
            '|' => parts.push(String::new()),
            c => {
                if let Some(part) = parts.last_mut() {
                    part.push(c);
                }
            }
        }
    }
    parts
}

fn parse_hex(text: &str) -> Result<Vec<u8>, String> {
    let digits = text.as_bytes();
    if digits.len() % 2 != 0 || !digits.iter().all(u8::is_ascii_hexdigit) {
        return Err(format!("`{text}` is not hex (two digits per byte)"));
    }
    Ok((0..digits.len())
        .step_by(2)
        .map(|k| u8::from_str_radix(&text[k..k + 2], 16).unwrap_or(0))
        .collect())
}

/// `group.kind` of a numbered tag, or the named tag's.
fn tag_id(head: &str, profile: &Profile) -> Result<(u16, u16, bool), String> {
    if let Some((g, k)) = head.split_once('.') {
        if let (Ok(g), Ok(k)) = (g.parse::<u16>(), k.parse::<u16>()) {
            return Ok((g, k, false));
        }
    }
    match profile.tag_named(head) {
        Some(named) => Ok((named.group, named.kind, true)),
        None => Err(format!("unknown tag name `{head}`")),
    }
}

fn parse_tag(body: &str, profile: &Profile) -> Result<Token, String> {
    if let Some(token) = parse_gf(body) {
        return token;
    }
    if let Some(head) = body.strip_prefix('/') {
        let (group, kind, _) = tag_id(head, profile)?;
        return Ok(Token::End { group, kind });
    }
    let mut parts = split_forms(body);
    let head_value = parts.remove(0);
    let (head, value) = match head_value.split_once(':') {
        Some((h, v)) => (h.to_string(), Some(v.to_string())),
        None => (head_value.clone(), None),
    };
    let (group, kind, named) = tag_id(&head, profile)?;
    let named = if named {
        profile.tag(group, kind)
    } else {
        None
    };
    let has_forms = body.contains('|') && {
        // only an unescaped '|' starts forms
        let mut escaped = false;
        body.chars().any(|c| {
            let hit = c == '|' && !escaped;
            escaped = c == '\\' && !escaped;
            hit
        })
    };
    if has_forms {
        let Some(at) = named.and_then(|n| n.strings_at) else {
            return Err(format!("`{head}` has no forms (text after |)"));
        };
        let mut params = match &value {
            Some(v) => parse_hex(v)?,
            None => Vec::new(),
        };
        if params.len() != at {
            return Err(format!("`{head}` needs {at} prefix bytes before its forms"));
        }
        for form in &parts {
            let units: Vec<u16> = form.encode_utf16().collect();
            params.extend_from_slice(&((units.len() * 2) as u16).to_le_bytes());
            units
                .iter()
                .for_each(|u| params.extend_from_slice(&u.to_le_bytes()));
        }
        return Ok(Token::Tag {
            group,
            kind,
            params,
        });
    }
    let params = match (&value, named.map(|n| n.value)) {
        (None, _) => Vec::new(),
        (Some(v), Some(Value::U16)) => v
            .parse::<u16>()
            .map_err(|_| format!("`{v}` is not a number for {head} (0 to 65535)"))?
            .to_le_bytes()
            .to_vec(),
        (Some(v), Some(Value::U32)) => v
            .parse::<u32>()
            .map_err(|_| format!("`{v}` is not a number for {head} (0 to 4294967295)"))?
            .to_le_bytes()
            .to_vec(),
        (Some(v), _) => parse_hex(v)?,
    };
    Ok(Token::Tag {
        group,
        kind,
        params,
    })
}

/// The raw form of `tokens`: every tag as `[group.type]` or `[group.type:hex]`, a closing tag
/// as `[/group.type]`, a literal bracket as `[[` or `]]`. It needs no profile.
pub fn print_raw(tokens: &[Token]) -> String {
    let mut out = String::new();
    for token in tokens {
        match token {
            Token::Text(text) => {
                for c in text.chars() {
                    match c {
                        '[' => out.push_str("[["),
                        ']' => out.push_str("]]"),
                        c => out.push(c),
                    }
                }
            }
            Token::Tag {
                group,
                kind,
                params,
            } if params.is_empty() => out.push_str(&format!("[{group}.{kind}]")),
            Token::Tag {
                group,
                kind,
                params,
            } => out.push_str(&format!("[{group}.{kind}:{}]", hex(params))),
            Token::End { group, kind } => out.push_str(&format!("[/{group}.{kind}]")),
            Token::Gf { code, params } => out.push_str(&format!("[{}]", gf_body(*code, params))),
            Token::Pua(u) => out.push_str(&format!("[pua:{u:04X}]")),
        }
    }
    out
}

/// The tokens of raw-form `text`.
pub fn parse_raw(text: &str) -> Result<Vec<Token>, MarkupError> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut plain = String::new();
    let (mut line, mut column) = (1, 1);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let error = |what: String| MarkupError { line, column, what };
        match c {
            '[' if chars.get(i + 1) == Some(&'[') => {
                plain.push('[');
                i += 2;
                column += 2;
            }
            ']' if chars.get(i + 1) == Some(&']') => {
                plain.push(']');
                i += 2;
                column += 2;
            }
            ']' => return Err(error("a lone ] (write ]] for a bracket)".into())),
            '[' => {
                let Some(len) = chars[i + 1..].iter().position(|&c| c == ']' || c == '\n') else {
                    return Err(error("this tag is not closed with ]".into()));
                };
                let j = i + 1 + len;
                if chars[j] == '\n' {
                    return Err(error("this tag is not closed with ]".into()));
                }
                let body: String = chars[i + 1..j].iter().collect();
                if !plain.is_empty() {
                    tokens.push(Token::Text(std::mem::take(&mut plain)));
                }
                tokens.push(parse_raw_tag(&body).map_err(error)?);
                column += j + 1 - i;
                i = j + 1;
            }
            '\n' => {
                plain.push('\n');
                line += 1;
                column = 1;
                i += 1;
            }
            '\u{0}' | '\u{e}' | '\u{f}' => {
                return Err(error(format!(
                    "the control character U+{:04X} would break the message",
                    u32::from(c)
                )));
            }
            c => {
                plain.push(c);
                column += 1;
                i += 1;
            }
        }
    }
    if !plain.is_empty() {
        tokens.push(Token::Text(plain));
    }
    Ok(tokens)
}

/// `group.type`, `group.type:hex` or `/group.type`.
fn parse_raw_tag(body: &str) -> Result<Token, String> {
    if let Some(token) = parse_gf(body) {
        return token;
    }
    let numbers = |head: &str| -> Result<(u16, u16), String> {
        head.split_once('.')
            .filter(|(g, k)| [g, k].iter().all(|n| n.bytes().all(|b| b.is_ascii_digit())))
            .and_then(|(g, k)| Some((g.parse().ok()?, k.parse().ok()?)))
            .ok_or_else(|| format!("`{head}` is not group.type (two numbers 0 to 65535)"))
    };
    if let Some(head) = body.strip_prefix('/') {
        if head.contains(':') {
            return Err("a closing tag has no parameters".into());
        }
        let (group, kind) = numbers(head)?;
        return Ok(Token::End { group, kind });
    }
    let (head, params) = match body.split_once(':') {
        Some((head, value)) => (head, parse_hex(value)?),
        None => (body, Vec::new()),
    };
    if params.len() > usize::from(u16::MAX) {
        return Err("more parameter bytes than a tag holds".into());
    }
    let (group, kind) = numbers(head)?;
    Ok(Token::Tag {
        group,
        kind,
        params,
    })
}

#[cfg(test)]
#[path = "markup_tests.rs"]
mod tests;
