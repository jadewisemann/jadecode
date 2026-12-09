//! 통합 diff(`git diff`)를 파일·hunk·줄로 나누고, 줄 코멘트를 워커에게 보낼 글로 만든다.
//!
//! 화면 없이 테스트한다. 입력은 `view_model::collect_diff`가 모은 글이다:
//! 레포마다 `## <이름>` 줄, 내용을 못 읽은 새 파일 `?? <경로>` 줄, 그 뒤 `git diff` 출력,
//! 잘렸으면 끝에 `… ` 줄.

use crate::syntax::{self, Lang, Span};

/// 파일이 어떻게 바뀌었나.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileStatus {
    Added,
    Deleted,
    Renamed,
    Copied,
    Modified,
}

impl FileStatus {
    /// 파일 목록의 한 글자 표시.
    pub fn letter(self) -> &'static str {
        match self {
            FileStatus::Added => "A",
            FileStatus::Deleted => "D",
            FileStatus::Renamed => "R",
            FileStatus::Copied => "C",
            FileStatus::Modified => "M",
        }
    }

    /// 상태 알약 글.
    pub fn label(self) -> &'static str {
        match self {
            FileStatus::Added => "새 파일",
            FileStatus::Deleted => "삭제",
            FileStatus::Renamed => "이름 바꿈",
            FileStatus::Copied => "복사",
            FileStatus::Modified => "수정",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Add,
    Del,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    /// 옛 파일 줄 번호(지운 줄·문맥).
    pub old_no: Option<u32>,
    /// 새 파일 줄 번호(더한 줄·문맥).
    pub new_no: Option<u32>,
    /// 앞의 `+`·`-`·공백과 끝의 `\r`을 뺀 글.
    pub text: String,
    /// 이 줄 뒤에 `\ No newline at end of file`가 붙었다.
    pub no_newline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub old_len: u32,
    pub new_start: u32,
    pub new_len: u32,
    /// `@@ … @@` 뒤의 글(함수 이름 따위).
    pub section: String,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    /// 화면에 보일 머리 글.
    pub fn header(&self) -> String {
        let r = |s: u32, l: u32| {
            if l == 1 {
                format!("{s}")
            } else {
                format!("{s},{l}")
            }
        };
        let mut h = format!(
            "@@ -{} +{} @@",
            r(self.old_start, self.old_len),
            r(self.new_start, self.new_len)
        );
        if !self.section.is_empty() {
            h.push(' ');
            h.push_str(&self.section);
        }
        h
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    /// `## <이름>` 레포 이름(없으면 빈 글).
    pub repo: String,
    /// 옛 경로. 새 파일이면 None.
    pub old_path: Option<String>,
    /// 새 경로. 지운 파일이면 None.
    pub new_path: Option<String>,
    pub status: FileStatus,
    pub binary: bool,
    pub old_mode: Option<String>,
    pub new_mode: Option<String>,
    /// 이름 바꿈·복사의 닮은 정도(%).
    pub similarity: Option<u32>,
    /// `?? <경로>`만 있고 내용은 못 읽었다.
    pub untracked: bool,
    pub adds: usize,
    pub dels: usize,
    pub hunks: Vec<Hunk>,
}

impl FileDiff {
    fn new(repo: &str) -> Self {
        Self {
            repo: repo.to_string(),
            old_path: None,
            new_path: None,
            status: FileStatus::Modified,
            binary: false,
            old_mode: None,
            new_mode: None,
            similarity: None,
            untracked: false,
            adds: 0,
            dels: 0,
            hunks: vec![],
        }
    }

    /// 보여 줄 경로(새 경로, 지운 파일이면 옛 경로).
    pub fn path(&self) -> &str {
        self.new_path
            .as_deref()
            .or(self.old_path.as_deref())
            .unwrap_or("")
    }

    /// 모든 hunk의 줄 수.
    pub fn line_count(&self) -> usize {
        self.hunks.iter().map(|h| h.lines.len()).sum()
    }

    /// 내용은 그대로이고 권한만 바뀌었나(또는 함께 바뀌었나).
    pub fn mode_change(&self) -> Option<(&str, &str)> {
        match (&self.old_mode, &self.new_mode) {
            (Some(a), Some(b)) if a != b && self.status == FileStatus::Modified => {
                Some((a.as_str(), b.as_str()))
            }
            _ => None,
        }
    }

    /// 화면 상태(접기 따위)를 붙일 열쇠.
    pub fn key(&self) -> String {
        format!("{}\u{1f}{}", self.repo, self.path())
    }

    /// 생성 파일(잠금 파일 따위)은 기본으로 접는다.
    pub fn generated(&self) -> bool {
        let name = self.path().rsplit('/').next().unwrap_or("");
        matches!(
            name,
            "Cargo.lock"
                | "package-lock.json"
                | "yarn.lock"
                | "pnpm-lock.yaml"
                | "bun.lockb"
                | "go.sum"
                | "poetry.lock"
                | "uv.lock"
                | "Gemfile.lock"
                | "composer.lock"
        ) || name.ends_with(".min.js")
            || name.ends_with(".min.css")
            || name.ends_with(".snap")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    pub files: Vec<FileDiff>,
    /// 잘렸다는 안내(`… 더 있음`).
    pub note: Option<String>,
}

impl Diff {
    /// (파일, 더한 줄, 뺀 줄)
    pub fn stat(&self) -> (usize, usize, usize) {
        (
            self.files.len(),
            self.files.iter().map(|f| f.adds).sum(),
            self.files.iter().map(|f| f.dels).sum(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// 레포가 둘 이상이면 경로 앞에 레포 이름을 붙인다.
    pub fn multi_repo(&self) -> bool {
        let mut it = self.files.iter().map(|f| f.repo.as_str());
        let first = it.next();
        it.any(|r| Some(r) != first)
    }
}

/// 진행 중인 hunk와 남은 줄 수.
struct Open {
    hunk: Hunk,
    old_left: u32,
    new_left: u32,
    old_no: u32,
    new_no: u32,
}

/// 통합 diff 글을 나눈다. 모르는 줄은 버리고, 끝이 잘린 hunk도 읽은 데까지 둔다.
pub fn parse(text: &str) -> Diff {
    let mut out = Diff::default();
    let mut repo = String::new();
    let mut file: Option<FileDiff> = None;
    let mut open: Option<Open> = None;
    // `GIT binary patch` 뒤의 내용 줄은 건너뛴다.
    let mut skip_binary = false;

    fn close_hunk(file: &mut Option<FileDiff>, open: &mut Option<Open>) {
        if let (Some(f), Some(o)) = (file.as_mut(), open.take()) {
            f.hunks.push(o.hunk);
        }
    }
    fn close_file(out: &mut Diff, file: &mut Option<FileDiff>, open: &mut Option<Open>) {
        close_hunk(file, open);
        if let Some(f) = file.take() {
            out.files.push(f);
        }
    }

    // `lines()`는 끝의 `\r`도 뗀다(CRLF 출력과 CRLF 내용 줄 모두).
    for line in text.lines() {
        // hunk 안: 남은 줄 수만큼은 무조건 내용이다(`--- ` 로 시작하는 지운 줄도).
        if let Some(o) = open.as_mut() {
            if o.old_left > 0 || o.new_left > 0 {
                let (kind, body) = match line.as_bytes().first() {
                    Some(b' ') => (Some(LineKind::Context), &line[1..]),
                    Some(b'+') => (Some(LineKind::Add), &line[1..]),
                    Some(b'-') => (Some(LineKind::Del), &line[1..]),
                    // 끝 공백을 지우는 도구를 거치면 빈 문맥 줄이 빈 줄로 온다.
                    None => (Some(LineKind::Context), ""),
                    Some(b'\\') => (None, ""),
                    _ => (None, "\u{0}"),
                };
                match kind {
                    Some(k) => {
                        let (old_no, new_no) = match k {
                            LineKind::Context => {
                                o.old_left = o.old_left.saturating_sub(1);
                                o.new_left = o.new_left.saturating_sub(1);
                                o.old_no += 1;
                                o.new_no += 1;
                                (Some(o.old_no - 1), Some(o.new_no - 1))
                            }
                            LineKind::Add => {
                                o.new_left = o.new_left.saturating_sub(1);
                                o.new_no += 1;
                                (None, Some(o.new_no - 1))
                            }
                            LineKind::Del => {
                                o.old_left = o.old_left.saturating_sub(1);
                                o.old_no += 1;
                                (Some(o.old_no - 1), None)
                            }
                        };
                        if let Some(f) = file.as_mut() {
                            match k {
                                LineKind::Add => f.adds += 1,
                                LineKind::Del => f.dels += 1,
                                LineKind::Context => {}
                            }
                        }
                        o.hunk.lines.push(DiffLine {
                            kind: k,
                            old_no,
                            new_no,
                            text: body.to_string(),
                            no_newline: false,
                        });
                        continue;
                    }
                    None if body.is_empty() => {
                        if let Some(l) = o.hunk.lines.last_mut() {
                            l.no_newline = true;
                        }
                        continue;
                    }
                    // 줄 수가 모자란 채 끝났다(잘린 출력). 머리 줄로 읽는다.
                    None => {}
                }
            } else if line.starts_with('\\') {
                if let Some(l) = o.hunk.lines.last_mut() {
                    l.no_newline = true;
                }
                continue;
            }
            close_hunk(&mut file, &mut open);
        }

        if let Some(rest) = line.strip_prefix("diff --git ") {
            close_file(&mut out, &mut file, &mut open);
            skip_binary = false;
            let mut f = FileDiff::new(&repo);
            if let Some((a, b)) = split_git_paths(rest) {
                f.old_path = Some(a);
                f.new_path = Some(b);
            }
            file = Some(f);
            continue;
        }
        if line.starts_with("diff --cc ") || line.starts_with("diff --combined ") {
            // 병합 diff는 나누지 않는다. 파일만 남긴다.
            close_file(&mut out, &mut file, &mut open);
            skip_binary = true;
            let p = line.split_once(' ').map(|x| x.1).unwrap_or("");
            let p = p.split_once(' ').map(|x| x.1).unwrap_or(p);
            let mut f = FileDiff::new(&repo);
            f.new_path = Some(unquote(p));
            f.old_path = f.new_path.clone();
            file = Some(f);
            continue;
        }
        if let Some(r) = line.strip_prefix("## ") {
            close_file(&mut out, &mut file, &mut open);
            repo = r.trim().to_string();
            continue;
        }
        if let Some(p) = line.strip_prefix("?? ") {
            close_file(&mut out, &mut file, &mut open);
            let mut f = FileDiff::new(&repo);
            f.new_path = Some(unquote(p.trim_end()));
            f.status = FileStatus::Added;
            f.untracked = true;
            out.files.push(f);
            continue;
        }
        if line.starts_with('…') {
            close_file(&mut out, &mut file, &mut open);
            out.note = Some(line.trim_start_matches('…').trim().to_string());
            continue;
        }
        let Some(f) = file.as_mut() else {
            continue;
        };
        if skip_binary {
            continue;
        }
        if let Some(m) = line.strip_prefix("new file mode ") {
            f.status = FileStatus::Added;
            f.new_mode = Some(m.trim().to_string());
            f.old_path = None;
        } else if let Some(m) = line.strip_prefix("deleted file mode ") {
            f.status = FileStatus::Deleted;
            f.old_mode = Some(m.trim().to_string());
            f.new_path = None;
        } else if let Some(m) = line.strip_prefix("old mode ") {
            f.old_mode = Some(m.trim().to_string());
        } else if let Some(m) = line.strip_prefix("new mode ") {
            f.new_mode = Some(m.trim().to_string());
        } else if let Some(s) = line.strip_prefix("similarity index ") {
            f.similarity = s.trim().trim_end_matches('%').parse().ok();
        } else if let Some(p) = line.strip_prefix("rename from ") {
            f.status = FileStatus::Renamed;
            f.old_path = Some(unquote(p));
        } else if let Some(p) = line.strip_prefix("rename to ") {
            f.status = FileStatus::Renamed;
            f.new_path = Some(unquote(p));
        } else if let Some(p) = line.strip_prefix("copy from ") {
            f.status = FileStatus::Copied;
            f.old_path = Some(unquote(p));
        } else if let Some(p) = line.strip_prefix("copy to ") {
            f.status = FileStatus::Copied;
            f.new_path = Some(unquote(p));
        } else if let Some(p) = line.strip_prefix("--- ") {
            match header_path(p) {
                Some(p) => f.old_path = Some(p),
                None => {
                    f.old_path = None;
                    f.status = FileStatus::Added;
                }
            }
        } else if let Some(p) = line.strip_prefix("+++ ") {
            match header_path(p) {
                Some(p) => f.new_path = Some(p),
                None => {
                    f.new_path = None;
                    f.status = FileStatus::Deleted;
                }
            }
        } else if let Some(rest) = line.strip_prefix("Binary files ") {
            f.binary = true;
            let rest = rest.strip_suffix(" differ").unwrap_or(rest);
            if rest.starts_with("/dev/null and ") {
                f.status = FileStatus::Added;
                f.old_path = None;
            } else if rest.ends_with(" and /dev/null") {
                f.status = FileStatus::Deleted;
                f.new_path = None;
            }
        } else if line == "GIT binary patch" {
            f.binary = true;
            skip_binary = true;
        } else if let Some(h) = parse_hunk_header(line) {
            open = Some(Open {
                old_left: h.old_len,
                new_left: h.new_len,
                old_no: h.old_start,
                new_no: h.new_start,
                hunk: h,
            });
        }
    }
    close_file(&mut out, &mut file, &mut open);
    out
}

/// `@@ -a,b +c,d @@ 글` → 빈 줄이 든 hunk. 모양이 다르면 None.
fn parse_hunk_header(line: &str) -> Option<Hunk> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, section) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |s: &str| -> Option<(u32, u32)> {
        match s.split_once(',') {
            Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
            None => Some((s.parse().ok()?, 1)),
        }
    };
    let (old_start, old_len) = range(old)?;
    let (new_start, new_len) = range(new)?;
    Some(Hunk {
        old_start,
        old_len,
        new_start,
        new_len,
        section: section.trim().to_string(),
        lines: vec![],
    })
}

/// `--- a/경로`·`+++ b/경로`의 경로. `/dev/null`이면 None.
fn header_path(p: &str) -> Option<String> {
    // 공백이 든 경로 뒤에는 탭이 붙는다(GNU patch 호환). 탭 뒤(시각 따위)는 버린다.
    let p = p.split('\t').next().unwrap_or(p).trim_end();
    if p == "/dev/null" {
        return None;
    }
    Some(strip_prefix(&unquote(p)))
}

/// `a/`·`b/` 같은 한 글자 앞머리를 뗀다(`diff.mnemonicPrefix`의 `c/`·`w/`·`i/`·`o/` 포함).
fn strip_prefix(p: &str) -> String {
    let b = p.as_bytes();
    if b.len() > 2 && b[1] == b'/' && b"abciow12".contains(&b[0]) {
        p[2..].to_string()
    } else {
        p.to_string()
    }
}

/// `diff --git a/x b/y`의 두 경로. 따옴표 경로와 공백이 든 경로를 견딘다.
fn split_git_paths(rest: &str) -> Option<(String, String)> {
    if rest.starts_with('"') {
        let (a, tail) = take_quoted(rest)?;
        let tail = tail.trim_start();
        let b = if tail.starts_with('"') {
            take_quoted(tail)?.0
        } else {
            tail.to_string()
        };
        return Some((strip_prefix(&a), strip_prefix(&b)));
    }
    if let Some(i) = rest.find(" \"") {
        let (b, _) = take_quoted(&rest[i + 1..])?;
        return Some((strip_prefix(&rest[..i]), strip_prefix(&b)));
    }
    // 같은 경로가 두 번 오는 흔한 꼴: 가운데에서 나눈다.
    let bytes = rest.as_bytes();
    if bytes.len() % 2 == 1 {
        let mid = bytes.len() / 2;
        if bytes[mid] == b' ' && rest.is_char_boundary(mid) {
            let (a, b) = (&rest[..mid], &rest[mid + 1..]);
            if a.get(2..) == b.get(2..) {
                return Some((strip_prefix(a), strip_prefix(b)));
            }
        }
    }
    // 이름 바꿈: 뒤의 `rename from/to`·`---/+++`가 고친다.
    let i = rest.find(" b/").or_else(|| rest.find(' '))?;
    Some((strip_prefix(&rest[..i]), strip_prefix(&rest[i + 1..])))
}

/// `"…"` 하나를 읽어 (풀어 낸 글, 나머지)를 돌려준다.
fn take_quoted(s: &str) -> Option<(String, &str)> {
    let body = s.strip_prefix('"')?;
    let mut end = None;
    let mut esc = false;
    for (i, c) in body.char_indices() {
        if esc {
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == '"' {
            end = Some(i);
            break;
        }
    }
    let end = end?;
    Some((c_unescape(&body[..end]), &body[end + 1..]))
}

/// git이 감싼 경로(`"a/\355\225\234.txt"`)를 푼다. 따옴표가 없으면 그대로.
pub fn unquote(p: &str) -> String {
    let p = p.trim_end_matches(['\r', '\n']);
    if p.len() >= 2 && p.starts_with('"') && p.ends_with('"') {
        c_unescape(&p[1..p.len() - 1])
    } else {
        p.to_string()
    }
}

/// C 문자열 이스케이프(8진수 바이트 포함)를 UTF-8로 푼다.
fn c_unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 == b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let c = b[i + 1];
        i += 2;
        match c {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'0'..=b'7' => {
                let mut v = (c - b'0') as u32;
                let mut n = 1;
                while n < 3 && i < b.len() && (b'0'..=b'7').contains(&b[i]) {
                    v = v * 8 + (b[i] - b'0') as u32;
                    i += 1;
                    n += 1;
                }
                out.push(v as u8);
            }
            other => out.push(other),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------- 화면에 그릴 양 ----------

/// 이보다 긴 파일은 기본으로 접는다.
pub const FOLD_FILE_LINES: usize = 400;
/// 처음 펼쳐 그릴 줄 수의 합. 넘으면 뒤 파일은 접어 둔다.
pub const RENDER_BUDGET: usize = 2000;
/// 한 줄에서 그릴 최대 글자 수(압축된 파일 대비).
pub const MAX_LINE_CHARS: usize = 600;

/// 파일마다 기본으로 접을지. 큰 파일·생성 파일·예산을 넘긴 뒤의 파일을 접는다.
pub fn folded_by_default(files: &[FileDiff]) -> Vec<bool> {
    let mut used = 0usize;
    files
        .iter()
        .map(|f| {
            let n = f.line_count();
            if n == 0 {
                return false;
            }
            if n > FOLD_FILE_LINES || f.generated() || used + n > RENDER_BUDGET {
                return true;
            }
            used += n;
            false
        })
        .collect()
}

/// 너무 긴 줄을 자른다. 잘랐으면 끝에 `…`.
pub fn clip_line(s: &str, max_chars: usize) -> std::borrow::Cow<'_, str> {
    match s.char_indices().nth(max_chars) {
        Some((i, _)) => format!("{}…", &s[..i]).into(),
        None => s.into(),
    }
}

/// 화면에 그릴 줄 글: 너무 긴 줄은 자르고 탭은 공백 네 칸으로 편다.
pub fn display_line(s: &str) -> String {
    clip_line(s, MAX_LINE_CHARS).replace('\t', "    ")
}

/// 파일 목록을 diff 옆에 둘 최소 패널 너비. 좁으면 위에 쌓는다.
pub const FILE_LIST_BESIDE_MIN: f32 = 700.;

/// 변경사항 탭을 열면 카드 패널을 넓힌다. 보드 칸 너비 → 패널 너비.
pub fn review_panel_width(avail: f32) -> f32 {
    (avail * 0.64).clamp(440., 940.).min(avail.max(0.))
}

/// 경로를 (폴더 앞부분 `src/ui/`, 파일 이름)으로 나눈다. 목록에서 폴더를 흐리게 그린다.
pub fn split_dir(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(i) => (&path[..=i], &path[i + 1..]),
        None => ("", path),
    }
}

/// 파일의 hunk → 줄마다 강조 구간. 옛 쪽(지운 줄)과 새 쪽(더한 줄)의 상태를 따로 잇는다.
pub fn highlight(file: &FileDiff) -> Vec<Vec<Vec<Span>>> {
    let lang = syntax::lang_for(file.path());
    if lang == Lang::Plain {
        return file
            .hunks
            .iter()
            .map(|h| vec![vec![]; h.lines.len()])
            .collect();
    }
    file.hunks
        .iter()
        .map(|h| {
            let mut old = syntax::State::default();
            let mut new = syntax::State::default();
            h.lines
                .iter()
                .map(|l| {
                    let t = display_line(&l.text);
                    match l.kind {
                        LineKind::Context => {
                            let s = syntax::tokens(lang, &t, &mut new);
                            old = new;
                            s
                        }
                        LineKind::Add => syntax::tokens(lang, &t, &mut new),
                        LineKind::Del => syntax::tokens(lang, &t, &mut old),
                    }
                })
                .collect()
        })
        .collect()
}

// ---------- 줄 코멘트 ----------

/// 코멘트가 가리키는 줄. 더한 줄·문맥은 새 파일 번호, 지운 줄은 옛 파일 번호다.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LineRef {
    /// 워커가 읽을 경로(레포가 여럿이면 `레포/경로`).
    pub path: String,
    pub line: u32,
    /// 지운 줄(옛 파일 번호)인가.
    pub old: bool,
}

/// 보내기 전 코멘트 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub at: LineRef,
    pub text: String,
}

/// 줄의 코멘트 자리. 레포가 여럿이면 경로 앞에 레포 이름을 붙인다.
pub fn line_ref(file: &FileDiff, line: &DiffLine, multi_repo: bool) -> Option<LineRef> {
    let (path, no, old) = match (line.new_no, line.old_no) {
        (Some(n), _) => (file.new_path.as_deref()?, n, false),
        (None, Some(n)) => (file.old_path.as_deref()?, n, true),
        (None, None) => return None,
    };
    let path = if multi_repo && !file.repo.is_empty() {
        format!("{}/{path}", file.repo)
    } else {
        path.to_string()
    };
    Some(LineRef {
        path,
        line: no,
        old,
    })
}

/// 코멘트를 더한다. 빈 글은 버린다. 더했으면 true.
pub fn add_draft(drafts: &mut Vec<Draft>, at: LineRef, text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    drafts.push(Draft {
        at,
        text: text.to_string(),
    });
    true
}

/// `경로:줄` 표시(지운 줄은 표시를 붙인다).
pub fn ref_label(at: &LineRef) -> String {
    if at.old {
        format!("{}:{} (지운 줄)", at.path, at.line)
    } else {
        format!("{}:{}", at.path, at.line)
    }
}

/// 코멘트를 워커에게 보낼 글 하나로 만든다. 경로·줄 순으로 늘어놓는다.
/// 한 줄에 `src/login.ts:42 — 코멘트`, 여러 줄 코멘트는 뒷줄을 들여 쓴다.
pub fn format_review(drafts: &[Draft]) -> String {
    if drafts.is_empty() {
        return String::new();
    }
    let mut v: Vec<&Draft> = drafts.iter().collect();
    v.sort_by(|a, b| {
        (a.at.path.as_str(), a.at.line, a.at.old).cmp(&(b.at.path.as_str(), b.at.line, b.at.old))
    });
    let mut out = format!(
        "변경사항에 코멘트 {}개를 남겼습니다. 반영해 주세요.\n",
        v.len()
    );
    for d in v {
        out.push('\n');
        let mut lines = d.text.lines();
        out.push_str(&format!(
            "{} — {}",
            ref_label(&d.at),
            lines.next().unwrap_or("")
        ));
        for l in lines {
            out.push_str("\n  ");
            out.push_str(l);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASIC: &str = "## demo-app
diff --git a/src/login.ts b/src/login.ts
index 37ace97..bccf556 100644
--- a/src/login.ts
+++ b/src/login.ts
@@ -1,3 +1,5 @@ export function canSubmit
 export function canSubmit(form: HTMLFormElement) {
+  // Safari
+  form.reportValidity();
   return form.checkValidity();
 }
";

    #[test]
    fn parses_files_hunks_and_line_numbers() {
        let d = parse(BASIC);
        assert_eq!(d.stat(), (1, 2, 0));
        let f = &d.files[0];
        assert_eq!(f.repo, "demo-app");
        assert_eq!(f.path(), "src/login.ts");
        assert_eq!(f.old_path.as_deref(), Some("src/login.ts"));
        assert_eq!(f.status, FileStatus::Modified);
        let h = &f.hunks[0];
        assert_eq!(
            (h.old_start, h.old_len, h.new_start, h.new_len),
            (1, 3, 1, 5)
        );
        assert_eq!(h.section, "export function canSubmit");
        assert_eq!(h.header(), "@@ -1,3 +1,5 @@ export function canSubmit");
        let nums: Vec<_> = h
            .lines
            .iter()
            .map(|l| (l.kind, l.old_no, l.new_no))
            .collect();
        assert_eq!(
            nums,
            vec![
                (LineKind::Context, Some(1), Some(1)),
                (LineKind::Add, None, Some(2)),
                (LineKind::Add, None, Some(3)),
                (LineKind::Context, Some(2), Some(4)),
                (LineKind::Context, Some(3), Some(5)),
            ]
        );
        assert_eq!(h.lines[1].text, "  // Safari");
        assert!(!d.multi_repo());
    }

    #[test]
    fn empty_and_garbage_inputs() {
        assert!(parse("").is_empty());
        assert!(parse("\n\n").is_empty());
        assert!(parse("hello\nworld\n").is_empty());
        assert_eq!(parse("").stat(), (0, 0, 0));
    }

    #[test]
    fn deletion_lines_that_look_like_headers_stay_content() {
        let t = "diff --git a/x.md b/x.md
--- a/x.md
+++ b/x.md
@@ -1,3 +1,1 @@
--- old rule
-++ odd
 keep
";
        let d = parse(t);
        let f = &d.files[0];
        assert_eq!((f.adds, f.dels), (0, 2));
        assert_eq!(f.hunks[0].lines[0].text, "-- old rule");
        assert_eq!(f.hunks[0].lines[1].text, "++ odd");
        assert_eq!(f.hunks[0].lines[2].new_no, Some(1));
    }

    #[test]
    fn no_newline_marker_attaches_to_previous_line() {
        let t = "diff --git a/a b/a
--- a/a
+++ b/a
@@ -1 +1 @@
-one
\\ No newline at end of file
+one
\\ No newline at end of file
";
        let f = &parse(t).files[0];
        let l = &f.hunks[0].lines;
        assert_eq!(l.len(), 2);
        assert!(l[0].no_newline && l[1].no_newline);
        assert_eq!((f.adds, f.dels), (1, 1));
    }

    #[test]
    fn new_deleted_and_mode_changes() {
        let t = "diff --git a/new.rs b/new.rs
new file mode 100644
index 0000000..e69de29
--- /dev/null
+++ b/new.rs
@@ -0,0 +1,2 @@
+fn a() {}
+fn b() {}
diff --git a/gone.py b/gone.py
deleted file mode 100644
index 1111111..0000000
--- a/gone.py
+++ /dev/null
@@ -1 +0,0 @@
-print(1)
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
diff --git a/empty.txt b/empty.txt
new file mode 100644
index 0000000..e69de29
";
        let d = parse(t);
        assert_eq!(d.files.len(), 4);
        let (a, del, m, e) = (&d.files[0], &d.files[1], &d.files[2], &d.files[3]);
        assert_eq!(a.status, FileStatus::Added);
        assert_eq!(a.old_path, None);
        assert_eq!(a.hunks[0].lines[1].new_no, Some(2));
        assert_eq!(del.status, FileStatus::Deleted);
        assert_eq!(del.path(), "gone.py");
        assert_eq!(del.new_path, None);
        assert_eq!(del.hunks[0].lines[0].old_no, Some(1));
        assert_eq!(m.status, FileStatus::Modified);
        assert_eq!(m.mode_change(), Some(("100644", "100755")));
        assert!(m.hunks.is_empty());
        assert_eq!(e.status, FileStatus::Added);
        assert_eq!(e.path(), "empty.txt");
        assert_eq!(a.mode_change(), None);
    }

    #[test]
    fn renames_with_and_without_content() {
        let t = "diff --git a/old name.ts b/new name.ts
similarity index 90%
rename from old name.ts
rename to new name.ts
index 1..2 100644
--- a/old name.ts\t
+++ b/new name.ts\t
@@ -1 +1 @@
-a
+b
diff --git a/src/x.rs b/lib/x.rs
similarity index 100%
rename from src/x.rs
rename to lib/x.rs
";
        let d = parse(t);
        let r = &d.files[0];
        assert_eq!(r.status, FileStatus::Renamed);
        assert_eq!(r.old_path.as_deref(), Some("old name.ts"));
        assert_eq!(r.new_path.as_deref(), Some("new name.ts"));
        assert_eq!(r.similarity, Some(90));
        let p = &d.files[1];
        assert_eq!(p.status, FileStatus::Renamed);
        assert_eq!(p.old_path.as_deref(), Some("src/x.rs"));
        assert_eq!(p.path(), "lib/x.rs");
        assert!(p.hunks.is_empty());
    }

    #[test]
    fn binary_files_and_binary_patches() {
        let t = "diff --git a/logo.png b/logo.png
index 1..2 100644
Binary files a/logo.png and b/logo.png differ
diff --git a/icon.png b/icon.png
new file mode 100644
index 0000000..3
Binary files /dev/null and b/icon.png differ
diff --git a/bin.dat b/bin.dat
index 1..2 100644
GIT binary patch
literal 12
TcmZ?wbaHSqG;n0#VF3XE0RRF9

literal 0
HcmV?d00001

diff --git a/after.txt b/after.txt
--- a/after.txt
+++ b/after.txt
@@ -1 +1 @@
-x
+y
";
        let d = parse(t);
        assert_eq!(d.files.len(), 4);
        assert!(d.files[0].binary);
        assert_eq!(d.files[0].status, FileStatus::Modified);
        assert!(d.files[1].binary);
        assert_eq!(d.files[1].status, FileStatus::Added);
        assert!(d.files[2].binary);
        assert!(d.files[2].hunks.is_empty());
        assert_eq!(d.files[3].path(), "after.txt");
        assert_eq!((d.files[3].adds, d.files[3].dels), (1, 1));
    }

    #[test]
    fn crlf_is_stripped_everywhere() {
        let t = BASIC.replace('\n', "\r\n");
        let d = parse(&t);
        assert_eq!(d.stat(), (1, 2, 0));
        let f = &d.files[0];
        assert_eq!(f.path(), "src/login.ts");
        assert_eq!(f.hunks[0].lines[1].text, "  // Safari");
        assert!(f.hunks[0].lines.iter().all(|l| !l.text.ends_with('\r')));
        // 내용 줄이 CRLF인 파일(LF 출력 안의 \r\n)
        let t = "diff --git a/w.txt b/w.txt\n--- a/w.txt\n+++ b/w.txt\n@@ -1 +1 @@\n-a\r\n+b\r\n";
        let f = &parse(t).files[0];
        assert_eq!(f.hunks[0].lines[1].text, "b");
    }

    #[test]
    fn quoted_and_mnemonic_paths() {
        let t = "diff --git \"a/\\355\\225\\234.txt\" \"b/\\355\\225\\234.txt\"
--- \"a/\\355\\225\\234.txt\"
+++ \"b/\\355\\225\\234.txt\"
@@ -1 +1 @@
-a
+b
diff --git c/x.rs w/x.rs
--- c/x.rs
+++ w/x.rs
@@ -1 +1 @@
-a
+b
diff --git a/tab\\there b/tab\\there
";
        let d = parse(t);
        assert_eq!(d.files[0].path(), "한.txt");
        assert_eq!(d.files[1].path(), "x.rs");
        assert_eq!(unquote("\"a\\tb\""), "a\tb");
        assert_eq!(unquote("plain"), "plain");
        assert_eq!(
            split_git_paths("a/x y.rs b/x y.rs"),
            Some(("x y.rs".into(), "x y.rs".into()))
        );
        assert_eq!(
            split_git_paths("a/p q \"b/\\352\\260\\200\""),
            Some(("p q".into(), "가".into()))
        );
    }

    #[test]
    fn repos_untracked_and_truncation_note() {
        let t = "## api
?? notes/todo.md
diff --git a/a.go b/a.go
--- a/a.go
+++ b/a.go
@@ -1,2 +1,2 @@
-x
+y
 z
## web
?? \"\\352\\260\\200.md\"
… 120줄 더 있음 (터미널에서 git diff로 보세요)
";
        let d = parse(t);
        assert_eq!(d.files.len(), 3);
        assert!(d.files[0].untracked);
        assert_eq!(d.files[0].status, FileStatus::Added);
        assert_eq!(d.files[0].repo, "api");
        assert_eq!(d.files[1].repo, "api");
        assert_eq!(d.files[2].repo, "web");
        assert_eq!(d.files[2].path(), "가.md");
        assert!(d.multi_repo());
        assert_eq!(
            d.note.as_deref(),
            Some("120줄 더 있음 (터미널에서 git diff로 보세요)")
        );
    }

    #[test]
    fn truncated_hunk_keeps_what_was_read() {
        let t = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,10 +1,10 @@\n ctx\n-x\n… 더 있음 (터미널에서 git diff로 보세요)\n";
        let d = parse(t);
        assert_eq!(d.files[0].hunks[0].lines.len(), 2);
        assert!(d.note.is_some());
    }

    #[test]
    fn blank_context_line_from_whitespace_stripping_tools() {
        let t = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,3 +1,3 @@\n a\n\n-b\n+c\n";
        let f = &parse(t).files[0];
        let l = &f.hunks[0].lines;
        assert_eq!(l.len(), 4);
        assert_eq!(l[1].kind, LineKind::Context);
        assert_eq!((l[1].old_no, l[1].new_no), (Some(2), Some(2)));
        assert_eq!(l[3].new_no, Some(3));
    }

    #[test]
    fn several_hunks_and_bad_headers() {
        let t = "diff --git a/a b/a
--- a/a
+++ b/a
@@ -1,2 +1,2 @@
-a
+A
 b
@@ nonsense @@
@@ -10 +10,2 @@ fn x()
 j
+k
";
        let f = &parse(t).files[0];
        assert_eq!(f.hunks.len(), 2);
        assert_eq!(f.hunks[1].old_len, 1);
        assert_eq!(f.hunks[1].lines[1].new_no, Some(11));
        assert_eq!(f.hunks[1].header(), "@@ -10 +10,2 @@ fn x()");
    }

    #[test]
    fn very_large_diff_parses_and_folds() {
        let mut t = String::from("diff --git a/big.rs b/big.rs\n--- a/big.rs\n+++ b/big.rs\n");
        t.push_str("@@ -0,0 +1,50000 @@\n");
        for i in 0..50_000 {
            t.push_str(&format!("+let x{i} = {i};\n"));
        }
        t.push_str("diff --git a/small.rs b/small.rs\n--- a/small.rs\n+++ b/small.rs\n@@ -1 +1 @@\n-a\n+b\n");
        let d = parse(&t);
        assert_eq!(d.files[0].adds, 50_000);
        assert_eq!(d.files[0].line_count(), 50_000);
        assert_eq!(folded_by_default(&d.files), vec![true, false]);
    }

    #[test]
    fn any_cut_of_a_diff_parses_without_panic() {
        let full = format!(
            "{BASIC}diff --git \"a/\\355\\225\\234\" \"b/\\355\\225\\234\"\nrename from x\n\
             Binary files a/x and b/y differ\n@@ -1,2 +1 @@\n-한글\r\n\\ No newline\n?? \"q\n… 끝\n"
        );
        for (i, _) in full.char_indices() {
            let d = parse(&full[..i]);
            for f in &d.files {
                let _ = (f.path(), f.line_count(), f.key(), highlight(f));
            }
        }
    }

    fn file_with_lines(path: &str, n: usize) -> FileDiff {
        let mut f = FileDiff::new("");
        f.new_path = Some(path.into());
        f.hunks.push(Hunk {
            old_start: 1,
            old_len: 0,
            new_start: 1,
            new_len: n as u32,
            section: String::new(),
            lines: (0..n)
                .map(|i| DiffLine {
                    kind: LineKind::Add,
                    old_no: None,
                    new_no: Some(i as u32 + 1),
                    text: String::new(),
                    no_newline: false,
                })
                .collect(),
        });
        f
    }

    #[test]
    fn folding_respects_size_generated_and_budget() {
        let files = vec![
            file_with_lines("a.rs", 10),
            file_with_lines("Cargo.lock", 10),
            file_with_lines("b.rs", FOLD_FILE_LINES + 1),
            file_with_lines("c.rs", 0),
        ];
        assert_eq!(folded_by_default(&files), vec![false, true, true, false]);
        let many: Vec<_> = (0..8)
            .map(|i| file_with_lines(&format!("{i}.rs"), 300))
            .collect();
        let f = folded_by_default(&many);
        // 300줄씩 6개(1,800줄)까지는 펼치고 그 뒤는 접는다.
        assert_eq!(f.iter().filter(|x| !**x).count(), RENDER_BUDGET / 300);
        assert!(f[7]);
    }

    #[test]
    fn clip_and_split_dir() {
        assert_eq!(clip_line("abc", 5), "abc");
        assert_eq!(clip_line("가나다라", 2), "가나…");
        assert_eq!(split_dir("src/ui/a.rs"), ("src/ui/", "a.rs"));
        assert_eq!(split_dir("a.rs"), ("", "a.rs"));
        assert_eq!(display_line("\tx"), "    x");
        assert_eq!(
            display_line(&"y".repeat(MAX_LINE_CHARS + 5))
                .chars()
                .count(),
            MAX_LINE_CHARS + 1
        );
    }

    #[test]
    fn panel_widens_for_review() {
        // 1440 창에서 사이드바(232)를 뺀 보드 칸
        let w = review_panel_width(1208.);
        assert!(w > FILE_LIST_BESIDE_MIN && w < 1208. - 300., "{w}");
        assert_eq!(review_panel_width(3000.), 940.);
        // 좁은 창에서는 기본 패널 너비, 그보다 좁으면 칸 전체
        assert_eq!(review_panel_width(600.), 440.);
        assert_eq!(review_panel_width(400.), 400.);
        assert!(review_panel_width(792.) < FILE_LIST_BESIDE_MIN);
    }

    #[test]
    fn highlight_follows_hunk_shape() {
        let d = parse(BASIC);
        let h = highlight(&d.files[0]);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].len(), 5);
        // `export function` 줄에는 키워드가, 주석 줄에는 주석 구간이 있다.
        assert!(h[0][0].iter().any(|s| s.1 == syntax::Tok::Keyword));
        assert!(h[0][1].iter().any(|s| s.1 == syntax::Tok::Comment));
        let plain =
            parse("diff --git a/x.bin b/x.bin\n--- a/x.bin\n+++ b/x.bin\n@@ -1 +1 @@\n-a\n+b\n");
        assert!(highlight(&plain.files[0])[0].iter().all(|s| s.is_empty()));
    }

    #[test]
    fn line_refs_pick_the_right_side() {
        let t = "## api
diff --git a/old.ts b/src/login.ts
rename from old.ts
rename to src/login.ts
--- a/old.ts
+++ b/src/login.ts
@@ -40,2 +40,2 @@
-gone
+came
 same
";
        let d = parse(t);
        let f = &d.files[0];
        let l = &f.hunks[0].lines;
        let del = line_ref(f, &l[0], false).unwrap();
        assert_eq!(
            del,
            LineRef {
                path: "old.ts".into(),
                line: 40,
                old: true
            }
        );
        let add = line_ref(f, &l[1], false).unwrap();
        assert_eq!(
            (add.path.as_str(), add.line, add.old),
            ("src/login.ts", 40, false)
        );
        let ctx = line_ref(f, &l[2], true).unwrap();
        assert_eq!((ctx.path.as_str(), ctx.line), ("api/src/login.ts", 41));
    }

    #[test]
    fn review_message_format() {
        let mut v = vec![];
        let at = |p: &str, n: u32, old: bool| LineRef {
            path: p.into(),
            line: n,
            old,
        };
        assert!(!add_draft(&mut v, at("a.ts", 1, false), "   "));
        assert!(add_draft(
            &mut v,
            at("src/login.ts", 42, false),
            "  여기서 null 검사  "
        ));
        assert!(add_draft(
            &mut v,
            at("src/api.ts", 7, true),
            "왜 지웠나요?\n테스트도 같이"
        ));
        assert!(add_draft(
            &mut v,
            at("src/login.ts", 3, false),
            "이름이 모호합니다"
        ));
        assert_eq!(v.len(), 3);
        assert_eq!(
            format_review(&v),
            "변경사항에 코멘트 3개를 남겼습니다. 반영해 주세요.\n\
             \nsrc/api.ts:7 (지운 줄) — 왜 지웠나요?\n  테스트도 같이\
             \nsrc/login.ts:3 — 이름이 모호합니다\
             \nsrc/login.ts:42 — 여기서 null 검사"
        );
        assert_eq!(format_review(&[]), "");
        assert_eq!(ref_label(&at("x.rs", 9, false)), "x.rs:9");
    }
}
