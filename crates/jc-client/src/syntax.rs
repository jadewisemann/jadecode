//! 가벼운 구문 강조: 확장자로 언어를 고르고 한 줄을 키워드·문자열·주석·숫자 구간으로 나눈다.
//!
//! 정확한 파서가 아니다. diff 화면이 읽기 쉬울 만큼만 칠한다. 여러 줄 주석과
//! 파이썬 세 따옴표 문자열은 `State`로 다음 줄에 잇는다.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    /// ts·tsx·js·jsx·mjs·cjs
    Js,
    Python,
    Go,
    Markdown,
    Toml,
    Json,
    Yaml,
    Plain,
}

/// 구간 종류. 칠하지 않는 글은 구간이 없다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tok {
    Keyword,
    Str,
    Comment,
    Num,
    /// 대문자로 시작하는 이름(타입).
    Type,
    /// 부르는 이름(`foo(`·`println!`).
    Func,
    /// 설정 파일의 열쇠, 마크다운 제목, 속성(`#[…]`·`@deco`).
    Key,
    /// 목록 기호 따위.
    Punct,
}

/// (바이트 범위, 종류). 범위는 글자 경계에 있고 겹치지 않으며 차례대로다.
pub type Span = (Range<usize>, Tok);

/// 줄을 넘어 이어지는 상태.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct State {
    /// `/* … */` 안.
    block_comment: bool,
    /// 파이썬 세 따옴표 문자열 안(`"` 또는 `'`).
    triple: Option<u8>,
}

/// 경로의 확장자(또는 이름)로 언어를 고른다.
pub fn lang_for(path: &str) -> Lang {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext.to_ascii_lowercase().as_str() {
        "rs" => Lang::Rust,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => Lang::Js,
        "py" | "pyi" => Lang::Python,
        "go" => Lang::Go,
        "md" | "markdown" => Lang::Markdown,
        "toml" => Lang::Toml,
        "json" | "jsonc" | "json5" => Lang::Json,
        "yaml" | "yml" => Lang::Yaml,
        _ if name == "Cargo.lock" => Lang::Toml,
        _ => Lang::Plain,
    }
}

const RUST_KW: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while",
];
const JS_KW: &[&str] = &[
    "abstract",
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "declare",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "from",
    "function",
    "get",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "keyof",
    "let",
    "new",
    "null",
    "of",
    "private",
    "protected",
    "public",
    "readonly",
    "return",
    "satisfies",
    "set",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "type",
    "typeof",
    "undefined",
    "var",
    "void",
    "while",
    "yield",
];
const PY_KW: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise", "return", "self",
    "try", "while", "with", "yield",
];
const GO_KW: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "false",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "iota",
    "map",
    "nil",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "true",
    "type",
    "var",
];

/// 한 줄을 칠한다. `st`는 앞 줄에서 이어받고 다음 줄로 넘긴다.
pub fn tokens(lang: Lang, line: &str, st: &mut State) -> Vec<Span> {
    match lang {
        Lang::Rust => code(line, st, RUST_KW, CodeOpts::RUST),
        Lang::Js => code(line, st, JS_KW, CodeOpts::JS),
        Lang::Go => code(line, st, GO_KW, CodeOpts::GO),
        Lang::Python => code(line, st, PY_KW, CodeOpts::PY),
        Lang::Markdown => markdown(line),
        Lang::Toml => toml(line),
        Lang::Json => json(line),
        Lang::Yaml => yaml(line),
        Lang::Plain => vec![],
    }
}

#[derive(Clone, Copy)]
struct CodeOpts {
    /// `//`·`/* */` 주석.
    slash_comments: bool,
    /// `#` 주석.
    hash_comment: bool,
    /// 백틱 문자열.
    backtick: bool,
    /// `'`가 문자 하나(러스트)인가, 문자열(그 밖)인가.
    char_quote: bool,
    /// 세 따옴표 문자열(파이썬).
    triple: bool,
    /// `#[…]`(러스트)·`@이름`(파이썬·ts) 속성.
    rust_attr: bool,
    at_decorator: bool,
}

