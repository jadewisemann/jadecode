//! 연결한 쪽이 사람인지 에이전트인지 가린다(기준 C2).
//!
//! 사람만 하는 일(권한 승인, 카드 단계 승인, 수집함 답장, 커넥터 설정)은 에이전트가 하면 안 된다.
//! 오케스트레이터 정책은 `Bash(jadecode:*)`를 허용하므로, 정책만 믿으면 오케스트레이터가
//! `jadecode permission allow <seq>`로 자기나 워커의 권한 요청을 스스로 승인할 수 있다.
//! 그래서 서버가 연결마다 상대 프로세스를 본다.
//!
//! - 유닉스 소켓: 상대 pid(`SO_PEERCRED`·`LOCAL_PEERPID`)를 읽는다. 서버 자신(앱이 서버를 품은 경우)이거나
//!   서버 프로세스의 자손이 아니면 사람, 자손이면 에이전트다. 에이전트는 서버가 띄운 프로세스
//!   (claude → 셸 → jadecode CLI·jadecode-mcp)이므로 모두 서버의 자손이다.
//! - TCP: 토큰을 낸 연결이므로 사람으로 본다.
//!
//! 한계(정직하게 적는다): 이 장치는 지시를 따르는 에이전트가 자기 요청을 승인하는 것을 막는다.
//! 일부러 서버의 프로세스 트리에서 빠져나가는 프로세스(이중 fork 뒤 부모가 끝나 init에 입양되는 것,
//! launchd·systemd에 일을 맡기는 것, TCP 토큰을 읽어 붙는 것)는 막지 못한다. 그런 적대적 프로세스는 범위 밖이다.
//! 분류는 사람·에이전트를 가려야 할 때 처음 한 번 하고 연결 동안 기억한다: 사람만 하는 메서드,
//! 서버 등급 종류·자동 보고(`auto: true`)를 넣는 `events.append`·`card.append_event`,
//! `from`이 없거나 `"human"`인 `instance.send`, `connector`·`raw_id`가 있는 `intake.add`.
//! 에이전트·자유 등급 종류를 넣는 append는 분류하지 않는다.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// 사람만 부를 수 있는 메서드인가(메서드 표의 `human_only`).
pub fn is_human_only(method: &str) -> bool {
    jc_core::proto::method::spec(method).is_some_and(|s| s.human_only)
}

/// 부모를 거슬러 올라가는 깊이 상한.
pub const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    Human,
    Agent,
}

/// 연결 하나의 상대.
#[derive(Debug)]
pub struct Peer {
    /// 유닉스 소켓 상대 pid. TCP면 `None`이고 `tcp`가 참이다.
    pub pid: Option<i32>,
    pub tcp: bool,
    kind: OnceLock<Caller>,
}

impl Peer {
    pub fn unix(pid: Option<i32>) -> Self {
        Self {
            pid,
            tcp: false,
            kind: OnceLock::new(),
        }
    }

    pub fn tcp() -> Self {
        Self {
            pid: None,
            tcp: true,
            kind: OnceLock::new(),
        }
    }

    /// 분류를 미리 정한다(시험용 `ServerConfig::peer_override`).
    pub fn force(&self, k: Caller) {
        let _ = self.kind.set(k);
    }

    /// 처음 물을 때 분류하고 기억한다. 프로세스 표를 읽으므로 블로킹 풀에서 돈다.
    pub async fn kind(&self) -> Caller {
        if let Some(k) = self.kind.get() {
            return *k;
        }
        let k = if self.tcp {
            Caller::Human
        } else {
            let pid = self.pid;
            let server = std::process::id();
            tokio::task::spawn_blocking(move || classify(pid, server))
                .await
                .unwrap_or(Caller::Agent)
        };
        *self.kind.get_or_init(|| k)
    }

