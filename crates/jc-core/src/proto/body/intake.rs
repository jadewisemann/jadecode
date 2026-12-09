//! `intake.*` 본문(수집함). 주제는 `project/<p>/intake`.

use super::EventBody;
use crate::proto::kind as k;
use serde::{Deserialize, Serialize};

/// `intake.received`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntakeReceived {
    pub id: String,
    pub source: String,
    pub title: String,
    pub body: String,
    pub url: String,
    pub from: String,
    pub external_id: String,
    pub connector: String,
    pub raw_id: String,
}

/// `intake.triaged`. 보관은 `{id, decision: "archive", note}`, 카드는 `{id, decision: "card", card, brief}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntakeTriaged {
    pub id: String,
    pub decision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
}

/// `intake.closed`. 회신하면 `{id, note: "replied", reply, via}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntakeClosed {
    pub id: String,
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

super::event_body! {
    IntakeReceived => k::INTAKE_RECEIVED,
    IntakeTriaged => k::INTAKE_TRIAGED,
    IntakeClosed => k::INTAKE_CLOSED,
}
