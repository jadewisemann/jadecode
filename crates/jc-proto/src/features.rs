//! 기능 깃발: 하나씩 켜고 끄는 선택 기능의 목록과 켠 상태.
//!
//! 목록([`ALL`])은 서버·데스크톱·휴대폰이 같이 쓴다. 모든 깃발의 기본값은 꺼짐이고, 모두 꺼져
//! 있으면 앱과 서버는 깃발이 생기기 전과 똑같이 동작한다.
//!
//! 켠 상태([`FeatureSet`])는 **서버가 한 곳에 둔다**(워크스페이스의 `.jadecode/features.json`).
//! 화면만 바꾸는 깃발([`Scope::Client`])도 서버에 두어서 휴대폰과 데스크톱이 같은 값을 본다.
//! 클라이언트는 `features.get`으로 읽고 `features.changed` 이벤트로 바뀐 값을 받는다.
//!
//! 새 기능 코드는 이름 대신 [`ids`]의 상수를 쓴다(오타를 컴파일러가 잡는다).

use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// 깃발이 어느 묶음에 속하는가(설정 화면의 구역).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    /// Cursor Projects 풍: 프로젝트 맥락·조정자·하위 카드·검토 대기 등.
    Projects,
    /// Orca·Conductor·Vibe Kanban 같은 다른 ADE에서 온 기능.
    Ade,
}

impl Group {
    pub fn key(self) -> &'static str {
        match self {
            Group::Projects => "projects",
            Group::Ade => "ade",
        }
    }

    /// 설정 화면의 구역 제목.
    pub fn title(self) -> &'static str {
        match self {
            Group::Projects => "Cursor Projects 풍",
            Group::Ade => "다른 ADE에서 온 기능",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        match s {
            "projects" => Some(Group::Projects),
            "ade" => Some(Group::Ade),
            _ => None,
        }
    }
}

/// 깃발이 무엇을 바꾸는가. 값은 늘 서버에 두지만, 서버 동작을 가르는 깃발인지 알려 둔다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// 서버 상태·동작이 필요하다(서버가 `Features::on`으로 가른다).
    Server,
    /// 화면만 바꾼다(클라이언트가 가른다).
    Client,
}

impl Scope {
    pub fn key(self) -> &'static str {
        match self {
            Scope::Server => "server",
            Scope::Client => "client",
        }
    }
}

/// 깃발 하나의 정의.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Feature {
    /// 저장·RPC·`test_id`(`feature-<id>`)에 쓰는 이름.
    pub id: &'static str,
    /// 짧은 한국어 이름(설정 화면의 줄 제목).
    pub name: &'static str,
    /// 한 줄 한국어 설명.
    pub desc: &'static str,
    pub group: Group,
    pub scope: Scope,
    /// 기본값. 지금은 모두 `false`다.
    pub default: bool,
}

/// `review_return`(완료 후 검토 대기)의 검토 질문 답. 서버와 화면이 같은 글을 쓴다.
pub mod review {
    /// 받기: 다음 단계로(경로 끝이면 완료).
    pub const ACCEPT: &str = "받기";
    /// 돌려보내기: 메모와 함께 워커에게 다시 맡긴다(`돌려보내기: 메모`).
    pub const RETURN: &str = "돌려보내기";
}

/// 깃발 이름 상수. 기능 코드는 문자열 대신 이것을 쓴다.
pub mod ids {
    pub const PROJECT_CONTEXT: &str = "project_context";
    pub const STRICT_COORDINATOR: &str = "strict_coordinator";
    pub const FAN_OUT: &str = "fan_out";
    pub const REVIEW_RETURN: &str = "review_return";
    pub const AUTOMATIONS: &str = "automations";
    pub const COORDINATOR_MAIL: &str = "coordinator_mail";
    pub const TASK_OWNERS: &str = "task_owners";
    pub const PR_LINKS: &str = "pr_links";