impl CodeOpts {
    const RUST: Self = Self {
        slash_comments: true,
        hash_comment: false,
        backtick: false,
        char_quote: true,
        triple: false,
        rust_attr: true,
        at_decorator: false,
    };
    const JS: Self = Self {
        slash_comments: true,
        hash_comment: false,
        backtick: true,
        char_quote: false,
        triple: false,
        rust_attr: false,
        at_decorator: true,
    };
    const GO: Self = Self {
        slash_comments: true,
        hash_comment: false,
        backtick: true,
        char_quote: true,
        triple: false,
        rust_attr: false,
        at_decorator: false,
    };
    const PY: Self = Self {
        slash_comments: false,
        hash_comment: true,
        backtick: false,
        char_quote: false,
        triple: true,
        rust_attr: false,
        at_decorator: true,
    };
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b'$'
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

/// 이스케이프를 건너뛰며 닫는 따옴표 다음 위치를 찾는다. 없으면 줄 끝.
fn string_end(b: &[u8], from: usize, q: u8) -> usize {
    let mut i = from;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] == q {
            return i + 1;
        }
        i += 1;
    }
    b.len()
}

/// 바이트 위치를 앞쪽 글자 경계로 맞춘다.
fn floor(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn push(out: &mut Vec<Span>, s: &str, a: usize, b: usize, t: Tok) {
    let (a, b) = (floor(s, a), floor(s, b));
    if a < b {
        out.push((a..b, t));
    }
}

fn code(line: &str, st: &mut State, kw: &[&str], o: CodeOpts) -> Vec<Span> {
    let b = line.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    // 앞 줄에서 이어진 주석·문자열.
    if st.block_comment {
        match line.find("*/") {
            Some(e) => {
                push(&mut out, line, 0, e + 2, Tok::Comment);
                st.block_comment = false;
                i = e + 2;
            }
            None => {
                push(&mut out, line, 0, b.len(), Tok::Comment);
                return out;
            }
        }
    }
    if let Some(q) = st.triple {
        let close = [q, q, q];
        match find_bytes(b, 0, &close) {
            Some(e) => {
                push(&mut out, line, 0, e + 3, Tok::Str);
                st.triple = None;
                i = e + 3;
            }
            None => {
                push(&mut out, line, 0, b.len(), Tok::Str);
                return out;
            }
        }
    }
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied().unwrap_or(0);
        if o.slash_comments && c == b'/' && next == b'/' {
            push(&mut out, line, i, b.len(), Tok::Comment);
            break;
        }
        if o.slash_comments && c == b'/' && next == b'*' {
            match find_bytes(b, i + 2, b"*/") {
                Some(e) => {
                    push(&mut out, line, i, e + 2, Tok::Comment);
                    i = e + 2;
                    continue;
                }
                None => {
                    push(&mut out, line, i, b.len(), Tok::Comment);
                    st.block_comment = true;
                    break;
                }
            }
        }
        if o.hash_comment && c == b'#' {
            push(&mut out, line, i, b.len(), Tok::Comment);
            break;
        }
        if o.triple
            && (c == b'"' || c == b'\'')
            && b.get(i + 1) == Some(&c)
            && b.get(i + 2) == Some(&c)
        {
            match find_bytes(b, i + 3, &[c, c, c]) {
                Some(e) => {
                    push(&mut out, line, i, e + 3, Tok::Str);
                    i = e + 3;
                }
                None => {
                    push(&mut out, line, i, b.len(), Tok::Str);
                    st.triple = Some(c);
                    i = b.len();
                }
            }
            continue;
        }
        if c == b'"' || (o.backtick && c == b'`') || (c == b'\'' && !o.char_quote) {
            let e = string_end(b, i + 1, c);
            push(&mut out, line, i, e, Tok::Str);
            i = e;
            continue;
        }
        if c == b'\'' && o.char_quote {
            // 문자 하나('a', '\n', '가')면 문자열, 아니면 러스트 수명('a)이다.
            let e = string_end(b, i + 1, b'\'');
            let inner = &line[floor(line, i + 1)..floor(line, e.saturating_sub(1).max(i + 1))];
            if e <= b.len()
                && b.get(e - 1) == Some(&b'\'')
                && e > i + 1
                && (inner.starts_with('\\') || inner.chars().count() == 1)
            {
                push(&mut out, line, i, e, Tok::Str);
                i = e;
            } else {
                let mut j = i + 1;
                while j < b.len() && is_ident(b[j]) {
                    j += 1;
                }
                push(&mut out, line, i, j, Tok::Type);
                i = j.max(i + 1);
            }
            continue;
        }
        if o.rust_attr
            && c == b'#'
            && (next == b'[' || (next == b'!' && b.get(i + 2) == Some(&b'[')))
        {
            let e = b[i..]
                .iter()
                .position(|&x| x == b']')
                .map(|p| i + p + 1)
                .unwrap_or(b.len());
            push(&mut out, line, i, e, Tok::Key);
            i = e;
            continue;
        }
        if o.at_decorator && c == b'@' && is_ident_start(next) {
            let mut j = i + 1;
            while j < b.len() && (is_ident(b[j]) || b[j] == b'.') {
                j += 1;
            }
            push(&mut out, line, i, j, Tok::Key);
            i = j;
            continue;
        }
        if c.is_ascii_digit() && (i == 0 || !is_ident(b[i - 1])) {
            let mut j = i + 1;
            while j < b.len()
                && (b[j].is_ascii_alphanumeric()
                    || b[j] == b'_'
                    || (b[j] == b'.' && b.get(j + 1).is_some_and(|x| x.is_ascii_digit())))
            {
                j += 1;
            }
            push(&mut out, line, i, j, Tok::Num);
            i = j;
            continue;
        }
        if is_ident_start(c) {
            let mut j = i + 1;
            while j < b.len() && is_ident(b[j]) {
                j += 1;
            }
            let word = &line[i..j];
            let after = b.get(j).copied().unwrap_or(0);
            let tok = if kw.contains(&word) {
                Some(Tok::Keyword)
            } else if after == b'(' || (o.rust_attr && after == b'!' && b.get(j + 1) != Some(&b'='))
            {
                Some(Tok::Func)
            } else if word.as_bytes()[0].is_ascii_uppercase() {
                Some(Tok::Type)
            } else {
                None
            };
            if let Some(t) = tok {
                let end = if t == Tok::Func && after == b'!' {
                    j + 1
                } else {
                    j
                };
                push(&mut out, line, i, end, t);
                i = end;
            } else {
                i = j;
            }
            continue;
        }
        i += 1;
    }
    out
}

