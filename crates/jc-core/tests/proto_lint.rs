//! 등록부 밖으로 이름이 다시 새지 않게 막는 검사.
//!
//! 1. `crates/*/src`에서 등록된 종류·메서드 이름을 큰따옴표 문자열로 다시 쓰면 실패한다.
//!    `jc-core/src/proto`(등록부 자신)와 `#[cfg(test)]`이 붙은 항목(시험 코드)은 보지 않는다.
//!    시험 모듈 뒤의 제품 코드는 본다.
//!    문자열 안에 따옴표로 싼 이름(JSON·TS 틀)도 잡는다.
//! 2. SQL 문자열 안의 작은따옴표 점 이름(`'permission.requested'`)은 등록된 종류여야 한다.
//!    실행 중 SQL은 종류를 매개변수로 넘기므로, 남은 상수 SQL만 이렇게 확인한다.

use jc_core::proto::{kind, method};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// 소스에서 꺼낸 문자열 하나.
#[derive(Debug)]
struct Lit {
    line: usize,
    text: String,
}

/// 러스트 소스에서 문자열 상수를 꺼낸다(주석·문자 상수·수명은 건너뛴다).
/// 보통 문자열은 `\"`만 풀어 둔다(안에 든 따옴표 이름을 보려고). 날 문자열은 그대로 둔다.
fn literals(src: &str) -> Vec<Lit> {
    let b: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    while i < b.len() {
        let c = b[i];
        let prev_ident = i > 0 && ident(b[i - 1]);
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            // 겹친 블록 주석.
            let mut depth = 0;
            while i < b.len() {
                if b[i] == '/' && b.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if b[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
        } else if !prev_ident && (c == 'r' || (c == 'b' && b.get(i + 1) == Some(&'r'))) && {
            let j = if c == 'b' { i + 2 } else { i + 1 };
            let mut k = j;
            while b.get(k) == Some(&'#') {
                k += 1;
            }
            b.get(k) == Some(&'"')
        } {
            // 날 문자열 r"..", r#".."#, br#".."#.
            let mut k = if c == 'b' { i + 2 } else { i + 1 };
            let mut hashes = 0;
            while b[k] == '#' {
                hashes += 1;
                k += 1;
            }
            k += 1;
            let start_line = line;
            let mut text = String::new();
            loop {
                if k >= b.len() {
                    break;
                }
                if b[k] == '"' && (0..hashes).all(|h| b.get(k + 1 + h) == Some(&'#')) {
                    k += 1 + hashes;
                    break;
                }
                if b[k] == '\n' {
                    line += 1;
                }
                text.push(b[k]);
                k += 1;
            }
            out.push(Lit {
                line: start_line,
                text,
            });
            i = k;
        } else if c == '"' || (c == 'b' && !prev_ident && b.get(i + 1) == Some(&'"')) {
            let mut k = if c == 'b' { i + 2 } else { i + 1 };
            let start_line = line;
            let mut text = String::new();
            while k < b.len() && b[k] != '"' {
                if b[k] == '\\' && k + 1 < b.len() {
                    if b[k + 1] == '\n' {
                        line += 1;
                    }
                    if b[k + 1] == '"' {
                        text.push('"');
                    } else {
                        text.push(b[k]);
                        text.push(b[k + 1]);
                    }
                    k += 2;
                    continue;
                }
                if b[k] == '\n' {
                    line += 1;
                }
                text.push(b[k]);
                k += 1;
            }
            out.push(Lit {
                line: start_line,
                text,
            });
            i = k + 1;
        } else if c == '\'' || (c == 'b' && !prev_ident && b.get(i + 1) == Some(&'\'')) {
            // 문자 상수('x', '\n', '\'', b'x')면 건너뛰고, 수명('a)이면 따옴표만 넘긴다.
            let k = if c == 'b' { i + 1 } else { i };
            if b.get(k + 1) == Some(&'\\') {
                let mut m = k + 2;
                while m < b.len() && b[m] != '\'' {
                    m += 1;
                }
                // '\'' 는 닫는 따옴표가 하나 더 있다.
                if m == k + 2 {
                    m += 1;
                }
                i = m + 1;
            } else if b.get(k + 2) == Some(&'\'') {
                i = k + 3;
            } else {
                i = k + 1;
            }
        } else {
            i += 1;
        }
    }
    out
}

/// `i`에서 주석·문자열·문자 상수가 시작하면 그 끝(다음 위치)을 준다. 아니면 `None`.
/// 수명(`'a`)은 따옴표만 넘긴다.
fn skip_lexeme(b: &[char], i: usize) -> Option<usize> {
    let c = b[i];
    let prev_ident = i > 0 && (b[i - 1].is_alphanumeric() || b[i - 1] == '_');
    if c == '/' && b.get(i + 1) == Some(&'/') {
        let mut k = i;
        while k < b.len() && b[k] != '\n' {
            k += 1;
        }
        return Some(k);
    }
    if c == '/' && b.get(i + 1) == Some(&'*') {
        // 겹친 블록 주석.
        let (mut k, mut depth) = (i, 0);
        while k < b.len() {
            if b[k] == '/' && b.get(k + 1) == Some(&'*') {
                depth += 1;
                k += 2;
            } else if b[k] == '*' && b.get(k + 1) == Some(&'/') {
                depth -= 1;
                k += 2;
                if depth == 0 {
                    break;
                }
            } else {
                k += 1;
            }
        }
        return Some(k.min(b.len()));
    }
    if prev_ident {
        return None;
    }
    // 날 문자열 r"..", r#".."#, br#".."#.
    let r = match (c, b.get(i + 1)) {
        ('r', _) => Some(i + 1),
        ('b', Some('r')) => Some(i + 2),
        _ => None,
    };
    if let Some(mut k) = r {
        let mut hashes = 0;
        while b.get(k) == Some(&'#') {
            hashes += 1;
            k += 1;
        }
        if b.get(k) == Some(&'"') {
            k += 1;
            while k < b.len() {
                if b[k] == '"' && (0..hashes).all(|h| b.get(k + 1 + h) == Some(&'#')) {
                    return Some(k + 1 + hashes);
                }
                k += 1;
            }
            return Some(b.len());
        }
    }
    // 보통 문자열 "..", b"..".
    let q = if c == 'b' { i + 1 } else { i };
    if b.get(q) == Some(&'"') {
        let mut k = q + 1;
        while k < b.len() && b[k] != '"' {
            k += if b[k] == '\\' { 2 } else { 1 };
        }
        return Some((k + 1).min(b.len()));
    }
    // 문자 상수('x', '\n', '\'', b'x'). 수명('a)이면 따옴표만 넘긴다.
    if b.get(q) == Some(&'\'') {
        if b.get(q + 1) == Some(&'\\') {
            let mut m = q + 2;
            while m < b.len() && b[m] != '\'' {
                m += 1;
            }
            // '\'' 는 닫는 따옴표가 하나 더 있다.
            if m == q + 2 {
                m += 1;
            }
            return Some((m + 1).min(b.len()));
        }
        if b.get(q + 2) == Some(&'\'') {
            return Some(q + 3);
        }
        return Some(q + 1);
    }
    None
}

/// `i`부터 항목 하나의 끝. 바깥 `;`이나 짝이 맞은 `{..}`에서 끝난다.
/// 문자열·주석 안 괄호는 세지 않는다.
fn item_end(b: &[char], mut i: usize) -> usize {
    let mut depth = 0i32;
    while i < b.len() {
        if let Some(n) = skip_lexeme(b, i) {
            i = n;
            continue;
        }
        match b[i] {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' => depth -= 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            ';' if depth == 0 => return i + 1,
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// `#[cfg(test)]`(또는 `#[cfg(all(test, ..))]`)이 붙은 항목만 공백으로 지운다
/// (줄바꿈은 남겨 줄 번호를 지킨다). 시험 모듈 뒤에 오는 제품 코드는 그대로 본다.
fn strip_tests(src: &str) -> String {
    let mut b: Vec<char> = src.chars().collect();
    let pats: Vec<Vec<char>> = ["#[cfg(test)]", "#[cfg(all(test,"]
        .iter()
        .map(|p| p.chars().collect())
        .collect();
    let mut i = 0;
    while i < b.len() {
        if let Some(n) = skip_lexeme(&b, i) {
            i = n;
            continue;
        }
        if pats.iter().any(|p| b[i..].starts_with(p)) {
            // 속성의 `[..]`부터 센다. 괄호가 닫혀도 끝나지 않고 뒤 항목까지 간다.
            let end = item_end(&b, i + 1);
            for c in &mut b[i..end] {
                if *c != '\n' {
                    *c = ' ';
                }
            }
            i = end;
            continue;
        }
        i += 1;
    }
    b.into_iter().collect()
}

/// SQL로 보이는 문자열인가.
fn is_sql(t: &str) -> bool {
    ["SELECT ", "INSERT ", "UPDATE ", "DELETE ", "WHERE "]
        .iter()
        .any(|k| t.contains(k))
}

/// 작은따옴표로 싼 점 이름(`'a.b'`, `'a.b_c.d'`). JSON 경로(`'$.body'`)는 `$`로 시작해 빠진다.
fn quoted_dotted(t: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (n, part) in t.split('\'').enumerate() {
        // 홀수 조각이 따옴표 안쪽이다.
        if n % 2 == 1 {
            let ok = !part.is_empty()
                && part.contains('.')
                && part.split('.').all(|s| {
                    !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                });
            if ok {
                out.push(part.to_string());
            }
        }
    }
    out
}

fn registered() -> BTreeSet<&'static str> {
    kind::ALL
        .iter()
        .map(|k| k.name)
        .chain(method::names())
        .chain([method::EVENTS_EVENT])
        .collect()
}

/// 한 파일에서 걸린 곳. (줄, 설명).
fn check_source(src: &str, names: &BTreeSet<&str>, kinds: &BTreeSet<&str>) -> Vec<(usize, String)> {
    let mut bad = Vec::new();
    for lit in literals(&strip_tests(src)) {
        if names.contains(lit.text.as_str()) {
            bad.push((lit.line, format!("\"{}\" — 등록부 상수를 쓴다", lit.text)));
            continue;
        }
        for n in names {
            if lit.text.contains(&format!("\"{n}\"")) {
                bad.push((lit.line, format!("문자열 안 \"{n}\" — 상수를 끼워 넣는다")));
            }
        }
    }
    // SQL은 파일 전체(시험 포함)를 본다. 종류 이름이 틀리면 조용히 빈 결과가 나오기 때문이다.
    for lit in literals(src) {
        if !is_sql(&lit.text) {
            continue;
        }
        for k in quoted_dotted(&lit.text) {
            if !kinds.contains(k.as_str()) {
                bad.push((lit.line, format!("SQL '{k}' — 등록된 종류가 아니다")));
            }
        }
    }
    bad
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_registered_name_literals_in_src() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let proto = crates.join("jc-core").join("src").join("proto");
    let names = registered();
    let kinds: BTreeSet<&str> = kind::ALL.iter().map(|k| k.name).collect();
    let mut files = Vec::new();
    for c in std::fs::read_dir(&crates).unwrap().flatten() {
        rs_files(&c.path().join("src"), &mut files);
    }
    files.sort();
    assert!(files.len() > 20, "소스를 찾지 못했다: {}", crates.display());
    let mut bad = Vec::new();
    for f in &files {
        if f.starts_with(&proto) {
            continue;
        }
        let src = std::fs::read_to_string(f).unwrap();
        for (line, why) in check_source(&src, &names, &kinds) {
            let rel = f.strip_prefix(&crates).unwrap_or(f);
            bad.push(format!("crates/{}:{line}: {why}", rel.display()));
        }
    }
    assert!(
        bad.is_empty(),
        "등록된 이름을 따로 적은 곳:\n{}",
        bad.join("\n")
    );
}

/// 검사기 자신: 잡아야 할 것은 잡고, 주석·시험·문자 상수는 넘긴다.
#[test]
fn lint_catches_and_skips() {
    let names = registered();
    let kinds: BTreeSet<&str> = kind::ALL.iter().map(|k| k.name).collect();
    let src = r##"
// 주석 안 "card.get"은 넘긴다.
/* "msg.ask" /* 겹침 */ "msg.ask" */
fn a<'x>(c: char) -> &'x str {
    let _q = '"';
    let _e = '\'';
    let _b = b'"';
    let _ok = "card.gets";
    let bad = "card.get";
    let json = "{\"kind\":\"msg.ask\"}";
    let ts = r#"call("permission.request")"#;
    let sql = "SELECT 1 FROM events WHERE kind = 'msg.asks' AND p = '$.body.x'";
    bad
}
#[cfg(test)]
mod tests {
    const T: &str = "events.append";
    const S: &str = "SELECT x WHERE kind = 'permission.requested'";
    const B: &str = "}}}";
    const C: char = '}';
    // 주석 속 } 도 넘긴다.
    fn f(_: [u8; 2]) -> &'static str { r#"}"# }
}
#[cfg(test)]
use std::fmt;
#[cfg(all(test, unix))]
fn g() -> &'static str { "card.get" }
fn after() -> &'static str {
    "card.get"
}
"##;
    let got = check_source(src, &names, &kinds);
    let lines: Vec<usize> = got.iter().map(|(l, _)| *l).collect();
    assert_eq!(lines, vec![9, 10, 11, 29, 12], "{got:?}");
    assert!(got[4].1.contains("msg.asks"), "{got:?}");
    // 구독 알림 이름도 등록부 이름이다.
    let note = check_source(
        r#"fn n() -> &'static str { "events.event" }"#,
        &names,
        &kinds,
    );
    assert_eq!(note.len(), 1, "{note:?}");
}
