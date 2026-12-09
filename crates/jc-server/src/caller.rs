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
//! - TCP: 토큰만으로는 사람이라고 보지 않는다. 토큰은 `server.json`에 있어 같은 사용자로 도는
//!   에이전트도 읽을 수 있다. 그래서 상대 소켓을 가진 프로세스를 찾아(리눅스 `/proc/net/tcp*`와
//!   `/proc/<pid>/fd`, macOS `lsof`) 유닉스 소켓과 같은 규칙으로 가른다. 프로세스를 찾지 못하면
//!   (다른 기계, 다른 사용자, 이미 끝남) 에이전트로 본다(닫힌 쪽으로).
//!
//! 한계(정직하게 적는다): 이 장치는 지시를 따르는 에이전트가 자기 요청을 승인하는 것을 막는다.
//! 일부러 서버의 프로세스 트리에서 빠져나가는 프로세스(이중 fork 뒤 부모가 끝나 init에 입양되는 것,
//! launchd·systemd에 일을 맡기는 것)는 막지 못한다. 그런 적대적 프로세스는 범위 밖이다.
//! 분류는 사람·에이전트를 가려야 할 때 처음 한 번 하고 연결 동안 기억한다: 사람만 하는 메서드,
//! 서버 등급 종류·자동 보고(`auto: true`)를 넣는 `events.append`·`card.append_event`,
//! `from`이 없거나 `"human"`인 `instance.send`, `connector`·`raw_id`가 있는 `intake.add`.
//! 에이전트·자유 등급 종류를 넣는 append는 분류하지 않는다.

use std::net::SocketAddr;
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
    /// 유닉스 소켓 상대 pid. TCP면 `None`이다(분류할 때 찾은 pid는 `pid()`).
    pub pid: Option<i32>,
    /// TCP 연결이면 (서버 쪽 주소, 상대 주소).
    pub tcp: Option<(SocketAddr, SocketAddr)>,
    kind: OnceLock<Caller>,
    /// TCP 상대를 분류할 때 찾은 pid(기록용).
    tcp_pid: OnceLock<Option<i32>>,
}

impl Peer {
    pub fn unix(pid: Option<i32>) -> Self {
        Self {
            pid,
            tcp: None,
            kind: OnceLock::new(),
            tcp_pid: OnceLock::new(),
        }
    }

    /// TCP 상대. `local`은 서버가 받은 소켓의 주소, `peer`는 상대 주소.
    pub fn tcp(local: SocketAddr, peer: SocketAddr) -> Self {
        Self {
            pid: None,
            tcp: Some((local, peer)),
            kind: OnceLock::new(),
            tcp_pid: OnceLock::new(),
        }
    }