    pub const BEST_OF_N: &str = "best_of_n";
    pub const DIFF_NOTES: &str = "diff_notes";
    pub const GIT_ACTIONS: &str = "git_actions";
    pub const CI_FEEDBACK: &str = "ci_feedback";
    pub const CHECKPOINTS: &str = "checkpoints";
    pub const AUTO_APPROVE: &str = "auto_approve";
    pub const LAUNCH_PROFILES: &str = "launch_profiles";
    pub const PAUSE_RESUME: &str = "pause_resume";
    pub const AGENT_SWITCH: &str = "agent_switch";
    pub const RUN_SCRIPTS: &str = "run_scripts";
    pub const OPEN_IN_EDITOR: &str = "open_in_editor";
    pub const WORKTREE_CLEANUP: &str = "worktree_cleanup";
    pub const FILE_BROWSER: &str = "file_browser";
    pub const ATTACHMENTS: &str = "attachments";
    pub const BOT_MEMORY: &str = "bot_memory";
    pub const RAW_OUTPUT: &str = "raw_output";
    pub const USAGE_METER: &str = "usage_meter";
    pub const KEYBOARD_NAV: &str = "keyboard_nav";
    pub const SPLIT_VIEW: &str = "split_view";
    pub const ISSUE_IMPORT: &str = "issue_import";
}

const fn f(
    id: &'static str,
    name: &'static str,
    desc: &'static str,
    group: Group,
    scope: Scope,
) -> Feature {
    Feature {
        id,
        name,
        desc,
        group,
        scope,
        default: false,
    }
}

use Group::{Ade, Projects};
use Scope::{Client, Server};

/// 모든 깃발. 설정 화면은 이 순서대로 보인다.
pub const ALL: &[Feature] = &[
    // ---- Cursor Projects 풍 ----
    f(
        ids::PROJECT_CONTEXT,
        "프로젝트 맥락 파일",
        "명세·조사·규칙을 프로젝트 파일로 모아 봇들이 읽고 보탭니다",
        Projects,
        Server,
    ),
    f(
        ids::STRICT_COORDINATOR,
        "조정만 하는 오케스트레이터",
        "오케스트레이터는 계획하고 맡기기만 하고 코드는 고치지 않습니다",
        Projects,
        Server,
    ),
    f(
        ids::FAN_OUT,
        "하위 카드로 쪼개기",
        "카드를 하위 카드로 나누고 부모 카드에 진행을 모아 봅니다",
        Projects,
        Server,
    ),
    f(
        ids::REVIEW_RETURN,
        "완료 후 검토 대기",
        "워커가 끝낸 일은 다음 단계로 넘기지 않고 사람의 검토를 기다립니다",
        Projects,
        Server,
    ),
    f(
        ids::AUTOMATIONS,
        "자동 실행",
        "프로젝트마다 일정·조건을 정해 오케스트레이터에게 지시를 보냅니다",
        Projects,
        Server,
    ),
    f(
        ids::COORDINATOR_MAIL,
        "오케스트레이터끼리 메시지",
        "다른 프로젝트의 오케스트레이터와 말을 주고받습니다(읽기 전용, 믿지 않는 입력으로 표시)",
        Projects,
        Server,
    ),
    f(
        ids::TASK_OWNERS,
        "담당자·인수인계",
        "카드에 담당자를 두고, 내 일만 보거나 메모와 함께 넘깁니다",
        Projects,
        Server,
    ),
    f(
        ids::PR_LINKS,
        "PR 연결",
        "카드가 PR 주소와 상태를 기억하고 보드에 보여 줍니다",
        Projects,
        Server,
    ),
    // ---- 다른 ADE에서 온 기능 ----
    f(
        ids::BEST_OF_N,
        "여러 에이전트로 비교",
        "한 카드를 여러 에이전트에게 따로 맡기고 결과를 비교해 하나를 고릅니다",
        Ade,
        Server,
    ),
    f(
        ids::DIFF_NOTES,
        "변경 줄 메모",
        "변경사항의 줄에 메모를 달아 에이전트에게 돌려보냅니다",
        Ade,
        Server,
    ),
    f(
        ids::GIT_ACTIONS,
        "커밋·푸시·PR",
        "변경사항 탭에서 커밋 메시지를 받아 커밋·푸시하고 PR을 엽니다",
        Ade,
        Server,
    ),
    f(
        ids::CI_FEEDBACK,
        "CI·리뷰 되먹임",
        "실패한 검사와 PR 리뷰 댓글을 에이전트에게 돌려보냅니다",
        Ade,
        Server,
    ),
    f(
        ids::CHECKPOINTS,
        "체크포인트",
        "에이전트가 한 번 일할 때마다 워크트리를 저장하고 되돌릴 수 있습니다",
        Ade,
        Server,
    ),
    f(
        ids::AUTO_APPROVE,
        "자동 승인",
        "프로젝트·카드마다 권한 요청을 자동으로 승인합니다(막을 목록 포함)",
        Ade,
        Server,
    ),
    f(
        ids::LAUNCH_PROFILES,
        "실행 프로필",
        "에이전트·모델·인자를 이름 붙여 두고 워커를 시작할 때 고릅니다",
        Ade,
        Server,
    ),
    f(
        ids::PAUSE_RESUME,
        "일시정지·재개",
        "하던 일을 커밋해 두고 멈췄다가 나중에 이어서 합니다",
        Ade,
        Server,
    ),
    f(
        ids::AGENT_SWITCH,
        "에이전트 바꿔 넘기기",
        "카드의 일을 요약과 함께 다른 에이전트에게 넘깁니다",
        Ade,
        Server,
    ),
    f(
        ids::RUN_SCRIPTS,
        "준비·실행 스크립트",
        "워크트리를 만들 때 준비 스크립트를 돌리고, 실행 단추로 개발 서버를 띄웁니다",
        Ade,
        Server,
    ),
    f(
        ids::OPEN_IN_EDITOR,
        "편집기로 열기",
        "카드 워크트리를 편집기로 엽니다(명령은 바꿀 수 있습니다)",
        Ade,
        Client,
    ),
    f(
        ids::WORKTREE_CLEANUP,
        "워크트리 정리",
        "주인 없는 워크트리와 끝난 카드의 워크트리를 찾아 지웁니다",
        Ade,
        Server,
    ),
    f(
        ids::FILE_BROWSER,
        "파일 보기",
        "워크트리 파일을 둘러보고 마크다운·그림·글을 미리 봅니다",
        Ade,
        Server,
    ),
    f(
        ids::ATTACHMENTS,
        "파일 첨부",
        "입력칸에 파일과 그림을 붙여 보냅니다",
        Ade,
        Server,
    ),
    f(
        ids::BOT_MEMORY,
        "봇 기억 파일",
        "봇의 기억 마크다운을 보고 고칩니다",
        Ade,
        Server,
    ),
    f(
        ids::RAW_OUTPUT,
        "원본 출력 보기",
        "카드 대화를 에이전트의 원본 출력·로그로 바꿔 봅니다",
        Ade,
        Client,
    ),
    f(
        ids::USAGE_METER,
        "사용량",
        "인스턴스마다 토큰·비용·시간과 합계를 보여 줍니다",
        Ade,
        Server,
    ),
    f(
        ids::KEYBOARD_NAV,
        "키보드 탐색",
        "j/k로 카드·항목을 옮기고 Enter로 열고 [ ]로 탭을 바꿉니다",
        Ade,
        Client,
    ),
    f(
        ids::SPLIT_VIEW,
        "나란히 보기",
        "데스크톱에서 카드 둘을 나란히 엽니다",
        Ade,
        Client,
    ),
    f(
        ids::ISSUE_IMPORT,
        "이슈에서 시작",
        "연결한 GitHub·Linear 이슈를 보고 골라 카드로 시작합니다",
        Ade,
        Server,
    ),
];

