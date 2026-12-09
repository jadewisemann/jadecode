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

/// `workspace.created` — 원격 접속 게이트웨이가 워크스페이스를 만들었다(주제 `global`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceCreated {
    pub name: String,
    /// 만든 폴더(절대 경로).
    pub path: String,
    /// `git clone`한 주소(없으면 쓰지 않는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone: Option<String>,
    /// 빈 git 저장소로 시작했나.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_init: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<super::RemoteFrom>,
}

super::event_body! {
    ProjectCreated => k::PROJECT_CREATED,
    WorkspaceCreated => k::WORKSPACE_CREATED,
}
