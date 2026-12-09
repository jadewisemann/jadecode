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

#[cfg(test)]
mod tests {
    use super::*;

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