/// 이름으로 깃발 정의를 찾는다.
pub fn find(id: &str) -> Option<&'static Feature> {
    ALL.iter().find(|f| f.id == id)
}

/// 아는 깃발 이름인가.
pub fn is_known(id: &str) -> bool {
    find(id).is_some()
}

/// 한 묶음의 깃발(정의 순서).
pub fn in_group(g: Group) -> impl Iterator<Item = &'static Feature> {
    ALL.iter().filter(move |f| f.group == g)
}

/// 깃발 정의 목록을 JSON으로(`features.get`의 `registry`).
pub fn registry_json() -> Value {
    Value::Array(
        ALL.iter()
            .map(|f| {
                serde_json::json!({
                    "id": f.id,
                    "name": f.name,
                    "desc": f.desc,
                    "group": f.group.key(),
                    "scope": f.scope.key(),
                    "default": f.default,
                })
            })
            .collect(),
    )
}

/// 깃발 상태 모음. 기본값과 다른 깃발만 들고 있다(지금은 켠 것만).
///
/// 모르는 이름은 읽을 때 버린다: 옛 판이 남긴 파일이나 새 판의 깃발이 섞여도 깨지지 않는다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct FeatureSet {
    changed: BTreeMap<&'static str, bool>,
}

impl FeatureSet {
    /// 모두 기본값(꺼짐).
    pub fn new() -> Self {
        Self::default()
    }

