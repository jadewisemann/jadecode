//! 다시 붙을 때 꼬리 밖으로 밀려난 권한 요청도 받은함에 남는지 본다.

use jc_client::{ensure_backend, BackendKind};
use serde_json::json;

#[test]
fn old_pending_permission_survives_refresh() {
    let ws = jc_core::short_temp_root("jcp");
    jc_core::Workspace::init(&ws, "local").unwrap();
    let b = ensure_backend(Some(&ws)).expect("로컬 백엔드");
    assert_eq!(b.kind, BackendKind::Embedded);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut rpc = b.conn.open_rpc().await.unwrap();
        let slug = rpc.add_project("api", None).await.unwrap();
        let card = rpc.add_card(&slug, "로그인", None).await.unwrap();
        let topic = jc_core::topic::card_topic(&card);
        let req = rpc
            .call(
                "events.append",
                json!({"topic": topic, "kind": "permission.requested",
                       "body": {"instance":"i1","tool":"Bash","input":{}}}),
            )
            .await
            .unwrap();
        let seq = req["seq"].as_u64().unwrap();
        rpc.set_status(&card, "waiting_human").await.unwrap();
        // 다른 주제에 이벤트가 많이 쌓여 전역 꼬리(200개)에서 밀려난다.
        for i in 0..250 {
            rpc.call(
                "events.append",
                json!({"topic": "project/other", "kind": "note", "body": {"i": i}}),
            )
            .await
            .unwrap();
        }
        let board = b.conn.open().await.unwrap();
        let s = board.snapshot();
        assert!(
            s.pending_permissions.iter().any(|p| p.seq == seq),
            "오래된 권한 요청이 사라졌다"
        );
        // 꼬리는 head까지만 읽으므로 seq가 겹치지 않는다.
        let mut seqs: Vec<u64> = s.recent.iter().map(|r| r.seq).collect();
        seqs.dedup();
        assert_eq!(seqs.len(), s.recent.len());
        assert!(s.recent.last().map(|r| r.seq <= s.head_seq).unwrap_or(true));
    });
}
