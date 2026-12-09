//! 문자열 자르기. 한글이 든 본문을 바이트로 자르면 패닉하므로 글자 경계를 지킨다.

/// 앞에서 `max` 바이트 이내(글자 경계에서 자른다).
pub fn clip_bytes(s: &str, max: usize) -> &str {
    let mut cut = s.len().min(max);
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    &s[..cut]
}

/// 끝에서 `max` 바이트 이내(글자 경계에서 자른다).
pub fn tail_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut i = s.len() - max;
    while !s.is_char_boundary(i) {
        i += 1;
    }
    &s[i..]
}

/// 앞뒤 공백을 떼고 `n`글자를 넘으면 잘라 `…`을 붙인다.
pub fn ellipsize(s: &str, n: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= n {
        t.to_string()
    } else {
        let mut x: String = t.chars().take(n).collect();
        x.push('…');
        x
    }
}

/// io 오류 종류의 snake_case 이름(`not_found`, `permission_denied`). 화면 글은 클라이언트가 만든다.
pub fn io_kind(e: &std::io::Error) -> String {
    let name = format!("{:?}", e.kind());
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_kinds_are_snake_case() {
        use std::io::{Error, ErrorKind};
        assert_eq!(io_kind(&Error::from(ErrorKind::NotFound)), "not_found");
        assert_eq!(
            io_kind(&Error::from(ErrorKind::PermissionDenied)),
            "permission_denied"
        );
        assert_eq!(io_kind(&Error::other("x")), "other");
    }

    #[test]
    fn clip_and_tail_keep_char_boundaries() {
        let s = "가나다"; // 9바이트
        assert_eq!(clip_bytes(s, 4), "가");
        assert_eq!(clip_bytes(s, 100), s);
        assert_eq!(tail_bytes(s, 4), "다");
        assert_eq!(tail_bytes(s, 100), s);
        assert_eq!(tail_bytes("abc", 2), "bc");
    }

    #[test]
    fn ellipsize_counts_chars() {
        assert_eq!(ellipsize("  가나다  ", 3), "가나다");
        assert_eq!(ellipsize("가나다라", 2), "가나…");
    }
}