    /// 깃발이 켜져 있는가. 모르는 이름은 꺼짐이다.
    pub fn on(&self, id: &str) -> bool {
        match find(id) {
            Some(f) => self.changed.get(f.id).copied().unwrap_or(f.default),
            None => false,
        }
    }

    /// 깃발을 켜거나 끈다. 모르는 이름이면 `false`를 돌려주고 아무것도 바꾸지 않는다.
    pub fn set(&mut self, id: &str, on: bool) -> bool {
        let Some(f) = find(id) else {
            return false;
        };
        if on == f.default {
            self.changed.remove(f.id);
        } else {
            self.changed.insert(f.id, on);
        }
        true
    }

    /// 켠 깃발 이름(정의 순서).
    pub fn enabled(&self) -> Vec<&'static str> {
        ALL.iter().filter(|f| self.on(f.id)).map(|f| f.id).collect()
    }

    /// 하나라도 켰는가.
    pub fn any(&self) -> bool {
        ALL.iter().any(|f| self.on(f.id))
    }

    /// `{id: bool}` 맵에서 읽는다. 모르는 이름·불이 아닌 값은 버린다.
    /// `["id", ...]`(켠 이름 배열)도 받는다.
    pub fn from_json(v: &Value) -> Self {
        let mut s = Self::new();
        match v {
            Value::Object(m) => {
                for (k, v) in m {
                    if let Some(b) = v.as_bool() {
                        s.set(k, b);
                    }
                }
            }
            Value::Array(a) => {
                for k in a.iter().filter_map(|x| x.as_str()) {
                    s.set(k, true);
                }
            }
            _ => {}
        }
        s
    }

    /// 모든 깃발의 `{id: bool}` 맵(정의 순서가 아니라 이름 순).
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        for f in ALL {
            m.insert(f.id.to_string(), Value::Bool(self.on(f.id)));
        }
        Value::Object(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_is_complete_and_off_by_default() {
        let mut seen = std::collections::HashSet::new();
        for f in ALL {
            assert!(seen.insert(f.id), "중복 이름 {}", f.id);
            assert!(!f.default, "{}는 기본값이 꺼짐이어야 한다", f.id);
            assert!(!f.name.is_empty() && !f.desc.is_empty(), "{}", f.id);
            assert!(
                f.id.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "{}",
                f.id
            );
            assert_eq!(find(f.id), Some(f));
        }
        assert_eq!(ALL.len(), 28);
        assert_eq!(in_group(Group::Projects).count(), 8);
        assert_eq!(in_group(Group::Ade).count(), 20);
        assert_eq!(find(ids::KEYBOARD_NAV).unwrap().scope, Scope::Client);
        assert_eq!(find(ids::FAN_OUT).unwrap().scope, Scope::Server);
        assert!(find("nope").is_none());
        assert_eq!(registry_json().as_array().unwrap().len(), ALL.len());
    }

    #[test]
    fn set_and_round_trip() {
        let mut s = FeatureSet::new();
        assert!(!s.any());
        assert!(!s.on(ids::FAN_OUT));
        assert!(s.set(ids::FAN_OUT, true));
        assert!(s.set(ids::PR_LINKS, true));
        assert!(!s.set("nope", true));
        assert!(s.on(ids::FAN_OUT) && s.on(ids::PR_LINKS));
        assert!(!s.on("nope"));
        assert_eq!(s.enabled(), vec![ids::FAN_OUT, ids::PR_LINKS]);

        let j = s.to_json();
        assert_eq!(j[ids::FAN_OUT], true);
        assert_eq!(j[ids::BEST_OF_N], false);
        assert_eq!(j.as_object().unwrap().len(), ALL.len());
        assert_eq!(FeatureSet::from_json(&j), s);

        s.set(ids::FAN_OUT, false);
        assert_eq!(s.enabled(), vec![ids::PR_LINKS]);

        // 모르는 이름과 불이 아닌 값은 버린다. 켠 이름 배열도 읽는다.
        let odd = serde_json::json!({"fan_out": true, "gone": true, "pr_links": "yes"});
        assert_eq!(FeatureSet::from_json(&odd).enabled(), vec![ids::FAN_OUT]);
        let arr = serde_json::json!(["split_view", "nope"]);
        assert_eq!(FeatureSet::from_json(&arr).enabled(), vec![ids::SPLIT_VIEW]);
        assert!(!FeatureSet::from_json(&Value::Null).any());
    }
}
