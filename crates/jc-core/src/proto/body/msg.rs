//! `msg.*` 본문. 에이전트(MCP 도구·pi 확장)와 서버가 쓴다.

use super::{nullable, EventBody};
use crate::proto::kind as k;
use crate::proto::status::{ReportStatus, Role};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 말한 쪽. 보통 `{role, instance, card}`(카드가 없으면 `card: null`).
/// 예전 벤치 줄처럼 `role`·`card`가 빠진 줄도 그대로 다시 쓸 수 있게 둘 다 "없음"을 따로 든다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    pub instance: String,
    /// `None` = 칸 없음, `Some(None)` = `null`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub card: Option<Option<String>>,
}

impl Actor {
    pub fn new(role: Role, instance: impl Into<String>, card: Option<String>) -> Self {
        Self {
            role: Some(role),
            instance: instance.into(),
            card: Some(card),
        }
    }

    pub fn card(&self) -> Option<&str> {
        self.card.as_ref().and_then(|c| c.as_deref())
    }
}

/// `msg.report`·`msg.report_done`(`MsgReportDone`). 자동 보고는 `auto: true`, pi는 `evidence`가 없다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsgReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ReportStatus>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
    pub actor: Actor,
}

impl MsgReport {
    pub fn is_auto(&self) -> bool {
        self.auto == Some(true)
    }
}

/// `msg.report_done` — 모양은 `MsgReport`와 같다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MsgReportDone(pub MsgReport);

/// `msg.ask`. MCP는 `options`, 서버(AskUserQuestion)는 `options·via·instance`를 더 쓴다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsgAsk {
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    pub actor: Actor,
}

/// `msg.propose` — 사람 절차 제안. 본문 칸 이름이 `kind`라 이름을 바꿔 든다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsgPropose {
    pub summary: String,
    pub detail: String,
    #[serde(rename = "kind")]
    pub propose_kind: String,
    pub actor: Actor,
}

/// `msg.error`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsgError {
    pub message: String,
    pub actor: Actor,
}

/// `msg.escalation` — 사람에게 올림. `escalated_from`은 무엇이든(없으면 null).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsgEscalation {
    pub summary: String,
    pub detail: String,
    pub escalated_from: Value,
    pub actor: Actor,
}

/// `msg.ack` — 오케스트레이터가 처리한 마지막 seq.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsgAck {
    pub upto: u64,
    pub actor: Actor,
}

/// 봇끼리 주고받는 말(`msg.reply`·`msg.instruction`). 받는 쪽 주제에 남는다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsgDirect {
    pub to: String,
    pub text: String,
    pub reply_to: Value,
    pub actor: Actor,
}

/// `msg.reply`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MsgReply(pub MsgDirect);

/// `msg.instruction`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MsgInstruction(pub MsgDirect);

/// `msg.human` — 사람이 인스턴스에게 보낸 말(서버가 남긴다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsgHuman {
    pub instance: String,
    pub text: String,
    pub from: String,
    /// 원격 승인 페이지에서 보낸 답이면 그 기기(새로 더한 칸).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<super::RemoteFrom>,
}

super::event_body! {
    MsgReport => k::MSG_REPORT,
    MsgReportDone => k::MSG_REPORT_DONE,
    MsgAsk => k::MSG_ASK,
    MsgPropose => k::MSG_PROPOSE,
    MsgError => k::MSG_ERROR,
    MsgEscalation => k::MSG_ESCALATION,
    MsgAck => k::MSG_ACK,
    MsgReply => k::MSG_REPLY,
    MsgInstruction => k::MSG_INSTRUCTION,
    MsgHuman => k::MSG_HUMAN,
}
