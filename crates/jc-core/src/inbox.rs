//! 사람을 기다리는 일(확인 요청)을 가리는 규칙 한 곳.
//!
//! 앱의 확인 요청 화면과 원격 승인 페이지(서버)가 같은 규칙을 쓴다.
//! - 질문: 답이 없는 `msg.ask`·`msg.propose`·`msg.error`·`msg.escalation`(`open_questions`)
//! - 단계 승인 대기: 사람 승인이 빠져 단계를 넘기지 못한 `card.exit_checked`(`note_gate`)
//! - 권한 요청은 색인의 `permissions.pending`이 정본이다(여기 없다).

use crate::event::Event;
use crate::proto::body::{CardExitChecked, CardStatusChanged, MsgInstruction, MsgReply};
use crate::proto::kind::{self, Group};
use crate::proto::params::ExitCondition;
use crate::proto::{CardStatus, Role};
use serde::Deserialize;

/// 사람이 직접 보낸 말인가. `from`이 없던 예전 기록은 사람 말로 본다.
pub fn is_human_msg(e: &Event) -> bool {
    e.kind == kind::MSG_HUMAN && e.body["from"].as_str().is_none_or(|f| f == "human")
}

/// 이벤트를 낸 인스턴스 id(사람·시스템이면 None).
pub fn speaker_of(e: &Event) -> Option<String> {
    if e.kind == kind::MSG_HUMAN {
        return None;
    }
    e.body["actor"]["instance"]
        .as_str()
        .or_else(|| e.body["instance"].as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// 본문 `actor.role`이 오케스트레이터인가.
pub fn actor_is_orchestrator(e: &Event) -> bool {
    e.body["actor"]["role"].as_str().map(Role::parse) == Some(Role::Orchestrator)
}

/// 질문을 닫는 데 쓰는 종류들(질문 종류 + 사람 말·봇끼리의 답과 지시·카드 상태). 서버가 색인에서 고를 때 쓴다.
pub fn question_kinds() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = kind::ALL
        .iter()
        .map(|s| s.name)
        .filter(|k| kind::group(k) == Group::Question)
        .collect();
    v.extend([
        kind::MSG_HUMAN,
        kind::MSG_REPLY,
        kind::MSG_INSTRUCTION,
        kind::CARD_STATUS_CHANGED,
    ]);
    v
}

/// 사람의 답을 기다리는 질문·올림·오류(뒤에 사람 말이나 그 봇에게 간 답이 없는 것).
/// `events`는 seq 순이어야 한다. `asked_by_orchestrator`는 오케스트레이터가 한 질문인지 알려 준다
/// (그 질문은 사람에게 한 것이라 워커의 답으로는 닫히지 않는다).
pub fn open_questions<'a>(
    events: impl IntoIterator<Item = &'a Event>,
    asked_by_orchestrator: impl Fn(&Event) -> bool,
) -> Vec<Event> {
    let mut out: Vec<Event> = vec![];
    for e in events {
        match e.kind.as_str() {
            k if kind::group(k) == Group::Question => {
                out.push(e.clone());
            }
            // 사람이 직접 한 말은 그 주제의 질문을 모두 닫는다(봇이 보낸 예전 `msg.human`은 아니다).
            kind::MSG_HUMAN => {
                if is_human_msg(e) {
                    out.retain(|q| q.topic != e.topic);
                }
            }
            // 봇끼리의 답·지시는 받는 봇(`to`)이 물은 것만 닫는다.
            // 오케스트레이터가 다른 봇에게 지시해도 자기 질문은 열려 있다.
            kind::MSG_REPLY | kind::MSG_INSTRUCTION => {
                let to = e
                    .body_as::<MsgReply>()
                    .map(|m| m.0.to)
                    .or_else(|| e.body_as::<MsgInstruction>().map(|m| m.0.to));
                if let Some(to) = to {
                    out.retain(|q| {
                        q.topic != e.topic
                            || speaker_of(q).as_deref() != Some(to.as_str())
                            || asked_by_orchestrator(q)
                    });
                }
            }
            // 카드가 끝났으면 질문도 닫힌 것으로 본다.
            kind::CARD_STATUS_CHANGED
                if e.body_as::<CardStatusChanged>()
                    .is_some_and(|b| b.to == CardStatus::Done.as_str()) =>
            {
                out.retain(|q| q.topic != e.topic);
            }
            _ => {}
        }
    }
    out
}

/// 단계 승인 대기를 고치는 종류들(서버가 색인에서 고를 때 쓴다).
pub const GATE_KINDS: &[&str] = &[
    kind::CARD_EXIT_CHECKED,
    kind::CARD_APPROVED,
    kind::CARD_STAGE_CHANGED,
    kind::CARD_RECONCILED,
    kind::CARD_STATUS_CHANGED,
];

