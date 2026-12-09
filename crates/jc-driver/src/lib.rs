//! A2 드라이버: Claude Code를 `-p --input-format stream-json --output-format stream-json`로
//! 상주시켜 구조화 입출력으로 몬다.
//!
//! 스파이크가 실측으로 정한 것만 넣는다([`docs/architecture/candidates.md`] 「A2 드라이버 계약」).
//! - 격리 플래그: `--setting-sources "" --strict-mcp-config`로 사용자 전역 지침·훅·커넥터 MCP를 뺀다(S1 H4).
//! - 자식 환경변수는 화이트리스트(S1·S4). 부모의 `CLAUDECODE`·`CLAUDE_CODE_*`를 끊는다.
//! - 세션 id는 서버가 만든 uuid. 처음은 `--session-id`, 이후 재시작은 같은 폴더에서 `--resume`.
//! - 턴 경계는 서버가 쥔다. 한가할 때(`result`) 넣고, 급한 것만 즉시 넣는다.
//! - `cancel()`은 `control_request{subtype:interrupt}`.
//! - 종료는 SIGTERM → 5초 → SIGKILL(프로세스 그룹까지).

pub mod acp;
pub mod agent;
pub mod any;
pub mod pi;
pub mod proc;
pub mod spec;
pub mod stream;
pub mod sys;

pub use acp::{AcpDriver, AcpHost, AcpPermission};
pub use agent::{AcpLaunch, AgentKind, Protocol};
pub use any::{resolve_bin, AgentDriver, SpawnHooks};
pub use pi::PiDriver;
pub use proc::{Driver, DriverConfig, DriverState, TurnOutcome};
pub use spec::{BotSpec, Isolation};
pub use stream::{AssistantBlock, DriverEvent, Usage};

/// 드라이버 오류의 까닭 이름(`instance.failed`의 `code`). 화면 글은 클라이언트가 만든다.
/// `not_found`(실행 파일 없음)·`permission_denied`·`spawn_failed`(그 밖의 io)·`no_cwd`·
/// `timeout`·`closed`(프로세스·연결이 끝남)·`protocol`(답이 어긋남)·`other`.
pub fn failure_code(e: &anyhow::Error) -> &'static str {
    use std::io::ErrorKind as K;
    for c in e.chain() {
        if c.downcast_ref::<tokio::time::error::Elapsed>().is_some() {
            return "timeout";
        }
        if let Some(io) = c.downcast_ref::<std::io::Error>() {
            return match io.kind() {
                K::NotFound => "not_found",
                K::PermissionDenied => "permission_denied",
                K::BrokenPipe | K::ConnectionReset | K::UnexpectedEof => "closed",
                _ => "spawn_failed",
            };
        }
    }
    // io 원인이 없는 것은 이 크레이트가 쓰는 글로 가른다(아래 시험이 글을 고정한다).
    let m = e.to_string();
    let has = |ps: &[&str]| ps.iter().any(|p| m.contains(p));
    if has(&["not found in PATH", "실행 파일을 찾을 수 없다"]) {
        "not_found"
    } else if m.starts_with("cwd 없음") {
        "no_cwd"
    } else if has(&["timeout"]) {
        "timeout"
    } else if has(&[
        "writer gone",
        "connection closed",
        "프로세스가 끝났다",
        "닫힘",
        "no stdout",
        "result 없이 끝났다",
    ]) {
        "closed"
    } else if m.starts_with("acp") || m.starts_with("pi") {
        "protocol"
    } else {
        "other"
    }
}

#[cfg(test)]
mod failure_tests {
    use super::failure_code;
    use anyhow::{anyhow, Context};

    #[test]
    fn driver_errors_have_codes() {
        let io = |k: std::io::ErrorKind| {
            Err::<(), _>(std::io::Error::from(k))
                .context("spawn claude [\"-p\"]")
                .unwrap_err()
        };
        assert_eq!(failure_code(&io(std::io::ErrorKind::NotFound)), "not_found");
        assert_eq!(
            failure_code(&io(std::io::ErrorKind::PermissionDenied)),
            "permission_denied"
        );
        assert_eq!(failure_code(&io(std::io::ErrorKind::BrokenPipe)), "closed");
        assert_eq!(
            failure_code(&io(std::io::ErrorKind::OutOfMemory)),
            "spawn_failed"
        );
        for (m, want) in [
            ("opencode not found in PATH", "not_found"),
            (
                "omp 실행 파일을 찾을 수 없다. 설치했는지 확인하라",
                "not_found",
            ),
            ("cwd 없음: /x", "no_cwd"),
            ("acp response timeout", "timeout"),
            ("acp writer gone", "closed"),
            ("acp connection closed", "closed"),
            ("acp 프로세스가 끝났다", "closed"),
            ("stdin 닫힘", "closed"),
            ("no stdout", "closed"),
            ("프로세스가 result 없이 끝났다", "closed"),
            ("acp: session/new gave no sessionId: {}", "protocol"),
            ("acp session/prompt: bad", "protocol"),
            ("boom", "other"),
        ] {
            assert_eq!(failure_code(&anyhow!(m.to_string())), want, "{m}");
        }
    }

    #[tokio::test]
    async fn elapsed_is_a_timeout() {
        let e = tokio::time::timeout(
            std::time::Duration::from_millis(1),
            std::future::pending::<()>(),
        )
        .await
        .context("acp response timeout")
        .unwrap_err();
        assert_eq!(failure_code(&e), "timeout");
    }
}