    /// 기록에 남길 pid: 유닉스 소켓 상대, 또는 분류할 때 찾은 TCP 상대.
    pub fn pid(&self) -> Option<i32> {
        self.pid.or_else(|| self.tcp_pid.get().copied().flatten())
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
        let server = std::process::id();
        let k = if let Some((local, peer)) = self.tcp {
            let (k, pid) = tokio::task::spawn_blocking(move || {
                let pids = tcp_peer_pids(local, peer);
                (classify_tcp(&pids, server), pids.first().map(|p| *p as i32))
            })
            .await
            .unwrap_or((Caller::Agent, None));
            let _ = self.tcp_pid.set(pid);
            k
        } else {
            let pid = self.pid;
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

/// TCP 상대를 찾지 못한 일을 한 번만 기록한다.
static WARNED_TCP: AtomicBool = AtomicBool::new(false);

/// TCP 상대를 분류한다. 상대 소켓을 가진 프로세스가 하나라도 서버의 자손이면 에이전트.
/// 프로세스를 찾지 못하면(다른 기계·다른 사용자·이미 끝남) 에이전트로 본다(닫힌 쪽으로).
/// 토큰은 같은 사용자의 에이전트도 읽을 수 있으므로 토큰만으로 사람이라고 보지 않는다.
pub fn classify_tcp(pids: &[u32], server: u32) -> Caller {
    if pids.is_empty() {
        if !WARNED_TCP.swap(true, Ordering::Relaxed) {
            eprintln!("caller: tcp peer process not found; treating it as an agent");
        }
        return Caller::Agent;
    }
    if pids
        .iter()
        .any(|p| classify(Some(*p as i32), server) == Caller::Agent)
    {
        Caller::Agent
    } else {
        Caller::Human
    }
}

/// IPv4를 품은 IPv6 주소(`::ffff:a.b.c.d`)는 IPv4로 맞춘다(두 표에서 같은 연결을 찾게).
pub fn norm_addr(a: SocketAddr) -> SocketAddr {
    match a {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::new(v4.into(), v6.port()),
            None => a,
        },
        v4 => v4,
    }
}

/// 같은 기계의 TCP 상대 소켓을 가진 프로세스들. `local`은 서버 쪽 주소, `peer`는 상대 주소다.
/// 상대 소켓은 거꾸로(로컬 = `peer`, 원격 = `local`) 보인다. 찾지 못하면 비었다. 블로킹이다.
pub fn tcp_peer_pids(local: SocketAddr, peer: SocketAddr) -> Vec<u32> {
    #[cfg(target_os = "linux")]
    {
        let mut inodes = Vec::new();
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            if let Ok(s) = std::fs::read_to_string(table) {
                inodes.extend(socket_inodes(&s, peer, local));
            }
        }
        if inodes.is_empty() {
            return Vec::new();
        }
        pids_with_sockets(&inodes)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let host = match peer.ip() {
            std::net::IpAddr::V6(ip) => format!("[{ip}]"),
            ip => ip.to_string(),
        };
        let out = std::process::Command::new("lsof")
            .args([
                "-nP",
                "-a",
                &format!("-iTCP@{host}:{}", peer.port()),
                "-Fpn",
            ])
            .output();
        match out {
            Ok(o) => parse_lsof(&String::from_utf8_lossy(&o.stdout), peer, local),
            Err(_) => Vec::new(),
        }
    }
}

/// `/proc/net/tcp*`의 주소 칸(`0100007F:1F90`, IPv6는 32자리). 주소는 32비트 낱말마다
/// 커널 바이트 순서 그대로 찍히고 포트는 숫자로 찍힌다.
pub fn parse_proc_addr(s: &str) -> Option<SocketAddr> {
    let (ip, port) = s.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let word = |i: usize| -> Option<[u8; 4]> {
        Some(
            u32::from_str_radix(ip.get(i * 8..i * 8 + 8)?, 16)
                .ok()?
                .to_ne_bytes(),
        )
    };
    let ip: std::net::IpAddr = match ip.len() {
        8 => std::net::Ipv4Addr::from(word(0)?).into(),
        32 => {
            let mut b = [0u8; 16];
            for i in 0..4 {
                b[i * 4..i * 4 + 4].copy_from_slice(&word(i)?);
            }
            std::net::Ipv6Addr::from(b).into()
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// 표에서 로컬 주소가 `local`, 원격 주소가 `remote`인 소켓의 inode들.
pub fn socket_inodes(table: &str, local: SocketAddr, remote: SocketAddr) -> Vec<u64> {
    let (local, remote) = (norm_addr(local), norm_addr(remote));
    table
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let (a, b) = (parse_proc_addr(f.get(1)?)?, parse_proc_addr(f.get(2)?)?);
            if norm_addr(a) == local && norm_addr(b) == remote {
                f.get(9)?.parse().ok()
            } else {
                None
            }
        })
        .filter(|i| *i != 0)
        .collect()
}

/// 이 소켓 inode들을 연 프로세스(`/proc/<pid>/fd`). 읽을 수 있는 프로세스(같은 사용자)만 본다.
#[cfg(target_os = "linux")]
fn pids_with_sockets(inodes: &[u64]) -> Vec<u32> {
    let want: Vec<String> = inodes.iter().map(|i| format!("socket:[{i}]")).collect();
    let mut out = Vec::new();
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return out;
    };
    for p in procs.flatten() {
        let Some(pid) = p.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(fds) = std::fs::read_dir(p.path().join("fd")) else {
            continue;
        };
        let hit = fds.flatten().any(|fd| {
            std::fs::read_link(fd.path())
                .ok()
                .and_then(|l| l.to_str().map(|s| want.iter().any(|w| w == s)))
                .unwrap_or(false)
        });
        if hit {
            out.push(pid);
        }
    }
    out
}

/// `lsof -Fpn` 출력에서 이름이 `peer->local`인 소켓을 연 pid들(macOS).
pub fn parse_lsof(out: &str, peer: SocketAddr, local: SocketAddr) -> Vec<u32> {
    let (peer, local) = (norm_addr(peer), norm_addr(local));
    let mut pid = None;
    let mut pids = Vec::new();
    for l in out.lines() {
        if let Some(p) = l.strip_prefix('p') {
            pid = p.trim().parse::<u32>().ok();
        } else if let Some(n) = l.strip_prefix('n') {
            let Some((a, b)) = n.split_once("->") else {
                continue;
            };
            let (Ok(a), Ok(b)) = (a.parse::<SocketAddr>(), b.parse::<SocketAddr>()) else {
                continue;
            };
            if norm_addr(a) == peer && norm_addr(b) == local {
                if let Some(p) = pid.filter(|p| !pids.contains(p)) {
                    pids.push(p);
                }
            }
        }
    }
    pids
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
        let a: SocketAddr = "127.0.0.1:1".parse().unwrap();
        assert!(Peer::tcp(a, a).ancestor_pids().is_empty());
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

    /// 커널이 찍는 모양(낱말마다 이 기계의 바이트 순서)으로 주소 칸을 만든다.
    fn proc_v4(ip: [u8; 4], port: u16) -> String {
        format!("{:08X}:{port:04X}", u32::from_ne_bytes(ip))
    }

    #[test]
    fn proc_net_tcp_parsing() {
        let a = proc_v4([127, 0, 0, 1], 8080);
        assert_eq!(parse_proc_addr(&a), Some("127.0.0.1:8080".parse().unwrap()));
        // IPv6 ::1 은 마지막 낱말만 1
        let v6 = format!(
            "{:08X}{:08X}{:08X}{:08X}:0050",
            0u32,
            0u32,
            0u32,
            u32::from_ne_bytes([0, 0, 0, 1])
        );
        assert_eq!(parse_proc_addr(&v6), Some("[::1]:80".parse().unwrap()));
        assert_eq!(parse_proc_addr("zz:1"), None);
        // 상대(로컬 54321 → 서버 8080) 줄만 고른다. 서버 쪽 줄(거꾸로)은 아니다.
        let head = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode";
        let row = |n: u32, a: String, b: String, inode: u32| {
            format!(
                "{n}: {a} {b} 01 00000000:00000000 00:00000000 00000000  1000        0 {inode} 1 0"
            )
        };
        let table = [
            head.to_string(),
            row(
                0,
                proc_v4([127, 0, 0, 1], 54321),
                proc_v4([127, 0, 0, 1], 8080),
                111,
            ),
            row(
                1,
                proc_v4([127, 0, 0, 1], 8080),
                proc_v4([127, 0, 0, 1], 54321),
                222,
            ),
        ]
        .join("\n");
        let server: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let peer: SocketAddr = "127.0.0.1:54321".parse().unwrap();
        assert_eq!(socket_inodes(&table, peer, server), vec![111]);
        // IPv4를 품은 IPv6로 받아도 같은 줄이다.
        let mapped: SocketAddr = "[::ffff:127.0.0.1]:54321".parse().unwrap();
        assert_eq!(socket_inodes(&table, mapped, server), vec![111]);
    }

    #[test]
    fn lsof_parsing() {
        let out = "p100\nf5\nn127.0.0.1:8080->127.0.0.1:54321\np200\nf7\nn127.0.0.1:54321->127.0.0.1:8080\np300\nn[::1]:5->[::1]:6\n";
        let server: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let peer: SocketAddr = "127.0.0.1:54321".parse().unwrap();
        assert_eq!(parse_lsof(out, peer, server), vec![200]);
        assert_eq!(
            parse_lsof(out, "[::1]:5".parse().unwrap(), "[::1]:6".parse().unwrap()),
            vec![300]
        );
    }

    #[test]
    fn tcp_peer_is_found_and_classified() {
        // 이 프로세스 안의 연결: 상대 소켓을 이 프로세스가 가졌으므로 사람(서버 자신)이다.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let c = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (s, peer) = l.accept().unwrap();
        let me = std::process::id();
        let pids = tcp_peer_pids(s.local_addr().unwrap(), peer);
        if cfg!(target_os = "linux") {
            assert_eq!(pids, vec![me]);
        }
        if !pids.is_empty() {
            assert_eq!(classify_tcp(&pids, me), Caller::Human);
        }
        drop(c);
        // 찾지 못하면 에이전트로 본다.
        assert_eq!(classify_tcp(&[], me), Caller::Agent);
        // 하나라도 자손이면 에이전트.
        let mut child = std::process::Command::new("sh")
            .args(["-c", "sleep 5"])
            .spawn()
            .unwrap();
        assert_eq!(classify_tcp(&[me, child.id()], me), Caller::Agent);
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