    /// 상대 pid와 그 조상 pid들(가까운 쪽부터). TCP나 pid를 모르면 비었다.
    /// 프로세스 표를 읽으므로 블로킹이다. `msg.post`가 말한 인스턴스를 찾을 때 쓴다.
    pub fn ancestor_pids(&self) -> Vec<u32> {
        match self.pid.filter(|p| *p > 0) {
            Some(pid) => ancestors(pid as u32, parent_pid),
            None => Vec::new(),
        }
    }
}

/// `pid`부터 부모를 거슬러 올라간 pid 목록(`pid` 자신 포함). init(1)·0, 고리, 깊이 상한에서 멈춘다.
pub fn ancestors(pid: u32, mut parent_of: impl FnMut(u32) -> Option<u32>) -> Vec<u32> {
    let mut out = vec![pid];
    let mut cur = pid;
    for _ in 0..MAX_DEPTH {
        match parent_of(cur) {
            Some(parent) if parent > 1 && parent != cur => {
                out.push(parent);
                cur = parent;
            }
            _ => break,
        }
    }
    out
}

/// pid를 모를 때(드문 플랫폼) 한 번만 기록한다.
static WARNED_NO_PID: AtomicBool = AtomicBool::new(false);

/// 유닉스 소켓 상대를 분류한다.
/// - pid를 모르면 사람으로 본다(한 번 기록을 남긴다). 리눅스와 macOS에서는 늘 있다.
/// - 서버 자신이면 사람(앱 안에 묻힌 서버에 앱이 붙은 경우).
/// - 서버의 자손이면 에이전트, 아니면 사람. 깊이 상한을 넘으면 에이전트로 본다(닫힌 쪽으로).
pub fn classify(pid: Option<i32>, server: u32) -> Caller {
    let Some(pid) = pid.filter(|p| *p > 0) else {
        if !WARNED_NO_PID.swap(true, Ordering::Relaxed) {
            eprintln!("caller: peer pid unavailable; treating unix-socket callers as human");
        }
        return Caller::Human;
    };
    let pid = pid as u32;
    if pid == server {
        return Caller::Human;
    }
    match is_descendant(pid, server, parent_pid) {
        Some(false) => Caller::Human,
        Some(true) | None => Caller::Agent,
    }
}

/// `pid`가 `ancestor`의 자손인가. 부모를 `parent_of`로 거슬러 올라간다.
/// `Some(참·거짓)`, 깊이 상한을 넘으면 `None`. 부모를 읽지 못하면(이미 끝난 프로세스) 거기서 멈추고 거짓이다.
pub fn is_descendant(
    pid: u32,
    ancestor: u32,
    mut parent_of: impl FnMut(u32) -> Option<u32>,
) -> Option<bool> {
    let mut cur = pid;
    for _ in 0..MAX_DEPTH {
        let Some(parent) = parent_of(cur) else {
            return Some(false);
        };
        if parent == ancestor {
            return Some(true);
        }
        // init(1)이나 0에 닿으면 끝(자기 자신을 부모로 가리키는 고리도 끊는다).
        if parent <= 1 || parent == cur {
            return Some(false);
        }
        cur = parent;
    }
    None
}

