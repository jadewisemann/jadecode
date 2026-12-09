//! 시나리오와 도구 스크립트에 적은 이름이 등록부에 있는지 본다.
//!
//! 시나리오(`scenarios/*.toml`)와 `tools/*.sh`·`tools/*.py`는 러스트 상수를 쓸 수 없어 이름을 글자로 적는다.
//! 등록부에서 이름이 바뀌거나 빠지면 기다림이 시간 초과로만 실패하므로, 여기서 먼저 잡는다.
//! - 종류: `kind = "..."`(점 있는 것), 봇 규칙의 `on = "a.b"`, 도구의 `"kind": "..."`와 점 이름.
//! - 메서드: `rpc = "..."`, `cli = ["rpc", "<m>", ...]`, 도구의 `rpc <m>`.
//! - MCP 도구: `mcp = "..."`는 `jc_mcp::Tools::list()`에 있어야 한다.

use jc_core::proto::{kind, method};
use jc_mcp::{Handle, Role, Tools};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use toml::Value;

fn kinds() -> BTreeSet<&'static str> {
    kind::ALL
        .iter()
        .map(|k| k.name)
        .chain(kind::TEST_ONLY.iter().copied())
        .collect()
}

fn methods() -> BTreeSet<&'static str> {
    method::names().into_iter().collect()
}

/// 역할의 MCP 도구 이름.
fn mcp_tools(role: Role) -> BTreeSet<String> {
    let t = Tools::new(Handle {
        role,
        instance_id: "i".into(),
        card: Some("work/p/c".into()),
        project: "p".into(),
        socket: PathBuf::from("/nonexistent"),
    });
    t.list()
        .iter()
        .filter_map(|v| v["name"].as_str().map(String::from))
        .collect()
}

/// 점 하나로 나뉜 소문자 이름(`msg.ask`)인가.
fn dotted(s: &str) -> bool {
    let mut parts = s.split('.');
    let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let ok = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase() || c == '_');
    ok(a) && ok(b)
}

struct Names {
    kinds: BTreeSet<&'static str>,
    methods: BTreeSet<&'static str>,
    orch: BTreeSet<String>,
    worker: BTreeSet<String>,
}

impl Names {
    fn new() -> Self {
        Self {
            kinds: kinds(),
            methods: methods(),
            orch: mcp_tools(Role::Orchestrator),
            worker: mcp_tools(Role::Worker),
        }
    }
}

/// 시나리오 값 하나를 돌며 이름을 확인한다. `bot`은 지금 보는 봇 규칙의 봇 이름.
fn walk(v: &Value, at: &str, bot: Option<&str>, n: &Names, bad: &mut Vec<String>) {
    match v {
        Value::Table(t) => {
            for (k, x) in t {
                let here = format!("{at}.{k}");
                match (k.as_str(), x) {
                    ("kind", Value::String(s))
                        if s.contains('.') && !n.kinds.contains(s.as_str()) =>
                    {
                        bad.push(format!("{here} = {s:?}: 등록된 종류가 아니다"));
                    }
                    ("on", Value::String(s)) if dotted(s) && !n.kinds.contains(s.as_str()) => {
                        bad.push(format!("{here} = {s:?}: 등록된 종류가 아니다"));
                    }
                    ("rpc", Value::String(s)) if !n.methods.contains(s.as_str()) => {
                        bad.push(format!("{here} = {s:?}: 등록된 메서드가 아니다"));
                    }
                    ("cli", Value::Array(a)) => {
                        if a.first().and_then(|x| x.as_str()) == Some("rpc") {
                            let m = a.get(1).and_then(|x| x.as_str()).unwrap_or("");
                            if !n.methods.contains(m) {
                                bad.push(format!("{here}[1] = {m:?}: 등록된 메서드가 아니다"));
                            }
                        }
                    }
                    ("mcp", Value::String(s)) => {
                        let ok = match bot {
                            Some("orchestrator") => n.orch.contains(s),
                            Some("worker") => n.worker.contains(s),
                            _ => n.orch.contains(s) || n.worker.contains(s),
                        };
                        if !ok {
                            bad.push(format!(
                                "{here} = {s:?}: {} MCP 도구가 아니다",
                                bot.unwrap_or("어느")
                            ));
                        }
                    }
                    ("wait" | "absent", Value::Table(w)) if !w.contains_key("kind") => {
                        bad.push(format!("{here}: kind 가 없다"));
                    }
                    _ => {}
                }
                // `[bots]` 바로 아래 키가 봇 이름이다.
                let next_bot = if at.ends_with(".bots") {
                    Some(k.as_str())
                } else {
                    bot
                };
                walk(x, &here, next_bot, n, bad);
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                walk(x, &format!("{at}[{i}]"), bot, n, bad);
            }
        }
        _ => {}
    }
}

/// 시나리오 파일 하나에서 걸린 곳.
fn check_scenario(text: &str, n: &Names) -> Vec<String> {
    let v: Value = match toml::from_str(text) {
        Ok(v) => v,
        Err(e) => return vec![format!("TOML 오류: {e}")],
    };
    let mut bad = Vec::new();
    walk(&v, "", None, n, &mut bad);
    bad
}