fn find_bytes(b: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    if from > b.len() || pat.is_empty() {
        return None;
    }
    b[from..]
        .windows(pat.len())
        .position(|w| w == pat)
        .map(|p| from + p)
}

/// 마크다운: 제목 줄, 인용, 목록 기호, 울타리, 인라인 코드, 링크 주소.
fn markdown(line: &str) -> Vec<Span> {
    let t = line.trim_start();
    let lead = line.len() - t.len();
    let mut out = vec![];
    if t.starts_with('#') {
        let hashes = t.bytes().take_while(|&c| c == b'#').count();
        if hashes <= 6 && t.as_bytes().get(hashes).is_none_or(|&c| c == b' ') {
            push(&mut out, line, 0, line.len(), Tok::Key);
            return out;
        }
    }
    if t.starts_with("```") || t.starts_with("~~~") {
        push(&mut out, line, 0, line.len(), Tok::Comment);
        return out;
    }
    if t.starts_with('>') {
        push(&mut out, line, 0, line.len(), Tok::Comment);
        return out;
    }
    let mut i = lead;
    let b = line.as_bytes();
    if t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") {
        push(&mut out, line, lead, lead + 1, Tok::Punct);
        i = lead + 2;
        if line[i..].starts_with("[ ]") || line[i..].starts_with("[x]") {
            push(&mut out, line, i, i + 3, Tok::Punct);
            i += 3;
        }
    } else {
        let digits = t.bytes().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && t[digits..].starts_with(". ") {
            push(&mut out, line, lead, lead + digits + 1, Tok::Punct);
            i = lead + digits + 2;
        }
    }
    while i < b.len() {
        if b[i] == b'`' {
            let e = b[i + 1..]
                .iter()
                .position(|&c| c == b'`')
                .map(|p| i + 1 + p + 1)
                .unwrap_or(b.len());
            push(&mut out, line, i, e, Tok::Str);
            i = e;
            continue;
        }
        if b[i] == b']' && b.get(i + 1) == Some(&b'(') {
            let e = b[i + 2..]
                .iter()
                .position(|&c| c == b')')
                .map(|p| i + 2 + p + 1)
                .unwrap_or(b.len());
            push(&mut out, line, i + 1, e, Tok::Func);
            i = e;
            continue;
        }
        i += 1;
    }
    out
}