/// 사람 승인을 기다리는 확인 목록을 이 이벤트로 고친다. 카드 주제마다 마지막 확인 하나다.
/// 새 확인은 그 카드의 앞 확인을 바꾸고, 승인·단계 이동·맞춤·완료는 지운다.
pub fn note_gate(checks: &mut Vec<Event>, ev: &Event) {
    let waits = match ev.kind.as_str() {
        kind::CARD_EXIT_CHECKED => ev.body_as::<CardExitChecked>().is_some_and(|b| {
            !b.ok
                && b.results.iter().any(|r| {
                    ExitCondition::deserialize(r).is_ok_and(|c| c.kind == "human" && !c.met())
                })
        }),
        kind::CARD_APPROVED | kind::CARD_STAGE_CHANGED | kind::CARD_RECONCILED => false,
        kind::CARD_STATUS_CHANGED
            if ev
                .body_as::<CardStatusChanged>()
                .is_some_and(|b| b.to == CardStatus::Done.as_str()) =>
        {
            false
        }
        _ => return,
    };
    checks.retain(|e| e.topic != ev.topic);
    if waits {
        checks.push(ev.clone());
    }
}

/// 확인 목록 중 아직 기다리는 것: 카드가 그 단계에 있고 끝나지 않았다. `card`는 카드 주제로
/// 지금 (단계, 상태)를 알려 준다(모르는 카드는 뺀다). seq 순.
pub fn gate_waits(checks: &[Event], card: impl Fn(&str) -> Option<(String, String)>) -> Vec<Event> {
    let mut out: Vec<Event> = checks
        .iter()
        .filter(|e| {
            let stage = e.body["stage"].as_str().unwrap_or("");
            card(&e.topic).is_some_and(|(st, status)| {
                st == stage && CardStatus::parse(&status) != Some(CardStatus::Done)
            })
        })
        .cloned()
        .collect();
    out.sort_by_key(|e| e.seq);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn ev(seq: u64, topic: &str, kind: &str, body: Value) -> Event {
        Event {
            seq,
            ts: 0,
            topic: topic.into(),
            kind: kind.into(),
            body,
        }
    }

    #[test]
    fn questions_close_on_human_reply_and_done() {
        let t = "project/p/card/c";
        let evs = [
            ev(
                1,
                t,
                "msg.ask",
                json!({"question":"a?","actor":{"role":"worker","instance":"w1","card":null}}),
            ),
            ev(2, "project/p/card/d", "msg.ask", json!({"question":"b?"})),
            ev(
                3,
                t,
                "msg.human",
                json!({"instance":"w1","text":"yes","from":"human"}),
            ),
        ];
        let open = open_questions(evs.iter(), |_| false);
        assert_eq!(open.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![2]);
        // 봇이 보낸 예전 msg.human은 닫지 않는다.
        let evs2 = [
            ev(1, t, "msg.ask", json!({"question":"a?"})),
            ev(
                2,
                t,
                "msg.human",
                json!({"instance":"w1","text":"x","from":"orchestrator"}),
            ),
        ];
        assert_eq!(open_questions(evs2.iter(), |_| false).len(), 1);
        // 카드가 끝나면 닫는다.
        let evs3 = [
            ev(1, t, "msg.ask", json!({"question":"a?"})),
            ev(
                2,
                t,
                "card.status_changed",
                json!({"from":"working","to":"done"}),
            ),
        ];
        assert!(open_questions(evs3.iter(), |_| false).is_empty());
        assert!(question_kinds().contains(&"msg.ask"));
        assert!(question_kinds().contains(&"msg.human"));
    }

    #[test]
    fn gates_wait_until_approved() {
        let t = "project/p/card/c";
        let checked = |seq| {
            ev(
                seq,
                t,
                "card.exit_checked",
                json!({"stage":"verify","to":"pr","ok":false,
                       "results":[{"kind":"human","ok":false,"detail":"waiting"}]}),
            )
        };
        let mut checks = vec![];
        note_gate(&mut checks, &checked(1));
        assert_eq!(checks.len(), 1);
        let here = |_: &str| Some(("verify".to_string(), "idle".to_string()));
        assert_eq!(gate_waits(&checks, here).len(), 1);
        // 다른 단계로 옮겼거나 끝난 카드는 기다리지 않는다.
        assert!(gate_waits(&checks, |_| Some(("pr".into(), "idle".into()))).is_empty());
        assert!(gate_waits(&checks, |_| Some(("verify".into(), "done".into()))).is_empty());
        note_gate(
            &mut checks,
            &ev(
                2,
                t,
                "card.approved",
                json!({"stage":"verify","note":"","source":"human"}),
            ),
        );
        assert!(checks.is_empty());
    }
}
