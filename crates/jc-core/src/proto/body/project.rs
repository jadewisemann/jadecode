//! `project.*` 본문.

use super::{nullable, EventBody};
use crate::proto::kind as k;
use serde::{Deserialize, Serialize};

/// `project.created`. 서버는 `repo_path`를 쓰고(없으면 null), 코어(CLI)는 그 칸을 쓰지 않는다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCreated {
    pub name: String,
    pub slug: String,
    pub repos: Option<String>,
    /// `None` = 칸 없음, `Some(None)` = `null`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub repo_path: Option<Option<String>>,
}

super::event_body! {
    ProjectCreated => k::PROJECT_CREATED,
}
