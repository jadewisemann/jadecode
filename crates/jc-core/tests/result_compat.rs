//! RPC 결과 바이트 고정(골든) 시험: `card.exit_status`.
//!
//! 예전 서버는 결과를 `json!`으로 만들었다(`stages::status`, `server::card_exit_status`).
//! 그 글자를 그대로 붙이고, 같은 값을 정해진 모양(`CardExitStatusResult`)으로 만들어 비교한다.
//! 서버는 결과를 `to_value`로 보내므로 `Value` 끼리, 키 순서까지 비교한다.
//! 두 모드에서 돈다: 기본(`Map`이 이름순)과 `--features test-preserve-order`(넣은 순서).

use jc_core::proto::params::{CardExitStatusResult, ExitCondition};
use serde_json::{json, Value};

/// 정해진 모양과 예전 글자가 같은 바이트를 만들고, 예전 글자를 읽어 다시 써도 같은지.
fn same<T>(typed: &T, old: Value)
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let v = serde_json::to_value(typed).unwrap();
    assert_eq!(v, old);
    assert_eq!(
        serde_json::to_string(&v).unwrap(),
        old.to_string(),
        "키 순서"
    );
    let back: T = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(&back, typed);
    assert_eq!(
        serde_json::to_value(&back).unwrap().to_string(),
        old.to_string()
    );
}

/// 예전 `Cond::fields()`.
fn old_fields(kind: &str) -> Value {
    match kind {
        "command" => json!({"kind": "command", "command": "cargo test", "timeout_sec": 600}),
        "report" => json!({"kind": "report", "report": "done"}),
        "review" => json!({"kind": "review", "review": "reviewer"}),
        _ => json!({"kind": "human", "human": true}),
    }
}

fn row(kind: &str) -> ExitCondition {
    let mut r = ExitCondition {
        kind: kind.into(),
        ..Default::default()
    };
    match kind {
        "command" => {
            r.command = Some("cargo test".into());
            r.timeout_sec = Some(600);
        }
        "report" => r.report = Some("done".into()),
        "review" => r.review = Some("reviewer".into()),
        _ => r.human = Some(true),
    }
    r
}

#[test]
fn exit_status_rows_keep_their_bytes() {
    // 명령: 이 단계에서 확인한 결과가 있다(마지막 card.exit_checked).
    let checked = json!({"kind": "command", "command": "cargo test", "timeout_sec": 600,
        "ok": false, "exit_code": 1, "detail": "exit 1", "output": "1 failed"});
    let mut old = old_fields("command");
    old["ok"] = checked["ok"].clone();
    old["detail"] = checked["detail"].clone();
    old["exit_code"] = checked["exit_code"].clone();
    old["output"] = checked["output"].clone();
    old["checked_seq"] = json!(Some(12));
    let mut t = row("command");
    t.ok = Some(false);
    t.detail = "exit 1".into();
    t.exit_code = Some(Some(1));
    t.output = Some(Some("1 failed".into()));
    t.checked_seq = Some(Some(12));
    same(&t, old);

    // 명령이 시간을 넘겼다: 종료 코드·출력이 없던 결과는 null로 옮겨 적었다.
    let checked = json!({"kind": "command", "ok": false, "detail": "timed out after 600s"});
    let mut old = old_fields("command");
    old["ok"] = checked["ok"].clone();
    old["detail"] = checked["detail"].clone();
    old["exit_code"] = checked["exit_code"].clone();
    old["output"] = checked["output"].clone();
    old["checked_seq"] = json!(Some(3));
    let mut t = row("command");
    t.ok = Some(false);
    t.detail = "timed out after 600s".into();
    t.exit_code = Some(None);
    t.output = Some(None);
    t.checked_seq = Some(Some(3));
    same(&t, old);

    // 명령을 아직 돌리지 않았다.
    let mut old = old_fields("command");
    old["ok"] = Value::Null;
    old["detail"] = json!("not run");
    let mut t = row("command");
    t.detail = "not run".into();
    same(&t, old);

    // 일지로 보는 조건.
    for (kind, ok, detail) in [
        ("report", true, "done report #7"),
        (
            "review",
            false,
            "no done report from bot reviewer since entering verify",
        ),
        ("human", false, "waiting for human approval (card.approve)"),
        ("human", true, "approved #9"),
    ] {
        let mut old = old_fields(kind);
        old["ok"] = json!(ok);
        old["detail"] = json!(detail);
        let mut t = row(kind);
        t.ok = Some(ok);
        t.detail = detail.into();
        same(&t, old);
    }
}

#[test]
fn exit_status_result_keeps_its_bytes() {
    let mut human = old_fields("human");
    human["ok"] = json!(false);
    human["detail"] = json!("waiting for human approval (card.approve)");
    let rows = vec![human.clone()];
    let old = json!({"path": "work/p/c1", "stage": "pr", "conditions": rows, "ok": false,
          "config": "policy/stages.toml"});
    let mut h = row("human");
    h.ok = Some(false);
    h.detail = "waiting for human approval (card.approve)".into();
    same(
        &CardExitStatusResult {
            path: "work/p/c1".into(),
            stage: "pr".into(),
            conditions: vec![h],
            ok: false,
            config: Some("policy/stages.toml".into()),
            error: None,
        },
        old,
    );

    // 조건이 없는 단계.
    let empty: Vec<Value> = vec![];
    let old = json!({"path": "work/p/c1", "stage": "refine", "conditions": empty, "ok": true,
          "config": "policy/stages.toml"});
    same(
        &CardExitStatusResult {
            path: "work/p/c1".into(),
            stage: "refine".into(),
            ok: true,
            config: Some("policy/stages.toml".into()),
            ..Default::default()
        },
        old,
    );

    // 조건 파일 오류.
    let e = "policy/stages.toml: stage pr: human must be true or false".to_string();
    let old = json!({"path": "work/p/c1", "stage": "pr", "conditions": [],
                     "ok": false, "error": e});
    same(
        &CardExitStatusResult {
            path: "work/p/c1".into(),
            stage: "pr".into(),
            error: Some(e.clone()),
            ..Default::default()
        },
        old,
    );
}

/// `exit_unmet` 거절의 `data.results`(명령을 돌린 줄·건너뛰기 줄)도 같은 모양으로 읽힌다.
#[test]
fn refusal_results_read_as_rows() {
    let ran = json!({"kind": "command", "command": "cargo test", "timeout_sec": 600,
        "ok": false, "exit_code": 101, "detail": "exit 101", "output": "boom"});
    let r: ExitCondition = serde_json::from_value(ran).unwrap();
    assert_eq!(r.exit_code, Some(Some(101)));
    assert!(!r.met());
    let skip = json!({"kind": "skip", "stage": "verify", "ok": false,
        "detail": "stage verify has exit conditions; advance one stage at a time"});
    let r: ExitCondition = serde_json::from_value(skip).unwrap();
    assert_eq!(r.stage.as_deref(), Some("verify"));
    // 모르는 칸은 버리고 읽는다.
    let r: ExitCondition =
        serde_json::from_value(json!({"kind": "future", "ok": true, "extra": 1})).unwrap();
    assert!(r.met());
    assert_eq!(r.detail, "");
}