/// `/proc/<pid>/stat`의 넷째 칸(ppid). 둘째 칸(comm)에 공백·괄호가 있을 수 있어 마지막 `)` 뒤부터 센다.
pub fn parse_proc_stat_ppid(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// 부모 pid. 리눅스는 `/proc`, 그 밖의 유닉스는 `ps`.
pub fn parent_pid(pid: u32) -> Option<u32> {
    #[cfg(target_os = "linux")]
    {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        parse_proc_stat_ppid(&s)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let out = std::process::Command::new("ps")
            .args(["-o", "ppid=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn tree(edges: &[(u32, u32)]) -> impl FnMut(u32) -> Option<u32> {
        let m: HashMap<u32, u32> = edges.iter().copied().collect();
        move |p| m.get(&p).copied()
    }

    #[test]
    fn walk_finds_ancestor() {
        // 1 ← 100(서버) ← 200(claude) ← 300(sh) ← 400(jadecode)
        let edges = [(100, 1), (200, 100), (300, 200), (400, 300)];
        assert_eq!(is_descendant(400, 100, tree(&edges)), Some(true));
        assert_eq!(is_descendant(200, 100, tree(&edges)), Some(true));
        // 형제(사람의 터미널): 1 ← 50 ← 60
        let edges2 = [(100, 1), (50, 1), (60, 50)];
        assert_eq!(is_descendant(60, 100, tree(&edges2)), Some(false));
        // 서버의 부모(서버를 띄운 앱·시험기)는 자손이 아니다
        let edges3 = [(100, 90), (90, 1)];
        assert_eq!(is_descendant(90, 100, tree(&edges3)), Some(false));
    }

    #[test]
    fn walk_stops_on_unknown_loops_and_depth() {
        // 부모를 모르면(끝난 프로세스) 거짓
        assert_eq!(is_descendant(7, 100, |_| None), Some(false));
        // 자기 자신을 가리키는 고리
        assert_eq!(is_descendant(7, 100, Some), Some(false));
        // 끝없이 깊은 사슬: 상한을 넘으면 모른다(None → 에이전트로 본다)
        assert_eq!(is_descendant(10_000, 100, |p| Some(p + 1)), None);
        // 상한 안쪽의 깊은 사슬은 찾는다
        assert_eq!(
            is_descendant(140, 100, |p| if p > 100 { Some(p - 1) } else { None }),
            Some(true)
        );
    }

    #[test]
    fn ancestors_walk_up_to_init() {
        let edges = [(100, 1), (200, 100), (300, 200), (400, 300)];
        assert_eq!(ancestors(400, tree(&edges)), vec![400, 300, 200, 100]);
        assert_eq!(ancestors(7, |_| None), vec![7]);
        assert_eq!(ancestors(7, Some), vec![7], "고리는 끊는다");
        assert_eq!(ancestors(10_000, |p| Some(p + 1)).len(), MAX_DEPTH + 1);
        // 이 시험 프로세스의 조상에는 부모가 있다
        let me = std::process::id();
        let mine = ancestors(me, parent_pid);
        assert_eq!(mine[0], me);
        assert!(Peer::tcp().ancestor_pids().is_empty());
        assert_eq!(Peer::unix(Some(me as i32)).ancestor_pids(), mine);
    }

    #[test]
    fn proc_stat_ppid_parsing() {
        assert_eq!(
            parse_proc_stat_ppid("1234 (bash) S 999 1234 1234 0"),
            Some(999)
        );
        // comm에 공백·괄호
        assert_eq!(
            parse_proc_stat_ppid("42 (my (odd) prog) R 7 42 42 0 -1"),
            Some(7)
        );
        assert_eq!(parse_proc_stat_ppid("garbage"), None);
    }

    #[test]
    fn classify_self_and_unknown_pid_are_human() {
        let me = std::process::id();
        assert_eq!(classify(Some(me as i32), me), Caller::Human);
        assert_eq!(classify(None, me), Caller::Human);
        // 이 시험 프로세스의 부모(cargo)는 이 프로세스의 자손이 아니다
        if let Some(pp) = parent_pid(me) {
            assert_eq!(classify(Some(pp as i32), me), Caller::Human);
        }
    }

    #[test]
    fn spawned_child_is_agent() {
        let me = std::process::id();
        assert!(parent_pid(me).is_some(), "parent pid of self");
        let mut child = std::process::Command::new("sh")
            .args(["-c", "sleep 5"])
            .spawn()
            .unwrap();
        let c = child.id();
        assert_eq!(parent_pid(c), Some(me));
        assert_eq!(classify(Some(c as i32), me), Caller::Agent);
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn human_only_list() {
        assert!(is_human_only("permission.resolve"));
        assert!(is_human_only("card.approve"));
        assert!(!is_human_only("card.advance"));
        assert!(!is_human_only("permission.request"));
        assert!(!is_human_only("nope"));
        assert_eq!(
            jc_core::proto::method::human_only(),
            [
                "card.approve",
                "permission.resolve",
                "intake.reply",
                "connectors.save",
                "connectors.remove"
            ]
        );
    }
}