/// 도구 스크립트 한 줄에서 종류·메서드로 쓴 점 이름을 꺼낸다.
/// - `rpc <m>`, `rpc("<m>"`, `"method":"<m>"` → 메서드
/// - `"kind": "x"`, `["kind"]=="x"`(따옴표 앞 `\` 포함) → 종류
/// - 그 밖에 따옴표로 싼 `msg.`·`card.` 같은 등록 접두어 이름 → 종류나 메서드
///
/// 파일 이름(`server.json`, `agents.sh`)은 확장자로 거른다.
fn script_names(line: &str) -> Vec<(&'static str, String)> {
    const FILE_EXT: &[&str] = &[
        "json", "jsonl", "log", "sh", "py", "toml", "md", "ts", "txt", "sock", "db", "lock", "pid",
    ];
    let prefixes: BTreeSet<&str> = kind::ALL
        .iter()
        .map(|k| k.name)
        .chain(method::names())
        .chain(kind::TEST_ONLY.iter().copied())
        .filter_map(|s| s.split('.').next())
        .collect();
    let b = line.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'.' || c == b'-';
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !word(b[i]) || (i > 0 && word(b[i - 1])) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && word(b[i]) {
            i += 1;
        }
        let tok = line[start..i].trim_end_matches('.');
        if !dotted(tok) {
            continue;
        }
        let (head, ext) = tok.split_once('.').unwrap();
        if FILE_EXT.contains(&ext) {
            continue;
        }
        // 이름 앞쪽 글자(따옴표·공백·`\`·`:`·`=`·`(`·`[`·`]`를 걷어 낸다).
        let before =
            line[..start].trim_end_matches(['"', '\'', '\\', ' ', ':', '=', '(', '[', ']']);
        let what = if before.ends_with("rpc") || before.ends_with("method") {
            "method"
        } else if before.ends_with("kind") {
            "kind"
        } else if prefixes.contains(head) && start > 0 && matches!(b[start - 1], b'"' | b'\'') {
            "any"
        } else {
            continue;
        };
        out.push((what, tok.to_string()));
    }
    out
}

fn check_script(text: &str, n: &Names) -> Vec<String> {
    let mut bad = Vec::new();
    for (no, line) in text.lines().enumerate() {
        for (what, name) in script_names(line) {
            let ok = match what {
                "method" => n.methods.contains(name.as_str()),
                "kind" => n.kinds.contains(name.as_str()),
                _ => n.methods.contains(name.as_str()) || n.kinds.contains(name.as_str()),
            };
            if !ok {
                bad.push(format!("{}: {name:?}: 등록된 {what} 이름이 아니다", no + 1));
            }
        }
    }
    bad
}

fn files(dir: &Path, exts: &[&str]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| exts.contains(&x))
        })
        .collect();
    out.sort();
    out
}

#[test]
fn scenario_and_tool_names_are_registered() {
    let n = Names::new();
    assert!(n.orch.contains("card_add") && n.worker.contains("report"));
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut bad = Vec::new();
    let scenarios = files(&here.join("scenarios"), &["toml"]);
    assert!(!scenarios.is_empty());
    for f in &scenarios {
        let text = std::fs::read_to_string(f).unwrap();
        for b in check_scenario(&text, &n) {
            bad.push(format!("{}: {b}", f.display()));
        }
    }
    let tools = here.join("../../tools");
    let scripts = files(&tools, &["sh", "py"]);
    assert!(!scripts.is_empty());
    let mut seen = 0;
    for f in &scripts {
        let text = std::fs::read_to_string(f).unwrap();
        seen += text.lines().map(|l| script_names(l).len()).sum::<usize>();
        for b in check_script(&text, &n) {
            bad.push(format!("{}:{b}", f.display()));
        }
    }
    // 검사기가 아무것도 꺼내지 못하면 늘 통과하므로 하한을 둔다.
    assert!(seen >= 40, "도구 스크립트에서 이름을 {seen}개만 찾았다");
    assert!(bad.is_empty(), "등록부에 없는 이름:\n{}", bad.join("\n"));
}

/// 검사기 자신: 틀린 이름은 잡고, 파일 이름과 단계 종료 조건 `kind`는 넘긴다.
#[test]
fn checker_catches_and_skips() {
    let n = Names::new();
    let toml = r#"
[bots]
orchestrator = [ { on = "msg.report_dun", do = [ { mcp = "report" } ] } ]
worker = [ { on = "", do = [ { mcp = "report" }, { mcp = "no_such_tool" } ] } ]

[[step]]
rpc = "card.gett"
params = { kind = "msg.ask" }

[[step]]
cli = ["rpc", "events.apend"]

[[step]]
wait = { kind = "msg.asks" }

[[step]]
absent = { topic = "x" }

[[step]]
expect = { conditions = [ { kind = "command" } ] }
"#;
    let mut bad = check_scenario(toml, &n);
    bad.sort();
    let want = [
        ".bots.orchestrator[0].do[0].mcp",
        ".bots.orchestrator[0].on",
        ".bots.worker[0].do[1].mcp",
        ".step[0].rpc",
        ".step[1].cli[1]",
        ".step[2].wait.kind",
        ".step[3].absent: kind",
    ];
    assert_eq!(bad.len(), want.len(), "{bad:#?}");
    for (b, w) in bad.iter().zip(want) {
        assert!(b.starts_with(w), "{b} / {w}");
    }

    let sh = r#"
"$BIN" rpc card.advance "{\"card\":\"x\"}"
"$BIN" rpc card.advanc "{}"
SEQ=$("$BIN" rpc events.append "{\"topic\":\"t\",\"kind\":\"msg.aks\",\"body\":{}}")
cat .jadecode/server.json server.log agents.sh
printf '{"method":"card.append_events","params":{"kind":"msg.note"}}'
    if e["kind"]=="msg.report_dne": r="done"
    ("instance.startd", {"bot": "x"}),
    print("rpc fail", method)
"#;
    let bad = check_script(sh, &n);
    let got: Vec<&str> = bad.iter().map(|b| b.split(' ').nth(1).unwrap()).collect();
    assert_eq!(
        got,
        [
            "\"card.advanc\":",
            "\"msg.aks\":",
            "\"card.append_events\":",
            "\"msg.report_dne\":",
            "\"instance.startd\":",
        ],
        "{bad:#?}"
    );
}