/// 값 자리의 문자열·숫자·참거짓을 칠한다(`#` 주석은 `hash`면).
fn values(line: &str, from: usize, hash: bool, out: &mut Vec<Span>) {
    let b = line.as_bytes();
    let mut i = from;
    while i < b.len() {
        let c = b[i];
        if hash && c == b'#' && (i == 0 || b[i - 1] == b' ' || b[i - 1] == b'\t') {
            push(out, line, i, b.len(), Tok::Comment);
            return;
        }
        if c == b'"' || c == b'\'' {
            let e = string_end(b, i + 1, c);
            push(out, line, i, e, Tok::Str);
            i = e;
            continue;
        }
        if (c.is_ascii_digit() || (c == b'-' && b.get(i + 1).is_some_and(|x| x.is_ascii_digit())))
            && (i == 0 || !is_ident(b[i - 1]))
        {
            let mut j = i + 1;
            while j < b.len()
                && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'.' | b'_' | b':' | b'-'))
            {
                j += 1;
            }
            push(out, line, i, j, Tok::Num);
            i = j;
            continue;
        }
        if is_ident_start(c) && (i == 0 || !is_ident(b[i - 1])) {
            let mut j = i + 1;
            while j < b.len() && is_ident(b[j]) {
                j += 1;
            }
            if matches!(
                &line[i..j],
                "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "inf" | "nan"
            ) {
                push(out, line, i, j, Tok::Keyword);
            }
            i = j;
            continue;
        }
        i += 1;
    }
}

fn toml(line: &str) -> Vec<Span> {
    let t = line.trim_start();
    let lead = line.len() - t.len();
    let mut out = vec![];
    if t.starts_with('#') {
        push(&mut out, line, lead, line.len(), Tok::Comment);
        return out;
    }
    if t.starts_with('[') {
        let e = t.rfind(']').map(|p| lead + p + 1).unwrap_or(line.len());
        push(&mut out, line, lead, e, Tok::Key);
        values(line, e, true, &mut out);
        return out;
    }
    // 열쇠 = 값. 따옴표 안의 `=`는 열쇠로 보지 않는다.
    if let Some(eq) = key_end(t, b'=') {
        push(
            &mut out,
            line,
            lead,
            lead + t[..eq].trim_end().len(),
            Tok::Key,
        );
        values(line, lead + eq + 1, true, &mut out);
    } else {
        values(line, lead, true, &mut out);
    }
    out
}

/// 열쇠 끝(구분 기호 위치). 따옴표로 감싼 열쇠를 견딘다.
fn key_end(t: &str, sep: u8) -> Option<usize> {
    let b = t.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => i = string_end(b, i + 1, b[i]),
            c if c == sep => return (i > 0).then_some(i),
            b' ' | b'\t' | b'.' | b'-' | b'_' => i += 1,
            c if is_ident(c) => i += 1,
            _ => return None,
        }
    }
    None
}

