//! `server.hello`: 연결의 첫 호출. 워크스페이스 신원(`workspace_id`, `epoch`)과 이어 받기 판정.
//!
//! `workspace_id`는 한 번 만들어 `.jadecode/workspace_id`에 두고 색인 재생성이 건드리지 않는다.
//! `epoch`는 seq 이어짐이 끊길 때(일지를 새로 시작할 때)만 오른다. 지금은 늘 1이다.
//! 클라이언트 캐시의 열쇠는 `(workspace_id, epoch)`, 커서는 seq다.

use serde_json::{json, Value};
use std::path::Path;

/// 이 워크스페이스의 신원. 없으면 만든다.
pub fn workspace_identity(root: &Path) -> (String, u64) {
    let p = root.join(".jadecode/workspace_id");
    if let Ok(s) = std::fs::read_to_string(&p) {
        if let Ok(v) = serde_json::from_str::<Value>(&s) {
            if let Some(id) = v["id"].as_str() {
                return (id.to_string(), v["epoch"].as_u64().unwrap_or(1));
            }
        }
    }
    let id = new_id();
    let _ = std::fs::create_dir_all(root.join(".jadecode"));
    let _ = std::fs::write(&p, json!({"id": id, "epoch": 1}).to_string());
    (id, 1)
}

/// 무작위 128비트를 UUID 모양 글로.
fn new_id() -> String {
    let mut b = [0u8; 16];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))
        .is_ok();
    if !ok {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            ^ ((std::process::id() as u128) << 64);
        b = t.to_le_bytes();
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// 서버가 할 줄 아는 것(클라이언트가 기능을 켜고 끈다).
pub const CAPABILITIES: &[&str] = &[
    "card.diff",
    "events.unsubscribe",
    "op",
    "cas",
    "permission.first_wins",
    "preview",
    "features",
];

/// `server.hello` 응답.
pub fn hello(
    root: &Path,
    params: &Value,
    head: u64,
    scope: crate::rpc::Scope,
) -> Result<Value, crate::rpc::Error> {
    let client_protocol = params["protocol"].as_u64().unwrap_or(1) as u32;
    if client_protocol < jc_proto::MIN_CLIENT_PROTOCOL {
        return Err(crate::rpc::Error::refused(
            format!(
                "client protocol {client_protocol} is too old (min {})",
                jc_proto::MIN_CLIENT_PROTOCOL
            ),
            "protocol",
        ));
    }
    let (id, epoch) = workspace_identity(root);
    let resume = &params["resume"];
    let resume_ok = resume["workspace_id"].as_str() == Some(id.as_str())
        && resume["epoch"].as_u64() == Some(epoch)
        && resume["last_seq"].as_u64().is_some_and(|s| s <= head);
    let label = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    Ok(json!({
        "protocol": jc_proto::PROTOCOL,
        "min_client_protocol": jc_proto::MIN_CLIENT_PROTOCOL,
        "server_version": jc_proto::version::VERSION,
        "workspace_id": id,
        "workspace_label": label,
        "epoch": epoch,
        "head_seq": head,
        "resume_ok": resume_ok,
        "capabilities": CAPABILITIES,
        "scope": scope.name(),
        "limits": {"tail_max": 1000},
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_stable() {
        let d = std::env::temp_dir().join(format!("jc-hello-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (a, e) = workspace_identity(&d);
        let (b, _) = workspace_identity(&d);
        assert_eq!(a, b);
        assert_eq!(e, 1);
        assert_eq!(a.len(), 36);
        let v = hello(
            &d,
            &json!({"protocol": 2, "resume": {"workspace_id": a, "epoch": 1, "last_seq": 5}}),
            10,
            crate::rpc::Scope::Act,
        )
        .unwrap();
        assert_eq!(v["resume_ok"], true);
        let v = hello(
            &d,
            &json!({"resume": {"workspace_id": "other", "epoch": 1, "last_seq": 5}}),
            10,
            crate::rpc::Scope::Act,
        )
        .unwrap();
        assert_eq!(v["resume_ok"], false);
        let v = hello(
            &d,
            &json!({"resume": {"workspace_id": a, "epoch": 1, "last_seq": 50}}),
            10,
            crate::rpc::Scope::Act,
        )
        .unwrap();
        assert_eq!(v["resume_ok"], false);
        let _ = std::fs::remove_dir_all(&d);
    }
}