fn json(line: &str) -> Vec<Span> {
    let b = line.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            push(&mut out, line, i, b.len(), Tok::Comment);
            break;
        }
        if c == b'"' {
            let e = string_end(b, i + 1, b'"');
            let rest = line[e..].trim_start();
            let t = if rest.starts_with(':') {
                Tok::Key
            } else {
                Tok::Str
            };
            push(&mut out, line, i, e, t);
            i = e;
            continue;
        }
        if c.is_ascii_digit() || (c == b'-' && b.get(i + 1).is_some_and(|x| x.is_ascii_digit())) {
            let mut j = i + 1;
            while j < b.len()
                && (b[j].is_ascii_digit() || matches!(b[j], b'.' | b'e' | b'E' | b'+' | b'-'))
            {
                j += 1;
            }
            push(&mut out, line, i, j, Tok::Num);
            i = j;
            continue;
        }
        if c.is_ascii_alphabetic() {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_alphabetic() {
                j += 1;
            }
            if matches!(&line[i..j], "true" | "false" | "null") {
                push(&mut out, line, i, j, Tok::Keyword);
            }
            i = j;
            continue;
        }
        i += 1;
    }
    out
}

fn yaml(line: &str) -> Vec<Span> {
    let t = line.trim_start();
    let mut lead = line.len() - t.len();
    let mut out = vec![];
    if t.starts_with('#') {
        push(&mut out, line, lead, line.len(), Tok::Comment);
        return out;
    }
    if t == "---" || t == "..." {
        push(&mut out, line, lead, line.len(), Tok::Punct);
        return out;
    }
    let mut t = t;
    if let Some(r) = t.strip_prefix("- ") {
        push(&mut out, line, lead, lead + 1, Tok::Punct);
        lead += 2;
        t = r;
    }
    match key_end(t, b':').filter(|&k| t[k + 1..].is_empty() || t[k + 1..].starts_with([' ', '\t']))
    {
        Some(k) => {
            push(&mut out, line, lead, lead + k, Tok::Key);
            values(line, lead + k + 1, true, &mut out);
        }
        None => values(line, lead, true, &mut out),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 칠한 구간을 (글, 종류)로 본다.
    fn spans(lang: Lang, line: &str) -> Vec<(&str, Tok)> {
        let mut st = State::default();
        tokens(lang, line, &mut st)
            .into_iter()
            .map(|(r, t)| (&line[r], t))
            .collect()
    }

    fn well_formed(line: &str, v: &[Span]) {
        let mut end = 0;
        for (r, _) in v {
            assert!(
                r.start >= end && r.start < r.end && r.end <= line.len(),
                "{line:?} {v:?}"
            );
            assert!(line.is_char_boundary(r.start) && line.is_char_boundary(r.end));
            end = r.end;
        }
    }

    #[test]
    fn picks_language_by_extension() {
        assert_eq!(lang_for("src/main.rs"), Lang::Rust);
        assert_eq!(lang_for("a/b/Login.TSX"), Lang::Js);
        assert_eq!(lang_for("x.mjs"), Lang::Js);
        assert_eq!(lang_for("tool.py"), Lang::Python);
        assert_eq!(lang_for("main.go"), Lang::Go);
        assert_eq!(lang_for("README.md"), Lang::Markdown);
        assert_eq!(lang_for("Cargo.toml"), Lang::Toml);
        assert_eq!(lang_for("Cargo.lock"), Lang::Toml);
        assert_eq!(lang_for("package.json"), Lang::Json);
        assert_eq!(lang_for(".github/ci.yml"), Lang::Yaml);
        assert_eq!(lang_for("Makefile"), Lang::Plain);
        assert_eq!(lang_for("logo.png"), Lang::Plain);
        assert_eq!(tokens(Lang::Plain, "fn x()", &mut State::default()), vec![]);
    }

    #[test]
    fn rust_line() {
        let v = spans(
            Lang::Rust,
            "pub fn go<'a>(x: &'a str) -> Vec<u8> { println!(\"{}\", 42); } // 끝",
        );
        assert!(v.contains(&("pub", Tok::Keyword)));
        assert!(v.contains(&("fn", Tok::Keyword)));
        // 제네릭 앞의 소문자 이름은 칠하지 않는다.
        assert!(!v.iter().any(|s| s.0 == "go"));
        assert!(v.contains(&("'a", Tok::Type)));
        assert!(v.contains(&("Vec", Tok::Type)));
        assert!(v.contains(&("println!", Tok::Func)));
        assert!(v.contains(&("\"{}\"", Tok::Str)));
        assert!(v.contains(&("42", Tok::Num)));
        assert_eq!(v.last(), Some(&("// 끝", Tok::Comment)));
        let v = spans(Lang::Rust, "let c = 'x'; let n = '\\n'; #[derive(Debug)]");
        assert!(v.contains(&("'x'", Tok::Str)));
        assert!(v.contains(&("'\\n'", Tok::Str)));
        assert!(v.contains(&("#[derive(Debug)]", Tok::Key)));
        // 이름 안의 숫자는 숫자가 아니다.
        assert!(!spans(Lang::Rust, "x1 = v2").iter().any(|s| s.1 == Tok::Num));
    }

    #[test]
    fn block_comments_carry_over_lines() {
        let mut st = State::default();
        let a = tokens(Lang::Js, "const a = 1; /* 시작", &mut st);
        assert_eq!(a.last().unwrap().1, Tok::Comment);
        let b = tokens(Lang::Js, "가운데 줄", &mut st);
        assert_eq!(b, vec![(0.."가운데 줄".len(), Tok::Comment)]);
        let line = "끝 */ return x;";
        let c = tokens(Lang::Js, line, &mut st);
        assert_eq!(&line[c[0].0.clone()], "끝 */");
        assert!(c
            .iter()
            .any(|s| &line[s.0.clone()] == "return" && s.1 == Tok::Keyword));
        assert_eq!(st, State::default());
    }

    #[test]
    fn js_ts_line() {
        let v = spans(
            Lang::Js,
            "export async function f(a: string) { return `t ${a}` + 'q' }",
        );
        assert!(v.contains(&("export", Tok::Keyword)));
        assert!(v.contains(&("function", Tok::Keyword)));
        assert!(v.contains(&("f", Tok::Func)));
        assert!(v.contains(&("`t ${a}`", Tok::Str)));
        assert!(v.contains(&("'q'", Tok::Str)));
        let v = spans(Lang::Js, "@Component() class A {} // c");
        assert!(v.contains(&("@Component", Tok::Key)));
        // 닫히지 않은 문자열은 줄 끝까지.
        assert_eq!(spans(Lang::Js, "\"abc"), vec![("\"abc", Tok::Str)]);
        assert_eq!(spans(Lang::Js, "'a\\'b'"), vec![("'a\\'b'", Tok::Str)]);
    }

    #[test]
    fn python_triple_quotes_and_comments() {
        let mut st = State::default();
        let l1 = "def f():  # 함수";
        let v = tokens(Lang::Python, l1, &mut st);
        assert_eq!(&l1[v[0].0.clone()], "def");
        assert_eq!(v.last().unwrap().1, Tok::Comment);
        let v = tokens(Lang::Python, "    \"\"\"설명 시작", &mut st);
        assert_eq!(v[0].1, Tok::Str);
        assert_eq!(st.triple, Some(b'"'));
        let l = "    끝\"\"\" + x";
        let v = tokens(Lang::Python, l, &mut st);
        assert_eq!(&l[v[0].0.clone()], "    끝\"\"\"");
        assert_eq!(st.triple, None);
        let v = spans(Lang::Python, "@app.route('/x') None");
        assert!(v.contains(&("@app.route", Tok::Key)));
        assert!(v.contains(&("'/x'", Tok::Str)));
        assert!(v.contains(&("None", Tok::Keyword)));
        assert!(spans(Lang::Python, "s = '''a''' # c").contains(&("'''a'''", Tok::Str)));
    }

    #[test]
    fn go_line() {
        let v = spans(
            Lang::Go,
            "func (s *Srv) Run() error { return fmt.Errorf(`raw`) }",
        );
        assert!(v.contains(&("func", Tok::Keyword)));
        assert!(v.contains(&("Srv", Tok::Type)));
        assert!(v.contains(&("Run", Tok::Func)));
        assert!(v.contains(&("`raw`", Tok::Str)));
        assert!(spans(Lang::Go, "r := 'x'").contains(&("'x'", Tok::Str)));
    }

    #[test]
    fn markdown_line() {
        assert_eq!(
            spans(Lang::Markdown, "## 제목"),
            vec![("## 제목", Tok::Key)]
        );
        assert_eq!(spans(Lang::Markdown, "#해시태그"), vec![]);
        assert_eq!(
            spans(Lang::Markdown, "```rust"),
            vec![("```rust", Tok::Comment)]
        );
        assert_eq!(
            spans(Lang::Markdown, "> 인용"),
            vec![("> 인용", Tok::Comment)]
        );
        let v = spans(
            Lang::Markdown,
            "- [x] `cargo test` 통과 [링크](https://x.y)",
        );
        assert!(v.contains(&("-", Tok::Punct)));
        assert!(v.contains(&("[x]", Tok::Punct)));
        assert!(v.contains(&("`cargo test`", Tok::Str)));
        assert!(v.contains(&("(https://x.y)", Tok::Func)));
        assert!(spans(Lang::Markdown, "12. 항목").contains(&("12.", Tok::Punct)));
    }

    #[test]
    fn toml_json_yaml_lines() {
        assert_eq!(
            spans(Lang::Toml, "[workspace.dependencies]"),
            vec![("[workspace.dependencies]", Tok::Key)]
        );
        let v = spans(
            Lang::Toml,
            "serde = { version = \"1\", features = [\"derive\"] } # 주석",
        );
        assert_eq!(v[0], ("serde", Tok::Key));
        assert!(v.contains(&("\"1\"", Tok::Str)));
        assert_eq!(v.last(), Some(&("# 주석", Tok::Comment)));
        let v = spans(Lang::Toml, "\"quoted.key\" = true");
        assert_eq!(
            v,
            vec![("\"quoted.key\"", Tok::Key), ("true", Tok::Keyword)]
        );
        let v = spans(Lang::Toml, "timeout_sec = 60");
        assert_eq!(v, vec![("timeout_sec", Tok::Key), ("60", Tok::Num)]);

        let v = spans(
            Lang::Json,
            "  \"name\": \"jade\", \"n\": -1.5e3, \"ok\": true, \"x\": null",
        );
        assert_eq!(v[0], ("\"name\"", Tok::Key));
        assert_eq!(v[1], ("\"jade\"", Tok::Str));
        assert!(v.contains(&("-1.5e3", Tok::Num)));
        assert!(v.contains(&("true", Tok::Keyword)));
        assert!(v.contains(&("null", Tok::Keyword)));

        let v = spans(Lang::Yaml, "  - name: build # 빌드");
        assert_eq!(v[0], ("-", Tok::Punct));
        assert_eq!(v[1], ("name", Tok::Key));
        assert_eq!(v.last(), Some(&("# 빌드", Tok::Comment)));
        let v = spans(Lang::Yaml, "on: [push]");
        assert_eq!(v[0], ("on", Tok::Key));
        assert_eq!(spans(Lang::Yaml, "---"), vec![("---", Tok::Punct)]);
        // 값 안의 콜론(URL)은 열쇠가 아니다.
        let v = spans(Lang::Yaml, "url: http://x");
        assert_eq!(v, vec![("url", Tok::Key)]);
        assert_eq!(
            spans(Lang::Yaml, "timeout: 30"),
            vec![("timeout", Tok::Key), ("30", Tok::Num)]
        );
    }

    #[test]
    fn spans_are_ordered_and_on_char_boundaries() {
        let lines = [
            "let s = \"한글 '따옴표\" + '가' + `템플릿` // 주석 끝",
            "'",
            "\"",
            "/*",
            "#[",
            "x = '''",
            "\"\\",
            "가'나",
            "  \"키\": [1, \"값\"]",
            "- 한: '두'",
            "]](",
            "`",
        ];
        for lang in [
            Lang::Rust,
            Lang::Js,
            Lang::Python,
            Lang::Go,
            Lang::Markdown,
            Lang::Toml,
            Lang::Json,
            Lang::Yaml,
        ] {
            for l in lines {
                let mut st = State::default();
                let v = tokens(lang, l, &mut st);
                well_formed(l, &v);
            }
        }
    }
}
