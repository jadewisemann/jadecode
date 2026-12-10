//! jadecode CLI — 서버 없이도 동작하는 최소 명령.
//!
//! ```text
//! jadecode init <dir> [--name <n>]
//! jadecode project add <name> [--repo <r>] [--repo-path <dir>]
//! jadecode card add <title> --project <p> [--path a,b,c] [--repo r:b] [--after <id>]...
//! jadecode card list [--project <p>]
//! jadecode card show <card>
//! jadecode card status <card> <status>
//! jadecode card next <card>
//! jadecode card approve <card> [note]
//! jadecode server [--root <ws>] [--socket <path>] [--port <p>] [--fsync batch] [--no-watch]
//! jadecode service install|uninstall|status|logs|list [--root <ws>]
//! jadecode tail [--topics a,b] [--limit 20]
//! jadecode check
//! ```

use anyhow::{anyhow, bail, Context, Result};
use jc_core::cli_args::{all_values, flag, has_flag};
use jc_core::names::{check_git_ref, check_segment};
use jc_core::proto::body::{CardStageChanged, CardStatusChanged, EventBody};
use jc_core::proto::method::m;
use jc_core::proto::params::{
    CardAddParams, CardAdvanceParams, CardApproveParams, CardRefParams, CardSetStatusParams,
    CardStageResult, CardWorktreeCleanupParams, CardsListParams, InstanceSendParams,
    InstanceStartParams, InstanceStopParams, NoParams, PermissionResolveParams, ProjectAddParams,
};
use jc_core::proto::status::default_path;
use jc_core::proto::{CardStatus, Role, Rpc, Source};
use jc_core::store::Fsync;
use jc_core::taskmd::RepoRef;
use jc_core::workspace::{CardEntry, Workspace};
use jc_core::NewCard;
use jc_rpc::{probe_alive, BlockingClient, Client, Endpoint, Timeout};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod remote;
mod service;
use service::already_running;

fn usage() -> &'static str {
    "jadecode <command>

  init <dir> [--name <n>]                워크스페이스 만들기
  project add <name> [--repo <r>] [--repo-path <dir>]  프로젝트 만들기(레포 폴더를 주면 카드마다 워크트리)
  card add <title> --project <p>         카드 만들기
       [--path a,b,c] [--repo r=branch] [--after <id>] [--parent <id>]
  card list [--project <p>]              카드 목록
  card show <card>                       카드 하나(파일 그대로)
  card status <card> <status>            상태 칸 쓰기
  card next <card>                       다음 단계로(서버가 단계 종료 조건을 확인한다)
  card approve <card> [note]             지금 단계를 사람이 승인(human 조건, 사람만)
  card gates <card>                      지금 단계의 종료 조건과 상태
  card cleanup <card> [--force]          카드 워크트리 정리(깨끗하고 푸시·병합된 것만. --force는 사람만)
  server [--root <ws>] [--socket <p>] [--port <p>]
                                         서버 띄우기(기본 .jadecode/jadecode.sock). 이미 돌면 물러난다(75)
  service install [--root <ws>]          이 워크스페이스 서버를 상주 서비스로(launchd·systemd)
  service uninstall|status [--root <ws>] 서비스 내리기 / 상태(지운 워크스페이스도 된다)
  service uninstall --id <id>            이름으로 내리기(service list에서 본 이름)
  service list                           설치된 jadecode 서비스(워크스페이스가 없는 것도)
  service logs [--root <ws>] [-n 50]     서비스 로그 끝(.jadecode/logs/server.log)
  remote enable [--addr <host:port>] [--url <https://…>] [--root <dir>]… [--no-service]
                                         원격 접속 켜기(이 컴퓨터에 하나, 기본 127.0.0.1:7391, 서비스로)
  remote disable | status                원격 접속 끄기 / 상태
  remote pair                            휴대폰 연결 코드와 QR(10분, 한 번만)
  remote devices | revoke <기기>          연결한 기기 / 지우기
  remote roots [add|remove <dir>]        원격으로 워크스페이스를 만들 수 있는 폴더
  remote serve                           게이트웨이를 이 터미널에서 띄우기
  tail [--topics a,b] [--limit n]        최근 이벤트
  check                                  일지·색인 전수 검사
  rpc <method> [json]                    서버에 JSON-RPC 한 번
                                         (--socket <p>: 이 소켓. --tcp: server.json의 TCP 주소·토큰.
                                          서버는 TCP 상대도 프로세스로 가른다)
  rpc-stream                             stdin의 JSON-RPC 줄을 한 연결로 보낸다
  bot list                               봇 목록
  bot add <name> --agent <a> [--model <m>]
                                         봇 추가(claude|opencode|omp|pi|codex|acp)
  bot add <name> --agent acp [--agent-name <이름>] [--env <변수>]... -- <실행 파일> [인자...]
                                         일반 ACP 에이전트 봇(`--` 뒤가 명령 argv, 셸을 거치지 않는다.
                                          --env는 서버 환경에서 넘길 변수 이름. codex·opencode·omp도
                                          `--` 뒤 명령으로 프리셋을 바꾼다)
  agents                                 지원 에이전트와 설치 여부(일반 ACP는 봇마다 한 줄)
  instance list                          인스턴스 목록
  instance start <bot> --project <p>     인스턴스 띄우기
       [--card <card>] [--role worker|orchestrator] [--model <m>] [--agent <a>]
  instance send <instance> <text>        인스턴스에 메시지
  instance stop <instance>               인스턴스 멈춤
  permission list                        사람 답을 기다리는 권한 요청
  permission allow <request_seq> [msg]   승인
  permission deny <request_seq> [msg]    거절
  policy                                 사람이 정한 값 보기
  top                                    보드(카드 목록)
  run [--ws <dir>] [--open]              앱용: 워크스페이스 준비 + 서버를 백그라운드로
                                         (이미 떠 있으면 그대로 쓴다. --open 이면 .app 열기)
  update [--check]                       최신 릴리즈로 제자리 업데이트(서명은 ad-hoc 재적용)
"
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("--version") | Some("-V") | Some("version") => {
            println!("jadecode {}", jc_core::version::VERSION);
            Ok(())
        }
        Some("init") => {
            let dir = args.get(1).context("init <dir>")?;
            let name = flag(&args, "--name").unwrap_or_else(|| {
                PathBuf::from(dir)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string()
            });
            let (ws, created) = Workspace::init(dir, &name)?;
            // 이 컴퓨터의 워크스페이스 목록에 넣는다(원격 접속이 보여 준다).
            jc_server::gateway::store::register_quiet(&ws.root);
            println!(
                "{} {}",
                if created {
                    "created"
                } else {
                    "exists (left as is)"
                },
                ws.root.display()
            );
            Ok(())
        }
        Some("project") => {
            let mut ws = open_ws()?;
            match args.get(1).map(|s| s.as_str()) {
                Some("add") => {
                    let name = args.get(2).context("project add <name>")?;
                    let repo = flag(&args, "--repo");
                    let repo_path = flag(&args, "--repo-path");
                    if let Some(c) = server_up(&ws, &args) {
                        let out = call::<m::ProjectAdd>(
                            &c,
                            &ProjectAddParams {
                                name: name.clone(),
                                repo_path: repo_path.clone(),
                                repo: repo.clone(),
                            },
                        )?;
                        println!("{}", ws.root.join(&out.path).display());
                        return Ok(());
                    }
                    if repo_path.is_some() {
                        bail!("--repo-path는 서버가 떠 있을 때 쓴다(jadecode server 또는 앱을 먼저 연다)");
                    }
                    let p = ws.add_project(name, repo.as_deref())?;
                    println!("{}", p.display());
                    Ok(())
                }
                _ => bail!(usage()),
            }
        }
        Some("card") => {
            let mut ws = open_ws()?;
            match args.get(1).map(|s| s.as_str()) {
                Some("add") => {
                    // 서버로 보내든 직접 쓰든 같은 값으로 만든다.
                    let card = card_add_args(&args)?;
                    if let Some(c) = server_up(&ws, &args) {
                        let out = call::<m::CardAdd>(&c, &card_add_params(&card))?;
                        println!("{}", ws.root.join(&out.path).display());
                        return Ok(());
                    }
                    let p = ws.add_card(card)?;
                    println!("{}", p.display());
                    Ok(())
                }
                Some("list") => {
                    let project = flag(&args, "--project");
                    for c in ws.cards()? {
                        if let Some(p) = &project {
                            if !c.rel.starts_with(&format!("work/{p}/")) {
                                continue;
                            }
                        }
                        println!(
                            "{}\t{}\t{}\t{}\t{}",
                            c.state.front.id,
                            c.state.front.stage,
                            c.state.front.status,
                            c.rel,
                            c.state.front.title
                        );
                    }
                    Ok(())
                }
                Some("show") => {
                    let needle = args.get(2).context("card show <card>")?;
                    let c = ws.find_card(needle)?;
                    print!(
                        "{}",
                        std::fs::read_to_string(ws.root.join(&c.rel).join("task.md"))?
                    );
                    Ok(())
                }
                Some("status") => {
                    let needle = args.get(2).context("card status <card> <status>")?;
                    let status = args.get(3).context("card status <card> <status>")?;
                    let st = check_status(status)?;
                    let c = ws.find_card(needle)?;
                    if let Some(cl) = server_up(&ws, &args) {
                        let out = call::<m::CardSetStatus>(
                            &cl,
                            &CardSetStatusParams {
                                card: c.rel.clone(),
                                status: status.clone(),
                            },
                        )?;
                        println!("{}\t{}", c.rel, first_seq(&out.seqs));
                        return Ok(());
                    }
                    let mut store = ws.store()?;
                    let mut front = c.state.front.clone();
                    front.status = st.as_str().into();
                    let seqs = store.set_front(
                        &c.rel,
                        &front,
                        CardStatusChanged::KIND,
                        status_changed_body(&c.state.front.status, st),
                    )?;
                    println!("{}\t{}", c.rel, seqs.last().copied().unwrap_or(0));
                    Ok(())
                }
                Some("next") => {
                    let needle = args.get(2).context("card next <card>")?;
                    let c = ws.find_card(needle)?;
                    let Some(next) = c.state.front.next_stage() else {
                        bail!("card at end of path ({})", c.state.front.stage);
                    };
                    if let Some(cl) = server_up(&ws, &args) {
                        let out = card_next_online(&cl, &c)?;
                        println!("{}\t{}\t{}", c.rel, out.stage, first_seq(&out.seqs));
                        return Ok(());
                    }
                    let seq = offline_next(&ws, &c)?;
                    println!("{}\t{}\t{seq}", c.rel, next);
                    Ok(())
                }
                // 사람 승인과 조건 보기는 서버가 있어야 한다(승인은 서버만 기록한다).
                Some("approve") | Some("gates") => {
                    let needle = args.get(2).context("card approve|gates <card>")?;
                    let c = ws.find_card(needle)?;
                    let cl = server_up(&ws, &args).context("서버가 떠 있지 않다")?;
                    let out = if args[1] == "approve" {
                        let note = text_from(&args, 3);
                        let r = call::<m::CardApprove>(
                            &cl,
                            &CardApproveParams {
                                card: c.rel.clone(),
                                note: Some(note),
                                remote: None,
                            },
                        )?;
                        serde_json::to_value(r)?
                    } else {
                        // 서버 답을 그대로 찍는다(모르는 칸도 버리지 않는다).
                        call_raw::<m::CardExitStatus>(
                            &cl,
                            &CardRefParams {
                                card: c.rel.clone(),
                            },
                        )?
                    };
                    println!("{}", serde_json::to_string_pretty(&out)?);
                    Ok(())
                }
                // 워크트리 정리도 서버가 한다(지운 것·남긴 이유를 일지에 남긴다).
                Some("cleanup") => {
                    let needle = args.get(2).context("card cleanup <card> [--force]")?;
                    let c = ws.find_card(needle)?;
                    let cl = server_up(&ws, &args).context("서버가 떠 있지 않다")?;
                    let out = call_raw::<m::CardWorktreeCleanup>(
                        &cl,
                        &CardWorktreeCleanupParams {
                            card: c.rel.clone(),
                            force: has_flag(&args, "--force").then_some(true),
                        },
                    )?;
                    println!("{}", serde_json::to_string_pretty(&out)?);
                    Ok(())
                }
                _ => bail!(usage()),
            }
        }
        // 자체 업데이트: GitHub 최신 릴리즈를 받아 현재 실행 파일들을 갈아 끼운다.
        // 브라우저로 매번 내려받아 Gatekeeper 를 다시 겪지 않게 하는 것이 목적이다.
        Some("update") => {
            let check_only = has_flag(&args, "--check");
            // 내려받기는 curl 이라 런타임이 필요 없다.
            (move || {
                let cur = jc_core::version::VERSION;
                let tag = match fetch_latest_tag() {
                    Ok(t) => t,
                    Err(e) => anyhow::bail!("최신 버전을 확인할 수 없다: {e}"),
                };
                let latest = tag.trim_start_matches('v');
                println!("현재: {cur}   최신: {latest}");
                if !jc_core::version::is_newer(latest, cur) {
                    println!("이미 최신이다.");
                    return Ok::<(), anyhow::Error>(());
                }
                if check_only {
                    println!("업데이트 가능: {tag}");
                    return Ok(());
                }
                let plat = platform_tag()?;
                let dir = format!("jadecode-{tag}-{plat}");
                let base =
                    format!("https://github.com/jadewisemann/jadecode/releases/download/{tag}");
                // 다른 사용자가 미리 만들어 둘 수 없게 새 폴더를 0700 으로 배타 생성한다.
                let guard = TempDir(make_private_dir(&std::env::temp_dir(), "jc-update")?);
                let tmp = guard.0.as_path();
                println!("내려받는 중: {dir}.tar.gz");
                download(&format!("{base}/{dir}.tar.gz"), &tmp.join("a.tgz"))?;
                // 체크섬은 반드시 검증한다(없거나 깨졌으면 갈아 끼우지 않는다).
                let sha_url = format!("{base}/{dir}.tar.gz.sha256");
                download(&sha_url, &tmp.join("a.sha")).context("체크섬 파일을 받을 수 없다")?;
                let expected = parse_sha256(&std::fs::read_to_string(tmp.join("a.sha"))?)?;
                let actual = jc_core::index::sha_file(&tmp.join("a.tgz"))?;
                if !actual.eq_ignore_ascii_case(&expected) {
                    anyhow::bail!("체크섬 불일치: 받은 파일이 손상됐다");
                }
                println!("체크섬 OK");
                // 풀기
                let st = std::process::Command::new("tar")
                    .arg("-xzf")
                    .arg(tmp.join("a.tgz"))
                    .arg("-C")
                    .arg(tmp)
                    .status()?;
                if !st.success() {
                    anyhow::bail!("압축 해제 실패");
                }
                let src = tmp.join(&dir);
                // 갈아 끼우기: 현재 실행 파일이 있는 폴더에 둔다.
                let exe = std::env::current_exe()?;
                let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
                let bindir = exe
                    .parent()
                    .unwrap_or(std::path::Path::new("/usr/local/bin"))
                    .to_path_buf();
                let replaced = install_binaries(&src, &bindir, UPDATE_BINARIES)?;
                for d in &replaced {
                    println!("갱신: {}", d.display());
                }
                println!("{}개 갱신 완료. 다음 실행부터 새 버전이다.", replaced.len());

                // 맥 앱이 있으면 번들도 교체하고 ad-hoc 서명을 다시 붙인다(tmp 를 지우기 전에).
                #[cfg(target_os = "macos")]
                {
                    let app = std::env::var("JADECODE_APP")
                        .unwrap_or_else(|_| "/Applications/jadecode.app".into());
                    let app = PathBuf::from(app);
                    let new_app = src.join("jadecode.app");
                    if new_app.is_dir() && app.is_dir() {
                        update_mac_app(&new_app, &app)?;
                        println!("앱 갱신: {}", app.display());
                    }
                }
                Ok(())
            })()
        }
        // 앱이 부르는 경로: 워크스페이스 확인 → 서버가 없으면 띄운다 → (선택) 앱 열기.
        // 사용자가 터미널을 열 필요가 없게 하는 것이 목적이다.
        Some("run") => {
            let ws_dir = flag(&args, "--ws").map(PathBuf::from).unwrap_or_else(|| {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
                PathBuf::from(home).join("jc/work")
            });
            // 1) 워크스페이스
            if !ws_dir.join("jadecode.toml").exists() {
                std::fs::create_dir_all(&ws_dir)?;
                let name = ws_dir
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                Workspace::init(&ws_dir, &name)?;
                println!("워크스페이스 생성: {}", ws_dir.display());
            }
            let ws = Workspace::open(&ws_dir)?;
            let sock = default_socket(&ws.root);

            // 2) 서버가 이미 도는가
            // 다른 클라이언트가 붙는 곳(server.json 등)을 본다.
            let found = Endpoint::discover(&ws.root);
            if probe_alive(&found) {
                println!("서버가 이미 실행 중: {found}");
            } else {
                // 자기 자신을 다시 불러 서버를 백그라운드로 띄운다(앱이 죽어도 서버는 남는다).
                let exe = std::env::current_exe()?;
                println!("서버 시작: {}", sock.display());
                let child = server_command(&exe, &sock, &ws.root).spawn()?;
                println!("서버 pid: {}", child.id());
                // 소켓이 생길 때까지 잠깐 기다린다(앱이 바로 붙을 수 있게).
                for _ in 0..150 {
                    if sock.exists() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }

            // 3) 앱 열기(맥). --open 이 있거나 JADECODE_OPEN=1 일 때.
            if has_flag(&args, "--open")
                || std::env::var("JADECODE_OPEN").ok().as_deref() == Some("1")
            {
                #[cfg(target_os = "macos")]
                {
                    let app = std::env::var("JADECODE_APP")
                        .unwrap_or_else(|_| "/Applications/jadecode.app".into());
                    if std::path::Path::new(&app).is_dir() {
                        let _ = std::process::Command::new("open").arg(&app).status();
                        println!("앱 열기: {app}");
                    } else {
                        println!(
                            "앱이 없다: {app} (브라우저에서 설치했으면 Applications 로 옮겨라)"
                        );
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    println!("앱 자동 열기는 macOS 에서만 된다: jadecode-client 를 직접 실행하라");
                }
            }
            println!("워크스페이스: {}", ws.root.display());
            Ok(())
        }
        Some("server") => {
            let ws = match flag(&args, "--root") {
                Some(r) => open_root(Path::new(&r))?,
                None => open_ws()?,
            };
            let fsync = flag(&args, "--fsync")
                .map(|s| s.parse::<Fsync>())
                .transpose()?
                .unwrap_or(Fsync::Batch);
            // 서비스 유닛이 넣어 준 이름(앱이 상주 서버인지 알아본다). 자식이 물려받지 않게 환경에서 지운다.
            let service = jc_server::service::take_service_env();
            if service.is_some() {
                // 서비스 출력은 로그 파일로 간다. 너무 커졌으면 뜰 때 넘긴다.
                let log = ws.root.join(jc_server::service::LOG_FILE);
                if let Err(e) =
                    jc_server::service::rotate_log(&log, jc_server::service::LOG_MAX_BYTES)
                {
                    eprintln!("로그를 넘기지 못했다: {e:#}");
                }
            }
            let config = jc_server::ServerConfig {
                fsync,
                watch: !has_flag(&args, "--no-watch"),
                service,
                ..Default::default()
            };
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            let bind = match flag(&args, "--port") {
                Some(port) => jc_server::server::Bind::Tcp("127.0.0.1".into(), port.parse()?),
                None => jc_server::server::Bind::Unix(
                    flag(&args, "--socket")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| default_socket(&ws.root)),
                ),
            };
            let r = rt.block_on(jc_server::serve(ws.root.clone(), bind, config, |b| {
                println!("{}", b.endpoint())
            }));
            if let Err(e) = &r {
                if e.downcast_ref::<jc_core::store::WriterLocked>().is_some() {
                    // 같은 워크스페이스에 서버는 하나다. 먼저 돌던 서버는 건드리지 않고 물러난다.
                    eprintln!("{}", already_running(&ws.root));
                    std::process::exit(jc_server::service::EXIT_LOCKED);
                }
            }
            r
        }
        Some("service") => service::run(&args),
        Some("remote") => remote::run(&args),
        Some("tail") => {
            let ws = open_ws()?;
            let topics: Vec<String> = flag(&args, "--topics")
                .map(|s| s.split(',').map(|x| x.trim().to_string()).collect())
                .unwrap_or_default();
            let limit: u64 = flag(&args, "--limit")
                .and_then(|s| s.parse().ok())
                .unwrap_or(20);
            let evs = jc_core::store::read_tail(&ws.root, &topics, limit)?;
            for e in evs {
                println!("{}", serde_json::to_string(&e)?);
            }
            Ok(())
        }
        Some("bot") => {
            let ws = open_ws()?;
            if args.get(1).map(|s| s.as_str()) == Some("add") {
                // `--` 뒤는 ACP 에이전트 명령(argv)이다. 플래그는 그 앞에서만 읽는다.
                let (args, command) = match args.iter().position(|a| a == "--") {
                    Some(i) => (args[..i].to_vec(), args[i + 1..].to_vec()),
                    None => (args.clone(), vec![]),
                };
                let name = args.get(2).context("bot add <name> --agent <a>")?;
                let agent =
                    flag(&args, "--agent").context("--agent claude|opencode|omp|pi|codex|acp")?;
                let model = flag(&args, "--model");
                let mut spec = jc_driver::spec::BotSpec::placeholder();
                spec.name = name.clone();
                spec.agent = agent.clone();
                spec.command = command;
                spec.env = all_values(&args, "--env");
                spec.agent_name = flag(&args, "--agent-name");
                let kind = jc_driver::AgentKind::parse(&agent)?;
                jc_driver::agent::check_bot(kind, &spec, std::env::var_os("PATH"))?;
                let dir = ws.root.join("bots").join(name);
                if dir.exists() {
                    bail!("bot exists: {name}");
                }
                std::fs::create_dir_all(dir.join("memory"))?;
                let mut toml =
                    format!("name = \"{name}\"\ntitle = \"{name}\"\nagent = \"{agent}\"\n",);
                if let Some(m) = &model {
                    toml.push_str(&format!("model = \"{m}\"\n"));
                }
                // JSON 문자열 표기는 TOML 기본 문자열로도 맞다.
                let list = |v: &[String]| -> Result<String> {
                    let items: Vec<String> = v
                        .iter()
                        .map(serde_json::to_string)
                        .collect::<Result<_, _>>()?;
                    Ok(format!("[{}]", items.join(", ")))
                };
                if let Some(n) = &spec.agent_name {
                    toml.push_str(&format!("agent_name = {}\n", serde_json::to_string(n)?));
                }
                if !spec.command.is_empty() {
                    toml.push_str(&format!("command = {}\n", list(&spec.command)?));
                }
                if !spec.env.is_empty() {
                    toml.push_str(&format!("env = {}\n", list(&spec.env)?));
                }
                toml.push_str("instructions = \"instructions.md\"\npolicy = \"default\"\nallowed_skills = []\n");
                std::fs::write(dir.join("bot.toml"), toml)?;
                std::fs::write(
                    dir.join("instructions.md"),
                    format!("# {name}\n\n너는 jadecode의 {name} 봇이다.\n\n- 카드 폴더의 task.md를 읽고 단계 목표를 수행한다.\n- 끝나면 report(status=done|progress|blocked, summary)를 부른다.\n- 사람 승인이 필요한 일은 propose로 올린다.\n"),
                )?;
                println!("{}", dir.display());
                return Ok(());
            }
            let out = call::<m::BotsList>(&client(&ws.root, &args), &NoParams {})?;
            for b in out["bots"].as_array().cloned().unwrap_or_default() {
                println!(
                    "{}\t{}\t{}\t{}\t{}\t{}",
                    b["name"].as_str().unwrap_or(""),
                    b["agent"].as_str().unwrap_or(""),
                    b["title"].as_str().unwrap_or(""),
                    b["model"].as_str().unwrap_or("-"),
                    b["policy"].as_str().unwrap_or(""),
                    b["error"].as_str().unwrap_or(""),
                );
            }
            Ok(())
        }
        Some("agents") => {
            let ws = open_ws()?;
            let out = call::<m::AgentsList>(&client(&ws.root, &args), &NoParams {})?;
            println!(
                "{:<10} {:<20} {:<8} {:<8} {:<10} version",
                "agent", "protocol", "ready", "mcp", "client-fs"
            );
            for a in out["agents"].as_array().cloned().unwrap_or_default() {
                // 일반 ACP는 봇마다 한 줄이다: `acp:<봇>`, 버전 대신 명령.
                let agent = match a["bot"].as_str() {
                    Some(b) => format!("{}:{b}", a["agent"].as_str().unwrap_or("")),
                    None => a["agent"].as_str().unwrap_or("").to_string(),
                };
                let version = match a["command"].as_array() {
                    Some(c) => c
                        .iter()
                        .filter_map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                    None => a["version"].as_str().unwrap_or("").to_string(),
                };
                println!(
                    "{:<10} {:<20} {:<8} {:<8} {:<10} {}",
                    agent,
                    a["protocol"].as_str().unwrap_or(""),
                    if a["available"].as_bool().unwrap_or(false) {
                        "yes"
                    } else {
                        "NO"
                    },
                    if a["supports_mcp"].as_bool().unwrap_or(false) {
                        "yes"
                    } else {
                        "no"
                    },
                    if a["client_writes_files"].as_bool().unwrap_or(false) {
                        "client"
                    } else {
                        "agent"
                    },
                    version,
                );
            }
            Ok(())
        }
        Some("policy") => {
            let ws = open_ws()?;
            let out = call::<m::PolicyGet>(&client(&ws.root, &args), &NoParams {})?;
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        Some("top") => {
            let ws = open_ws()?;
            let cards =
                call::<m::CardsList>(&client(&ws.root, &args), &CardsListParams::default())?.cards;
            // 단계별로 묶어 보드처럼 보여 준다.
            let mut by_stage: std::collections::BTreeMap<String, Vec<Value>> = Default::default();
            for c in cards {
                by_stage
                    .entry(c["stage"].as_str().unwrap_or("-").to_string())
                    .or_default()
                    .push(c);
            }
            for (stage, cs) in by_stage {
                println!("[{stage}]");
                for c in cs {
                    println!(
                        "  {}  {}  {} ({})",
                        c["status"].as_str().unwrap_or(""),
                        c["title"].as_str().unwrap_or(""),
                        c["id"].as_str().unwrap_or(""),
                        c["project"].as_str().unwrap_or("")
                    );
                }
            }
            Ok(())
        }
        Some("instance") => {
            let ws = open_ws()?;
            let cl = client(&ws.root, &args);
            match args.get(1).map(|s| s.as_str()) {
                Some("list") => {
                    let out = call::<m::InstancesList>(&cl, &NoParams {})?;
                    for i in out["instances"].as_array().cloned().unwrap_or_default() {
                        println!(
                            "{}\t{}\t{}\t{}\t{}\tturns={}\tpid={}",
                            i["id"].as_str().unwrap_or(""),
                            i["role"].as_str().unwrap_or(""),
                            i["state"].as_str().unwrap_or(""),
                            i["bot"].as_str().unwrap_or(""),
                            i["card"].as_str().or(i["project"].as_str()).unwrap_or(""),
                            i["turns"].as_u64().unwrap_or(0),
                            i["pid"].as_u64().unwrap_or(0),
                        );
                    }
                    Ok(())
                }
                Some("start") => {
                    let bot = args.get(2).context("instance start <bot> --project <p>")?;
                    let project = flag(&args, "--project").context("--project <p>")?;
                    // 모르는 역할은 서버처럼 워커로 읽는다.
                    let role = match flag(&args, "--role") {
                        Some(r) => Role::parse(&r),
                        None if bot == "orchestrator" => Role::Orchestrator,
                        None => Role::Worker,
                    };
                    let params = InstanceStartParams {
                        role: Some(role),
                        project,
                        bot: Some(bot.clone()),
                        card: flag(&args, "--card"),
                        model: flag(&args, "--model"),
                        agent: flag(&args, "--agent"),
                        id: flag(&args, "--id"),
                    };
                    let out = call::<m::InstanceStart>(&cl, &params)?;
                    println!("{}", serde_json::to_string_pretty(&out)?);
                    Ok(())
                }
                Some("send") => {
                    let inst = args.get(2).context("instance send <instance> <text>")?;
                    let text = text_from(&args, 3);
                    if text.trim().is_empty() {
                        bail!("text required");
                    }
                    let out = call::<m::InstanceSend>(
                        &cl,
                        &InstanceSendParams {
                            instance: inst.clone(),
                            text,
                            from: None,
                            remote: None,
                        },
                    )?;
                    println!("{}", serde_json::to_value(out)?);
                    Ok(())
                }
                Some("stop") => {
                    let inst = args.get(2).context("instance stop <instance>")?;
                    let out = call::<m::InstanceStop>(
                        &cl,
                        &InstanceStopParams {
                            instance: inst.clone(),
                        },
                    )?;
                    println!("{}", serde_json::to_value(out)?);
                    Ok(())
                }
                _ => bail!(usage()),
            }
        }
        Some("permission") => {
            let ws = open_ws()?;
            match args.get(1).map(|s| s.as_str()) {
                Some("list") => {
                    // 서버가 돌면 RPC로 묻는다(쓰기 프로세스는 서버 하나).
                    // RPC가 실패하면(옛 서버 등) 색인을 직접 읽는다.
                    let rpc = server_up(&ws, &args)
                        .map(|cl| call::<m::PermissionsPending>(&cl, &NoParams {}));
                    let open = match rpc {
                        Some(Ok(page)) => page.events,
                        _ => pending_permissions(&ws.root)?,
                    };
                    if open.is_empty() {
                        println!("(대기 중인 권한 요청 없음)");
                    }
                    for e in open {
                        println!(
                            "{}\t{}\t{}\t{}",
                            e["seq"].as_u64().unwrap_or(0),
                            e["body"]["instance"].as_str().unwrap_or(""),
                            e["body"]["tool"].as_str().unwrap_or(""),
                            serde_json::to_string(&e["body"]["input"]).unwrap_or_default()
                        );
                    }
                    Ok(())
                }
                Some("allow") | Some("deny") => {
                    let allow = args[1] == "allow";
                    let seq: u64 = args
                        .get(2)
                        .context("permission allow|deny <request_seq> [msg]")?
                        .parse()?;
                    let msg = text_from(&args, 3);
                    let msg = if msg.trim().is_empty() {
                        if allow {
                            "사람이 승인함".to_string()
                        } else {
                            "사람이 거절함".to_string()
                        }
                    } else {
                        msg
                    };
                    let out = call::<m::PermissionResolve>(
                        &client(&ws.root, &args),
                        &PermissionResolveParams {
                            request_seq: seq,
                            allow,
                            message: Some(msg),
                            remote: None,
                        },
                    )?;
                    println!("{}", serde_json::to_value(out)?);
                    Ok(())
                }
                _ => bail!(usage()),
            }
        }
        Some("check") => {
            let ws = open_ws()?;
            let r = jc_core::store::full_check(&ws.root)?;
            println!("{}", serde_json::to_string_pretty(&r)?);
            if !r.ok {
                std::process::exit(1);
            }
            Ok(())
        }
        Some("rpc") => {
            let ws = open_ws()?;
            let env = std::env::var(jc_rpc::TIMEOUT_ENV).ok();
            let (frame, code) = rpc_command(&ws.root, &args, env.as_deref())?;
            println!("{frame}");
            // 오류 응답이면 실패 종료 코드로 알린다(스크립트가 `&&`로 이어 쓸 수 있게).
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        // stdin의 JSON-RPC 줄을 한 연결로 보내고 응답을 그대로 찍는다(스크립트·부하 시험용).
        Some("rpc-stream") => {
            let ws = open_ws()?;
            let mut lines: Vec<String> = vec![];
            {
                use std::io::BufRead;
                for line in std::io::stdin().lock().lines() {
                    let line = line?;
                    if !line.trim().is_empty() {
                        lines.push(line);
                    }
                }
            }
            let wait_all = !has_flag(&args, "--no-wait");
            let env = std::env::var(jc_rpc::TIMEOUT_ENV).ok();
            let n = lines.len();
            let got = rpc_stream(
                &endpoint(&ws.root, &args),
                &lines,
                env.as_deref(),
                wait_all,
                &mut std::io::stdout().lock(),
            )?;
            if wait_all && got < n {
                bail!("응답 {got}/{n}개만 받았다(연결 끊김 또는 시간 초과)");
            }
            Ok(())
        }
        _ => bail!(usage()),
    }
}

/// `card add <title> --project <p> [--path a,b] [--repo r=branch].. [--base b] [--after id].. [--parent id]`.
/// 서버 경로와 오프라인 경로가 함께 쓴다. `--base`가 없으면 서버 `card.add`처럼 빈 값이다.
/// 레포·브랜치·기준은 여기서 검사한다(프로젝트 이름은 `add_card`·서버가 검사한다).
fn card_add_args(args: &[String]) -> Result<NewCard> {
    let title = args.get(2).context("card add <title>")?;
    let project = flag(args, "--project").context("--project <p>")?;
    let path: Vec<String> = flag(args, "--path")
        .map(|s| s.split(',').map(|x| x.trim().to_string()).collect())
        .unwrap_or_else(default_path);
    let base = flag(args, "--base").unwrap_or_default();
    check_git_ref("base", &base)?;
    let mut repos: Vec<RepoRef> = vec![];
    for s in all_values(args, "--repo") {
        let (repo, branch) = s.split_once('=').unwrap_or((s.as_str(), ""));
        check_segment("repo", repo)?;
        check_git_ref("branch", branch)?;
        repos.push(RepoRef {
            repo: repo.to_string(),
            branch: branch.to_string(),
            base: base.clone(),
        });
    }
    Ok(NewCard {
        project,
        title: title.clone(),
        path,
        repos,
        depends_on: all_values(args, "--after"),
        parent: flag(args, "--parent"),
        body: None,
    })
}

/// `rpc <method> [json] [--socket <p>] [--tcp]`의 메서드와 인자. 인자 JSON이 없으면 `{}`.
/// 플래그는 값까지 먼저 빼고 남은 것만 위치 인자로 본다(`--socket`을 JSON으로 읽지 않게).
fn rpc_args(args: &[String]) -> Result<(String, Value)> {
    const USAGE: &str = "rpc <method> [json] [--socket <path>] [--tcp]";
    let mut pos: Vec<&str> = vec![];
    let mut rest = args.iter().skip(1);
    while let Some(a) = rest.next() {
        if a == "--socket" {
            rest.next().context(USAGE)?;
            continue;
        }
        if a == "--tcp" {
            continue;
        }
        pos.push(a);
    }
    let method = pos.first().context(USAGE)?;
    let params = match pos.get(1) {
        Some(s) => {
            serde_json::from_str(s).with_context(|| format!("인자 JSON을 읽을 수 없다: {s}"))?
        }
        None => json!({}),
    };
    if pos.len() > 2 {
        bail!("{USAGE}: 남는 인자 {:?}", &pos[2..]);
    }
    Ok((method.to_string(), params))
}

/// `run`이 백그라운드로 띄우는 서버 명령. 입출력은 닫는다.
fn server_command(exe: &Path, sock: &Path, root: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("server").arg("--socket").arg(sock);
    cmd.env("JADECODE_WORKSPACE", root);
    // 부모의 Claude 세션 변수를 물려주지 않는다(인스턴스 격리와 같은 목록).
    jc_driver::sys::scrub_session_env(&mut cmd);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd
}

/// `card.add` 인자(예전과 같은 칸).
fn card_add_params(c: &NewCard) -> CardAddParams {
    CardAddParams {
        project: c.project.clone(),
        title: c.title.clone(),
        path: Some(c.path.clone()),
        repos: Some(c.repos.clone()),
        depends_on: Some(c.depends_on.clone()),
        parent: c.parent.clone(),
        body: None,
        remote: None,
    }
}

/// 서버 없이 다음 단계로 옮긴다. 마지막 seq를 돌려준다.
/// 지금 단계에 종료 조건(`policy/stages.toml`)이 있으면 옮기지 않는다.
/// 조건 확인(명령 실행·보고·승인)은 서버만 하므로, 여기서 옮기면 관문을 건너뛴다.
fn offline_next(ws: &Workspace, c: &CardEntry) -> Result<u64> {
    let front = &c.state.front;
    let Some(next) = front.next_stage() else {
        bail!("card at end of path ({})", front.stage);
    };
    let project = jc_core::topic::project_of_rel(&c.rel);
    let conds = jc_server::stages::load(&ws.root, project, &front.stage)
        .map_err(|e| anyhow!("{e} (단계 종료 조건을 읽을 수 없어 옮기지 않았다)"))?;
    if !conds.is_empty() {
        let list: Vec<String> = conds.iter().map(|c| c.describe()).collect();
        bail!(
            "단계 {}에 종료 조건이 있다({}). 서버 없이는 확인할 수 없어 옮기지 않았다. \
             서버를 띄우고(jadecode server) 다시 하라",
            front.stage,
            list.join(", ")
        );
    }
    let mut to = front.clone();
    to.path_index += 1;
    to.stage = next.to_string();
    to.status = CardStatus::Idle.as_str().into();
    let mut store = ws.store()?;
    let seqs = store.set_front(
        &c.rel,
        &to,
        CardStageChanged::KIND,
        stage_changed_body(&front.stage, next),
    )?;
    Ok(seqs.last().copied().unwrap_or(0))
}

/// 상태 칸 값 검사. 서버 `card.set_status`와 같은 목록(`CardStatus`)을 쓴다.
fn check_status(status: &str) -> Result<CardStatus> {
    CardStatus::parse(status).ok_or_else(|| {
        let names: Vec<&str> = CardStatus::ALL.iter().map(|s| s.as_str()).collect();
        anyhow!("status must be one of {names:?}")
    })
}

/// 오프라인 `card status`가 남기는 본문(서버와 같은 모양, `source: cli`).
fn status_changed_body(from: &str, to: CardStatus) -> Value {
    serde_json::to_value(CardStatusChanged {
        from: from.to_string(),
        to: to.as_str().to_string(),
        source: Some(Source::Cli),
    })
    .expect("body serializes")
}

/// 오프라인 `card next`가 남기는 본문.
fn stage_changed_body(from: &str, to: &str) -> Value {
    serde_json::to_value(CardStageChanged {
        from: from.to_string(),
        to: to.to_string(),
        source: Source::Cli,
    })
    .expect("body serializes")
}

/// `--root <ws>`로 준 워크스페이스. 워크스페이스가 아니면 거절한다(서비스 유닛이 부르는 길).
fn open_root(root: &Path) -> Result<Workspace> {
    if !root.join("jadecode.toml").is_file() {
        bail!(
            "jadecode 워크스페이스가 아니다(jadecode.toml 없음): {}",
            root.display()
        );
    }
    Workspace::open(root)
}

fn open_ws() -> Result<Workspace> {
    let dir = std::env::var("JADECODE_WORKSPACE")
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir()?);
    // 위로 올라가며 워크스페이스를 찾는다. 없으면 시작 폴더를 연다(예전처럼).
    let root = jc_core::workspace::find_root(&dir).unwrap_or(dir);
    Workspace::open(&root)
}

/// 사람 답을 기다리는 권한 요청(오프라인: 색인을 직접 읽는다).
fn pending_permissions(root: &Path) -> Result<Vec<Value>> {
    let conn = jc_core::index::open_index_ro(root)?;
    jc_core::index::pending_permissions(&conn)
}

/// `i`번째부터의 자유 글(승인 메모·메시지). 연결 플래그(`--socket <p>`, `--tcp`)는 빼고 잇는다
/// (예전에는 `permission allow 5 --socket x`의 메시지가 `--socket x`가 됐다).
fn text_from(args: &[String], i: usize) -> String {
    let mut out: Vec<&str> = vec![];
    let mut rest = args.iter().skip(i);
    while let Some(a) = rest.next() {
        if a == "--socket" {
            rest.next();
            continue;
        }
        if a == "--tcp" {
            continue;
        }
        out.push(a);
    }
    out.join(" ")
}

/// 서버 주소: `--socket`이 있으면 그 소켓. 없으면 다른 클라이언트와 같은 차례로 찾는다
/// (`JADECODE_SOCKET`, `.jadecode/server.json`의 소켓, 기본 소켓).
///
/// `server.json`의 TCP 주소 + 토큰은 `--tcp`를 줄 때만 쓴다. 예전 서버는 TCP 연결을 모두 사람으로 봐서,
/// 저절로 쓰면 서버가 띄운 에이전트의 `jadecode permission allow`·`card approve`가 사람 일로 통했다(기준 C2).
/// 지금 서버는 TCP 상대도 프로세스로 가르지만(`jc-server` caller.rs) 두 겹으로 막으려고 그대로 둔다.
/// 없으면 예전처럼 기본 소켓으로 간다.
fn endpoint(root: &Path, args: &[String]) -> Endpoint {
    if let Some(p) = flag(args, "--socket") {
        return Endpoint::unix(p);
    }
    match Endpoint::discover(root) {
        Endpoint::Tcp { .. } if !has_flag(args, "--tcp") => Endpoint::Unix(default_socket(root)),
        ep => ep,
    }
}

fn client(root: &Path, args: &[String]) -> BlockingClient {
    BlockingClient::new(endpoint(root, args))
}

/// 형이 정해진 호출 하나. 서버 거절은 `코드: 메시지 (이유)` 한 줄이다.
fn call<P: Rpc>(c: &BlockingClient, params: &P::Params) -> Result<P::Result> {
    c.call_typed::<P>(params).map_err(|e| anyhow!("{e}"))
}

/// 같은 호출이지만 결과를 형에 맞추지 않고 JSON 그대로 돌려준다(출력용).
fn call_raw<P: Rpc>(c: &BlockingClient, params: &P::Params) -> Result<Value> {
    c.call(P::METHOD.name(), serde_json::to_value(params)?)
        .map_err(|e| anyhow!("{e}"))
}

/// 첫 seq(없으면 0). 예전 출력과 같다.
fn first_seq(seqs: &[u64]) -> u64 {
    seqs.first().copied().unwrap_or(0)
}

/// 서버로 다음 단계에 옮긴다. 읽은 단계를 `expect_stage`로 보내서, 그사이 다른 쪽이
/// 카드를 옮겼으면 한 단계 더 가지 않고 `stale`로 거절받는다.
fn card_next_online(c: &BlockingClient, card: &CardEntry) -> Result<CardStageResult> {
    call::<m::CardAdvance>(
        c,
        &CardAdvanceParams {
            card: card.rel.clone(),
            to: None,
            expect_stage: Some(card.state.front.stage.clone()),
        },
    )
}

/// RPC 대기 한도. `env`는 `JADECODE_RPC_TIMEOUT` 값(초, 0이면 끝없이).
/// 분명히 정했으면 그 값이 늘 이긴다(pi가 호출마다 정한다). 없을 때만 메서드 표를 따른다
/// (`permission.request`는 사람 답을 기다려 1560초, 바깥 서비스는 300초, 나머지 30초).
fn rpc_timeout(method: &str, env: Option<&str>) -> Timeout {
    Timeout::for_method_with(env, method)
}

/// `rpc <method> [json]`: 응답 프레임 글자 그대로와 종료 코드(오류 응답이면 1).
fn rpc_command(root: &Path, args: &[String], env_timeout: Option<&str>) -> Result<(String, i32)> {
    let (method, params) = rpc_args(args)?;
    let frame = client(root, args)
        .call_frame_within(&method, params, rpc_timeout(&method, env_timeout))
        .map_err(|e| anyhow!("{e}"))?;
    let code = if jc_rpc::result_of(&frame).is_err() {
        1
    } else {
        0
    };
    Ok((frame, code))
}

/// `rpc-stream`: 줄을 글자 그대로 한 연결에 잇달아 보내고(답을 기다리지 않는다), 서버가 보내는 프레임은
/// 따로 읽어 그대로 찍는다. 부하 시험과 크래시 시험(`tools/crash-test.sh`)이 쓰는 것이라, 여러 쓰기가
/// 한꺼번에 서버에 걸려 묶음 fsync 도중에 죽는 경우를 만든다. 서버는 줄마다(깨진 줄도 `id:null` 오류로)
/// 한 번 답하고, `id` 칸이 있는 프레임을 답으로 센다. 구독 뒤의 알림도 찍는다(세지는 않는다).
/// `wait_all`이면 줄 수만큼 답을 받거나 연결이 끊기거나 답 사이가 한도를 넘을 때까지 읽는다.
/// 받은 답 수를 돌려준다(`wait_all`이 아니면 보내고 바로 끝내며 0).
fn rpc_stream(
    ep: &Endpoint,
    lines: &[String],
    env_timeout: Option<&str>,
    wait_all: bool,
    out: &mut impl Write,
) -> Result<usize> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let connect = Timeout::parse(env_timeout).unwrap_or(Timeout::Total(Timeout::DEFAULT));
        let c = Client::connect_within(ep, connect)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let (mut w, mut r) = c.into_split();
        let sent = lines.to_vec();
        let writer = tokio::spawn(async move {
            for l in sent {
                if let Err(e) = w.send(l).await {
                    eprintln!("{e}");
                    return;
                }
                tokio::task::yield_now().await;
            }
        });
        if !wait_all {
            let _ = writer.await;
            return Ok(0);
        }
        let gap = stream_gap(lines, env_timeout);
        let n = lines.len();
        let mut got = 0usize;
        while got < n {
            let next = match gap {
                Some(d) => match tokio::time::timeout(d, r.next()).await {
                    Ok(x) => x,
                    Err(_) => break,
                },
                None => r.next().await,
            };
            let Ok(t) = next else { break };
            writeln!(out, "{t}")?;
            let is_reply = serde_json::from_str::<Value>(&t)
                .map(|v| v.get("id").is_some())
                .unwrap_or(false);
            if is_reply {
                got += 1;
            }
        }
        out.flush()?;
        writer.abort();
        Ok(got)
    })
}

/// 답 사이 한도: 줄 메서드들의 한도 중 가장 긴 것(`JADECODE_RPC_TIMEOUT`이 있으면 그 값).
/// 사람 답을 기다리는 `permission.request` 줄이 있으면 그만큼 기다린다. `None`이면 끝없이.
fn stream_gap(lines: &[String], env_timeout: Option<&str>) -> Option<Duration> {
    let mut gap = Some(Duration::ZERO);
    for l in lines {
        let m = serde_json::from_str::<Value>(l)
            .ok()
            .and_then(|v| v["method"].as_str().map(str::to_string))
            .unwrap_or_default();
        gap = match (gap, rpc_timeout(&m, env_timeout).duration()) {
            (Some(a), Some(b)) => Some(a.max(b)),
            _ => None,
        };
    }
    gap
}

/// `update`가 갈아 끼우는 실행 파일.
const UPDATE_BINARIES: &[&str] = &["jadecode", "jadecode-mcp", "jadecode-client", "jc-bench"];

/// 지우면서 끝나는 임시 폴더.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `parent` 아래에 이름을 예측할 수 없는 0700 폴더를 배타적으로 만든다.
fn make_private_dir(parent: &Path, prefix: &str) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    for _ in 0..64 {
        // ULID 뒤 80비트는 난수다.
        let p = parent.join(format!(
            "{prefix}-{}",
            jc_core::ulid::new_id().to_ascii_lowercase()
        ));
        match std::fs::DirBuilder::new().mode(0o700).create(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("임시 폴더 생성: {}", p.display())),
        }
    }
    bail!("임시 폴더를 만들 수 없다: {}", parent.display())
}

/// `.sha256` 파일의 첫 낱말이 64자리 16진수여야 한다.
fn parse_sha256(text: &str) -> Result<String> {
    let h = text.split_whitespace().next().unwrap_or("");
    if h.len() != 64 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("체크섬 파일 형식이 이상하다");
    }
    Ok(h.to_ascii_lowercase())
}

/// 새 실행 파일을 모두 `bindir/.<name>.new-<pid>`로 옮겨 둔 뒤 rename 으로 바꾼다.
/// 덮어쓰기(O_TRUNC)는 실행 중인 파일에서 ETXTBSY 로 실패하고, 맥에서는 서명 캐시가 어긋난다.
/// rename 은 새 inode 라 둘 다 피한다. 하나라도 못 옮기면 아무것도 바꾸지 않는다.
fn install_binaries(src: &Path, bindir: &Path, names: &[&str]) -> Result<Vec<PathBuf>> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let pid = std::process::id();
    let mut staged: Vec<(PathBuf, PathBuf)> = vec![];
    let mut errors: Vec<String> = vec![];
    for b in names {
        let s = src.join(b);
        if !s.exists() {
            continue;
        }
        let tmp = bindir.join(format!(".{b}.new-{pid}"));
        let _ = std::fs::remove_file(&tmp);
        let r = (|| -> std::io::Result<()> {
            let mut from = std::fs::File::open(&s)?;
            let mut to = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o755)
                .open(&tmp)?;
            std::io::copy(&mut from, &mut to)?;
            to.set_permissions(std::fs::Permissions::from_mode(0o755))?;
            to.sync_all()
        })();
        match r {
            Ok(()) => staged.push((tmp, bindir.join(b))),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                errors.push(format!("{}: {e}", bindir.join(b).display()));
            }
        }
    }
    if staged.is_empty() && errors.is_empty() {
        bail!("아카이브에 실행 파일이 없다: {}", src.display());
    }
    if !errors.is_empty() {
        for (t, _) in &staged {
            let _ = std::fs::remove_file(t);
        }
        bail!(
            "갱신 실패(아무것도 바꾸지 않았다. 권한을 확인하라): {}",
            errors.join("; ")
        );
    }
    let mut done = vec![];
    for (t, d) in &staged {
        match std::fs::rename(t, d) {
            Ok(()) => done.push(d.clone()),
            Err(e) => {
                let _ = std::fs::remove_file(t);
                errors.push(format!("{}: {e}", d.display()));
            }
        }
    }
    if let Ok(f) = std::fs::File::open(bindir) {
        let _ = f.sync_all();
    }
    if !errors.is_empty() {
        bail!(
            "일부만 갱신됐다({}개). 실패: {}",
            done.len(),
            errors.join("; ")
        );
    }
    Ok(done)
}

/// 준비된 `staged` 폴더를 `target` 자리로 바꾼다. 실패하면 원래 것을 되돌린다.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn swap_dir(staged: &Path, target: &Path) -> Result<()> {
    let mut old = target.as_os_str().to_owned();
    old.push(".old");
    let old = PathBuf::from(old);
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(target, &old)
        .with_context(|| format!("{} 를 옮길 수 없다", target.display()))?;
    if let Err(e) = std::fs::rename(staged, target) {
        let _ = std::fs::rename(&old, target);
        return Err(e).with_context(|| format!("{} 교체 실패", target.display()));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// 맥 앱 번들 교체: 옆에 복사·서명까지 끝낸 뒤 바꾼다(중간에 실패해도 앱이 사라지지 않게).
#[cfg(target_os = "macos")]
fn update_mac_app(new_app: &Path, app: &Path) -> Result<()> {
    let mut staged = app.as_os_str().to_owned();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    let _ = std::fs::remove_dir_all(&staged);
    let ok =
        |st: std::io::Result<std::process::ExitStatus>| st.map(|s| s.success()).unwrap_or(false);
    if !ok(std::process::Command::new("ditto")
        .arg(new_app)
        .arg(&staged)
        .status())
    {
        let _ = std::fs::remove_dir_all(&staged);
        bail!("앱 복사 실패(ditto): {}", staged.display());
    }
    let _ = std::process::Command::new("xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&staged)
        .status();
    if !ok(std::process::Command::new("codesign")
        .args(["--force", "--deep", "--timestamp=none", "--sign", "-"])
        .arg(&staged)
        .status())
    {
        let _ = std::fs::remove_dir_all(&staged);
        bail!("앱 서명 실패(codesign): {}", staged.display());
    }
    swap_dir(&staged, app)
}

/// 서버가 살아 있으면 RPC를 쓴다(쓰기 프로세스는 하나여야 한다).
fn server_up(ws: &Workspace, args: &[String]) -> Option<BlockingClient> {
    server_endpoint(ws, args).map(BlockingClient::new)
}

/// 주소만 보지 않고 실제로 붙어 본다(SIGTERM·크래시 뒤 남은 소켓이면 오프라인으로).
fn server_endpoint(ws: &Workspace, args: &[String]) -> Option<Endpoint> {
    let ep = endpoint(&ws.root, args);
    if probe_alive(&ep) {
        return Some(ep);
    }
    if let Endpoint::Unix(p) = &ep {
        clear_stale_socket(&ws.root, p);
    }
    None
}

/// 듣는 쪽이 없는 소켓 파일을 치운다. 쓰기 잠금을 잡을 수 있을 때만 지운다
/// (막 뜨는 서버의 소켓을 지우지 않게). 권한 등 그 밖의 오류면 그대로 둔다.
fn clear_stale_socket(root: &Path, p: &Path) {
    let refused = matches!(
        std::os::unix::net::UnixStream::connect(p),
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused
    );
    if refused {
        if let Ok(lock) = jc_core::store::acquire_writer_lock(root) {
            let _ = std::fs::remove_file(p);
            drop(lock);
        }
    }
}

/// 기본 소켓 경로. 경로가 유닉스 소켓 한도를 넘으면 짧은 곳에 둔다
/// (macOS `sun_path` 104바이트). 긴 경로에서도 서버가 뜨게 하려는 것이다.
/// 설치된 플랫폼 태그(릴리즈 자산 이름에 쓰는 것과 같아야 한다).
fn platform_tag() -> anyhow::Result<String> {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        anyhow::bail!("지원하지 않는 OS");
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        anyhow::bail!("지원하지 않는 CPU");
    };
    Ok(format!("{os}-{arch}"))
}

/// GitHub 최신 릴리즈 태그를 얻는다(`v` 포함).
fn fetch_latest_tag() -> anyhow::Result<String> {
    let body = http_get("https://api.github.com/repos/jadewisemann/jadecode/releases")?;
    let v: serde_json::Value = serde_json::from_str(&body)?;
    let arr = v.as_array().cloned().unwrap_or_default();
    // 초안은 건너뛰고 첫 정식(pre-release 포함) 태그를 쓴다.
    for r in arr {
        if r["draft"].as_bool().unwrap_or(false) {
            continue;
        }
        if let Some(t) = r["tag_name"].as_str() {
            return Ok(t.to_string());
        }
    }
    anyhow::bail!("릴리즈를 찾을 수 없다")
}

fn http_get(url: &str) -> anyhow::Result<String> {
    // TLS 를 직접 붙이지 않으려고 curl 을 쓴다(설치 스크립트와 같은 경로).
    let out = std::process::Command::new("curl")
        .args(["-fsSL", "-H", "User-Agent: jadecode-update", url])
        .output()?;
    if !out.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn download(url: &str, dest: &std::path::Path) -> anyhow::Result<()> {
    let out = std::process::Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(dest)
        .arg(url)
        .output()?;
    if !out.status.success() {
        anyhow::bail!(
            "내려받기 실패: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn default_socket(root: &std::path::Path) -> PathBuf {
    jc_core::workspace::default_socket(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio_tungstenite::tungstenite::Message;

    #[test]
    fn status_whitelist_matches_server() {
        for s in CardStatus::ALL {
            assert_eq!(check_status(s.as_str()).unwrap(), *s);
        }
        assert!(check_status("bogus_zzz").is_err());
        assert!(check_status("").is_err());
        // 오류 문구는 예전 그대로다.
        assert_eq!(
            check_status("x").unwrap_err().to_string(),
            r#"status must be one of ["idle", "working", "blocked", "waiting_human", "done", "failed"]"#
        );
    }

    #[test]
    fn default_path_matches_server() {
        assert_eq!(
            jc_core::proto::DEFAULT_PATH,
            ["refine", "implement", "verify", "pr", "report"]
        );
        assert_eq!(default_path(), jc_core::proto::DEFAULT_PATH);
    }

    /// 오프라인 생산자 본문의 바이트는 예전 `json!` 글자와 같다.
    #[test]
    fn offline_bodies_keep_bytes() {
        let (from, to) = ("idle".to_string(), "blocked".to_string());
        assert_eq!(
            status_changed_body(&from, CardStatus::Blocked).to_string(),
            json!({"from": from, "to": to, "source": "cli"}).to_string()
        );
        let (from, next) = ("refine".to_string(), "implement");
        assert_eq!(
            stage_changed_body(&from, next).to_string(),
            json!({"from": from, "to": next, "source": "cli"}).to_string()
        );
        assert_eq!(CardStatusChanged::KIND, "card.status_changed");
        assert_eq!(CardStageChanged::KIND, "card.stage_changed");
    }

    fn argv(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    /// `--base`가 없으면 서버 기본값("")을 보낸다(예전에는 "main"을 박아 보냈다).
    #[test]
    fn card_add_base_defaults_to_server_default() {
        let a = argv(&[
            "card",
            "add",
            "t",
            "--project",
            "p1",
            "--repo",
            "api=feat/x",
        ]);
        let c = card_add_args(&a).unwrap();
        assert_eq!(
            c.repos,
            vec![RepoRef {
                repo: "api".into(),
                branch: "feat/x".into(),
                base: String::new(),
            }]
        );
        // 서버로 가는 인자도 같다.
        let p = serde_json::to_value(card_add_params(&c)).unwrap();
        assert_eq!(p["repos"][0]["base"], "");
        assert_eq!(p["project"], "p1");
        assert_eq!(p["path"], json!(jc_core::proto::DEFAULT_PATH));
        // 준 `--base`는 그대로 둔다.
        let a = argv(&[
            "card",
            "add",
            "t",
            "--project",
            "p1",
            "--repo",
            "api",
            "--repo",
            "web=b",
            "--base",
            "dev",
        ]);
        let c = card_add_args(&a).unwrap();
        let bases: Vec<&str> = c.repos.iter().map(|r| r.base.as_str()).collect();
        assert_eq!(bases, ["dev", "dev"]);
        let p = serde_json::to_value(card_add_params(&c)).unwrap();
        assert_eq!(p["repos"][1]["base"], "dev");
    }

    /// 레포 이름·브랜치·기준을 서버처럼 검사한다(오프라인에서 그대로 파일에 쓰지 않게).
    #[test]
    fn card_add_rejects_bad_repo_refs() {
        let base = ["card", "add", "t", "--project", "p1"];
        for bad in [
            &["--repo", "../x"][..],
            &["--repo", "a/b=x"],
            &["--repo", "-x"],
            &["--repo", "api=-b"],
            &["--repo", "api", "--base", "-b"],
            &["--repo", "api=a\nb"],
        ] {
            let a: Vec<String> = argv(&base).into_iter().chain(argv(bad)).collect();
            assert!(card_add_args(&a).is_err(), "{bad:?}");
        }
    }

    /// 오프라인 `card add`도 기준을 비워 둔다.
    #[test]
    fn offline_card_add_writes_empty_base() {
        let tmp = test_dir("add-base");
        let dir = tmp.path();
        let (mut ws, _) = Workspace::init(dir.join("ws"), "t").unwrap();
        ws.add_project("p1", None).unwrap();
        let a = argv(&["card", "add", "t", "--project", "p1", "--repo", "api=feat"]);
        ws.add_card(card_add_args(&a).unwrap()).unwrap();
        let cards = ws.cards().unwrap();
        assert_eq!(cards.len(), 1);
        let repos = &cards[0].state.front.repos;
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].branch, "feat");
        assert_eq!(repos[0].base, "");
    }

    /// 오프라인 `card next`는 종료 조건이 있는 단계를 건너뛰지 않는다(예전에는 그냥 옮겼다).
    #[test]
    fn offline_next_refuses_gated_stage() {
        let tmp = test_dir("next-gate");
        let dir = tmp.path();
        let (mut ws, _) = Workspace::init(dir.join("ws"), "t").unwrap();
        ws.add_project("p1", None).unwrap();
        let a = argv(&[
            "card",
            "add",
            "t",
            "--project",
            "p1",
            "--path",
            "refine,implement",
        ]);
        ws.add_card(card_add_args(&a).unwrap()).unwrap();
        let c = ws.cards().unwrap().remove(0);
        let task = ws.root.join(&c.rel).join("task.md");
        let before = std::fs::read(&task).unwrap();
        let stages = ws.root.join(jc_server::stages::STAGES_FILE);
        std::fs::create_dir_all(stages.parent().unwrap()).unwrap();

        // 조건이 있으면 거절하고 파일은 그대로다.
        std::fs::write(&stages, "[stage.refine]\nexit = [ { human = true } ]\n").unwrap();
        let e = offline_next(&ws, &c).unwrap_err().to_string();
        assert!(
            e.contains("종료 조건") && e.contains("human approval"),
            "{e}"
        );
        assert_eq!(std::fs::read(&task).unwrap(), before);

        // 설정이 깨져도 옮기지 않는다(서버는 exit_config로 거절한다).
        std::fs::write(&stages, "[stage.refine]\nexit = \"x\"\n").unwrap();
        assert!(offline_next(&ws, &c).is_err());
        assert_eq!(std::fs::read(&task).unwrap(), before);

        // 이 프로젝트에서 조건을 비우면 예전처럼 옮긴다.
        std::fs::write(
            &stages,
            "[stage.refine]\nexit = [ { human = true } ]\n[project.p1.stage.refine]\nexit = []\n",
        )
        .unwrap();
        let seq = offline_next(&ws, &c).unwrap();
        assert!(seq > 0);
        let c2 = ws.find_card(&c.rel).unwrap();
        assert_eq!(c2.state.front.stage, "implement");
        assert_eq!(c2.state.front.status, "idle");
    }

    /// `--socket`이 인자 JSON 자리에 와도 JSON으로 읽지 않는다(예전에는 `rpc m --socket x`가 깨졌다).
    #[test]
    fn rpc_args_skip_socket_flag() {
        let ok = |a: &[&str]| rpc_args(&argv(a)).unwrap();
        let empty = ("m".to_string(), json!({}));
        assert_eq!(ok(&["rpc", "m", "--socket", "x"]), empty);
        assert_eq!(ok(&["rpc", "m"]), empty);
        assert_eq!(ok(&["rpc", "--socket", "x", "m"]), empty);
        let full = ("m".to_string(), json!({"a": 1}));
        assert_eq!(ok(&["rpc", "m", r#"{"a":1}"#, "--socket", "x"]), full);
        assert_eq!(ok(&["rpc", "m", "--socket", "x", r#"{"a":1}"#]), full);
        assert_eq!(ok(&["rpc", "--socket", "x", "m", r#"{"a":1}"#]), full);
        assert_eq!(ok(&["rpc", "m", "--tcp", r#"{"a":1}"#]), full);
        // 메서드가 없거나, 소켓 값이 없거나, 인자가 남으면 거절한다.
        for bad in [
            &["rpc"][..],
            &["rpc", "--socket", "x"],
            &["rpc", "m", "--socket"],
            &["rpc", "m", "{}", "extra"],
            &["rpc", "m", "not json"],
        ] {
            assert!(rpc_args(&argv(bad)).is_err(), "{bad:?}");
        }
    }

    /// 메모·메시지에 연결 플래그가 섞이지 않는다.
    #[test]
    fn free_text_skips_connection_flags() {
        let t = |a: &[&str]| text_from(&argv(a), 3);
        assert_eq!(t(&["permission", "allow", "5"]), "");
        assert_eq!(
            t(&["permission", "allow", "5", "좋다", "고마워"]),
            "좋다 고마워"
        );
        assert_eq!(
            t(&["permission", "allow", "5", "--socket", "/s", "좋다"]),
            "좋다"
        );
        assert_eq!(
            t(&["permission", "allow", "5", "좋다", "--socket", "/s"]),
            "좋다"
        );
        assert_eq!(t(&["instance", "send", "i1", "hi", "--socket"]), "hi");
        assert_eq!(t(&["permission", "allow", "5", "--tcp", "좋다"]), "좋다");
    }

    /// 시험 안의 가짜 서버(WebSocket over 유닉스 소켓). 받은 요청을 적고,
    /// `reply`가 준 글자를 그대로 답한다(`None`이면 답하지 않는다).
    struct Fake {
        sock: PathBuf,
        seen: Arc<Mutex<Vec<Value>>>,
        _dir: jc_core::testkit::TempRoot,
    }

    impl Fake {
        fn args(&self, a: &[&str]) -> Vec<String> {
            let mut v = argv(a);
            v.push("--socket".into());
            v.push(self.sock.display().to_string());
            v
        }

        fn seen(&self) -> Vec<Value> {
            self.seen.lock().unwrap().clone()
        }
    }

    fn fake_server(reply: impl Fn(&Value) -> Option<String> + Send + Sync + 'static) -> Fake {
        let dir = test_dir("fake");
        let sock = dir.path().join("s.sock");
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        l.set_nonblocking(true).unwrap();
        let seen = Arc::new(Mutex::new(vec![]));
        let (seen2, reply) = (seen.clone(), Arc::new(reply));
        // 시험이 끝나면 프로세스와 함께 사라진다.
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let l = tokio::net::UnixListener::from_std(l).unwrap();
                while let Ok((st, _)) = l.accept().await {
                    let (seen, reply) = (seen2.clone(), reply.clone());
                    tokio::spawn(async move {
                        let Ok(mut ws) = tokio_tungstenite::accept_async(st).await else {
                            return;
                        };
                        while let Some(Ok(m)) = ws.next().await {
                            let Message::Text(t) = m else { continue };
                            // 진짜 서버처럼 깨진 줄에는 id:null 오류로 답한다.
                            let Ok(v) = serde_json::from_str::<Value>(&t) else {
                                let e = json!({"jsonrpc": "2.0", "id": null,
                                    "error": {"code": -32700, "message": "parse error"}});
                                if ws.send(Message::text(e.to_string())).await.is_err() {
                                    return;
                                }
                                continue;
                            };
                            seen.lock().unwrap().push(v.clone());
                            if let Some(r) = reply(&v) {
                                if ws.send(Message::text(r)).await.is_err() {
                                    return;
                                }
                            }
                        }
                    });
                }
            });
        });
        Fake {
            sock,
            seen,
            _dir: dir,
        }
    }

    fn ok_frame(req: &Value, result: Value) -> String {
        json!({"jsonrpc": "2.0", "id": req["id"], "result": result}).to_string()
    }

    /// `rpc m {} --socket x`와 `rpc m --socket x`가 모두 서버에 닿는다.
    #[test]
    fn rpc_with_and_without_params_reaches_server() {
        let fake = fake_server(|r| Some(ok_frame(r, json!({"m": r["method"]}))));
        let root = test_dir("rpc-root");
        let (f, code) = rpc_command(
            root.path(),
            &fake.args(&["rpc", "m.one", r#"{"a":1}"#]),
            Some("5"),
        )
        .unwrap();
        assert_eq!(code, 0);
        assert_eq!(jc_rpc::result_of(&f).unwrap(), json!({"m": "m.one"}));
        let (f, code) = rpc_command(root.path(), &fake.args(&["rpc", "m.two"]), Some("5")).unwrap();
        assert_eq!(code, 0);
        assert_eq!(jc_rpc::result_of(&f).unwrap(), json!({"m": "m.two"}));
        let seen = fake.seen();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0]["params"], json!({"a": 1}));
        assert_eq!(seen[1]["method"], "m.two");
        assert_eq!(seen[1]["params"], json!({}));
    }

    /// 오류 응답은 프레임 글자 그대로 찍고 종료 코드 1이다.
    #[test]
    fn rpc_error_frame_is_raw_and_exits_1() {
        let fake = fake_server(|r| {
            Some(format!(
                r#"{{"jsonrpc":"2.0","id":{},"error":{{"code":4000,"message":"no","data":{{"reason":"stale"}}}}}}"#,
                r["id"]
            ))
        });
        let root = test_dir("rpc-root");
        let (f, code) = rpc_command(root.path(), &fake.args(&["rpc", "x.y"]), Some("5")).unwrap();
        assert_eq!(code, 1);
        assert_eq!(
            f,
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":4000,"message":"no","data":{"reason":"stale"}}}"#
        );
    }

    /// `JADECODE_RPC_TIMEOUT=1`이면 답 없는 서버에서 1초쯤에 끝난다(권한 요청도).
    #[test]
    fn rpc_explicit_timeout_wins_on_silent_server() {
        let fake = fake_server(|_| None);
        let root = test_dir("rpc-root");
        let t0 = std::time::Instant::now();
        let e = rpc_command(
            root.path(),
            &fake.args(&["rpc", "permission.request", r#"{"instance":"w"}"#]),
            Some("1"),
        )
        .unwrap_err()
        .to_string();
        let took = t0.elapsed();
        assert!(e.contains("시간 초과"), "{e}");
        assert!(took >= Duration::from_millis(900), "{took:?}");
        assert!(took < Duration::from_secs(10), "{took:?}");
        assert_eq!(fake.seen()[0]["method"], "permission.request");
    }

    /// `--socket`이 없으면 `server.json`의 소켓(또는 TCP + 토큰)을 쓴다. 예전에는 기본 소켓만 봤다.
    #[test]
    fn discovery_reads_server_json() {
        if std::env::var_os(jc_rpc::SOCKET_ENV).is_some() {
            eprintln!("{} 이 있어 건너뛴다", jc_rpc::SOCKET_ENV);
            return;
        }
        let fake = fake_server(|r| Some(ok_frame(r, json!({"name": "fake"}))));
        let root = test_dir("disc");
        let sj = root.path().join(jc_rpc::SERVER_JSON);
        std::fs::create_dir_all(sj.parent().unwrap()).unwrap();
        // 파일이 없으면 기본 소켓.
        assert_eq!(
            endpoint(root.path(), &[]),
            Endpoint::Unix(default_socket(root.path()))
        );
        std::fs::write(&sj, json!({"socket": fake.sock}).to_string()).unwrap();
        assert_eq!(
            endpoint(root.path(), &[]),
            Endpoint::Unix(fake.sock.clone())
        );
        let (f, code) =
            rpc_command(root.path(), &argv(&["rpc", "server.info"]), Some("5")).unwrap();
        assert_eq!(code, 0);
        assert_eq!(jc_rpc::result_of(&f).unwrap()["name"], "fake");
        assert_eq!(fake.seen()[0]["method"], "server.info");
        // `--socket`이 먼저다.
        assert_eq!(
            endpoint(root.path(), &argv(&["--socket", "/x.sock"])),
            Endpoint::unix("/x.sock")
        );
        // TCP 서버의 주소와 토큰은 `--tcp`를 줄 때만 쓴다.
        std::fs::write(
            &sj,
            json!({"socket": "", "endpoint": {"transport": "tcp", "addr": "127.0.0.1:9", "token": "t"}})
                .to_string(),
        )
        .unwrap();
        assert_eq!(
            endpoint(root.path(), &argv(&["rpc", "server.info", "--tcp"])),
            Endpoint::Tcp {
                addr: "127.0.0.1:9".into(),
                token: "t".into()
            }
        );
    }

    /// TCP 서버를 찾아도 `--tcp`가 없으면 기본 소켓으로 간다. 예전 서버는 TCP 연결을 사람으로 봐서,
    /// 저절로 쓰면 에이전트가 셸에서 부른 `jadecode permission allow`가 사람 승인이 됐다(기준 C2).
    #[test]
    fn discovered_tcp_needs_opt_in() {
        if std::env::var_os(jc_rpc::SOCKET_ENV).is_some() {
            eprintln!("{} 이 있어 건너뛴다", jc_rpc::SOCKET_ENV);
            return;
        }
        let root = test_dir("disc-tcp");
        let sj = root.path().join(jc_rpc::SERVER_JSON);
        std::fs::create_dir_all(sj.parent().unwrap()).unwrap();
        // 진짜로 듣는 TCP 주소. 암묵으로 쓰면 여기에 붙는다.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        std::fs::write(
            &sj,
            json!({"socket": "", "endpoint": {"transport": "tcp", "addr": addr, "token": "t"}})
                .to_string(),
        )
        .unwrap();
        let (ws, _) = Workspace::init(root.path(), "t").unwrap();
        // 사람만 하는 호출들이 모두 기본 소켓을 본다(그 소켓이 없으니 서버 없음).
        for a in [
            &["permission", "allow", "5"][..],
            &["card", "approve", "c1"],
            &["rpc", "permission.resolve", "{}"],
        ] {
            let args = argv(a);
            assert_eq!(
                endpoint(&ws.root, &args),
                Endpoint::Unix(default_socket(&ws.root)),
                "{a:?}"
            );
            assert_eq!(server_endpoint(&ws, &args), None, "{a:?}");
        }
        assert!(rpc_command(
            &ws.root,
            &argv(&["rpc", "permission.resolve", "{}"]),
            Some("2")
        )
        .is_err());
        // `--tcp`를 주면 그 주소로 간다.
        let args = argv(&["permission", "allow", "5", "--tcp"]);
        assert_eq!(
            server_endpoint(&ws, &args),
            Some(Endpoint::Tcp {
                addr,
                token: "t".into()
            })
        );
    }

    /// 환경 변수가 없으면 권한 요청은 사람 대기 한도(1560초)를 쓴다. 예전에는 30초에 끊겼다.
    /// 정해 두면 그 값이 이긴다(기다리지 않고 한도 값만 본다).
    #[test]
    fn rpc_timeout_follows_method_unless_env_set() {
        let secs = |n| Timeout::Total(Duration::from_secs(n));
        assert_eq!(rpc_timeout("permission.request", None), secs(1560));
        assert_eq!(
            rpc_timeout("permission.request", None),
            secs(jc_core::proto::Wait::HUMAN_SECS)
        );
        assert_eq!(rpc_timeout("events.head", None), secs(30));
        assert_eq!(rpc_timeout("connectors.sync", None), secs(300));
        assert_eq!(rpc_timeout("permission.request", Some("1")), secs(1));
        assert_eq!(
            rpc_timeout("permission.request", Some("0")),
            Timeout::Infinite
        );
        assert_eq!(rpc_timeout("events.head", Some("7")), secs(7));
    }

    /// `card next`는 읽은 단계를 `expect_stage`로 보내고, 낡았으면 `stale` 이유를 보인다.
    /// (예전에는 단계를 보내지 않아, 다른 쪽이 먼저 옮긴 카드를 한 단계 더 옮겼다.)
    #[test]
    fn card_next_sends_expect_stage() {
        let (_ws, _tmp, cards) = jc_core::testkit::workspace_with_cards(1);
        let c = &cards[0];
        assert_eq!(c.state.front.stage, "refine");
        let fake = fake_server(|r| {
            Some(if r["params"]["expect_stage"] == "refine" {
                ok_frame(
                    r,
                    json!({"path": r["params"]["card"], "stage": "implement", "seqs": [9]}),
                )
            } else {
                json!({"jsonrpc": "2.0", "id": r["id"], "error": {
                    "code": 4000,
                    "message": "card is at implement (expected verify)",
                    "data": {"reason": "stale"}}})
                .to_string()
            })
        });
        let cl = BlockingClient::new(Endpoint::Unix(fake.sock.clone()));
        let out = card_next_online(&cl, c).unwrap();
        assert_eq!((out.stage.as_str(), first_seq(&out.seqs)), ("implement", 9));
        let seen = fake.seen();
        assert_eq!(seen[0]["method"], "card.advance");
        assert_eq!(
            seen[0]["params"],
            json!({"card": c.rel, "expect_stage": "refine"})
        );

        // 다른 쪽이 이미 옮긴 뒤의 낡은 카드.
        let mut stale = c.clone();
        stale.state.front.stage = "verify".into();
        let e = card_next_online(&cl, &stale).unwrap_err().to_string();
        assert_eq!(e, "4000: card is at implement (expected verify) (stale)");
        assert_eq!(fake.seen()[1]["params"]["expect_stage"], "verify");
    }

    /// `run`이 띄우는 서버는 드라이버와 같은 세션 변수 목록을 지운다.
    #[test]
    fn run_server_command_scrubs_session_env() {
        let cmd = server_command(
            Path::new("/bin/jadecode"),
            Path::new("/s.sock"),
            Path::new("/ws"),
        );
        let envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().to_string(),
                    v.map(|v| v.to_string_lossy().to_string()),
                )
            })
            .collect();
        for k in jc_driver::sys::SESSION_ENV {
            assert!(
                envs.contains(&(k.to_string(), None)),
                "{k} 를 지운다: {envs:?}"
            );
        }
        assert!(envs.contains(&("JADECODE_WORKSPACE".into(), Some("/ws".into()))));
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(args, ["server", "--socket", "/s.sock"]);
    }

    /// 한 연결로 줄을 글자 그대로 보내고 프레임을 그대로 찍는다. 깨진 줄은 서버의 id:null 오류가
    /// 답이 되어 함께 센다(예전에는 건너뛰고도 줄 수와 비교해 "응답 2/3개만"으로 실패했다).
    #[test]
    fn rpc_stream_sends_each_line() {
        let fake = fake_server(|r| Some(ok_frame(r, r["params"].clone())));
        let lines: Vec<String> = vec![
            r#"{"jsonrpc":"2.0","id":7,"method":"a","params":{"i":1}}"#.into(),
            "not json".into(),
            r#"{"jsonrpc":"2.0","id":"x","method":"b","params":{"i":2}}"#.into(),
        ];
        let mut out = vec![];
        let got = rpc_stream(
            &Endpoint::Unix(fake.sock.clone()),
            &lines,
            Some("5"),
            true,
            &mut out,
        )
        .unwrap();
        assert_eq!(got, lines.len());
        let frames: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(frames.len(), 3);
        assert_eq!(
            (frames[0]["id"].clone(), frames[0]["result"]["i"].clone()),
            (json!(7), json!(1))
        );
        assert!(frames[1]["id"].is_null());
        assert_eq!(frames[1]["error"]["code"], -32700);
        assert_eq!(
            (frames[2]["id"].clone(), frames[2]["result"]["i"].clone()),
            (json!("x"), json!(2))
        );
        let methods: Vec<Value> = fake.seen().iter().map(|r| r["method"].clone()).collect();
        assert_eq!(methods, vec![json!("a"), json!("b")]);
    }

    /// 답을 기다리지 않고 줄을 모두 보낸다(크래시 시험이 묶음 쓰기 도중에 죽이려면 여러 쓰기가 걸려 있어야 한다).
    /// 이 서버는 셋을 다 받은 뒤에야 답하므로 하나씩 주고받으면 한도까지 멈춘다. 알림도 찍는다.
    #[test]
    fn rpc_stream_pipelines_and_prints_notifications() {
        let dir = test_dir("pipe");
        let sock = dir.path().join("s.sock");
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        l.set_nonblocking(true).unwrap();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let l = tokio::net::UnixListener::from_std(l).unwrap();
                let (st, _) = l.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(st).await.unwrap();
                let mut reqs: Vec<Value> = vec![];
                while reqs.len() < 3 {
                    let Some(Ok(Message::Text(t))) = ws.next().await else {
                        return;
                    };
                    reqs.push(serde_json::from_str(&t).unwrap());
                }
                let note = json!({"jsonrpc": "2.0", "method": jc_core::proto::method::EVENTS_EVENT,
                    "params": {"event": {"seq": 1}}});
                ws.send(Message::text(note.to_string())).await.unwrap();
                for r in &reqs {
                    let f = ok_frame(r, json!({"n": reqs.len()}));
                    ws.send(Message::text(f)).await.unwrap();
                }
                while ws.next().await.is_some() {}
            });
        });
        let lines: Vec<String> = (1..=3)
            .map(|i| json!({"jsonrpc": "2.0", "id": i, "method": "card.append_event"}).to_string())
            .collect();
        let mut out = vec![];
        let got = rpc_stream(
            &Endpoint::Unix(sock.clone()),
            &lines,
            Some("3"),
            true,
            &mut out,
        )
        .unwrap();
        assert_eq!(got, 3);
        let frames: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(frames.len(), 4, "{frames:?}");
        assert_eq!(
            frames[0]["method"],
            jc_core::proto::method::EVENTS_EVENT,
            "알림도 찍는다"
        );
        let ids: Vec<Value> = frames[1..].iter().map(|f| f["id"].clone()).collect();
        assert_eq!(ids, vec![json!(1), json!(2), json!(3)]);
        assert!(frames[1..].iter().all(|f| f["result"]["n"] == 3));
    }

    /// 답 사이 한도는 줄 메서드 중 가장 긴 것. 환경 변수가 있으면 그 값.
    #[test]
    fn stream_gap_takes_longest_method_wait() {
        let line = |m: &str| json!({"jsonrpc": "2.0", "id": 1, "method": m}).to_string();
        let secs = |n| Some(Duration::from_secs(n));
        assert_eq!(stream_gap(&[line("events.head")], None), secs(30));
        assert_eq!(
            stream_gap(
                &[line("events.head"), line("permission.request"), "x".into()],
                None
            ),
            secs(jc_core::proto::Wait::HUMAN_SECS)
        );
        assert_eq!(
            stream_gap(&[line("permission.request")], Some("4")),
            secs(4)
        );
        assert_eq!(stream_gap(&[line("events.head")], Some("0")), None);
    }

    #[test]
    fn stale_socket_falls_back_to_offline() {
        let tmp = test_dir("stale-sock");
        let dir = tmp.path();
        let (ws, _) = Workspace::init(dir.join("ws"), "t").unwrap();
        let sock = dir.join("s.sock");
        let args: Vec<String> = vec!["--socket".into(), sock.display().to_string()];
        // 소켓 없음
        assert_eq!(server_endpoint(&ws, &args), None);
        // 살아 있는 서버
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        assert_eq!(
            server_endpoint(&ws, &args),
            Some(Endpoint::Unix(sock.clone()))
        );
        // 죽은 서버가 남긴 소켓: 오프라인으로 가고 소켓은 치운다
        drop(l);
        assert!(sock.exists());
        assert_eq!(server_endpoint(&ws, &args), None);
        assert!(!sock.exists());
    }

    #[test]
    fn pending_permission_survives_busy_journal() {
        use jc_core::proto::kind;
        use jc_core::NewEvent;
        let tmp = test_dir("perm");
        let dir = tmp.path();
        let (ws, _) = Workspace::init(dir.join("ws"), "t").unwrap();
        let mut store = ws.store().unwrap();
        let topic = "project/p1/card/c1";
        let req = |i: &str| {
            NewEvent::new(
                topic,
                kind::PERMISSION_REQUESTED,
                json!({"instance": i, "tool": "Bash", "input": {}}),
            )
        };
        let a = store.append(vec![req("w-a")]).unwrap()[0];
        let b = store.append(vec![req("w-b")]).unwrap()[0];
        store
            .append(vec![NewEvent::new(
                topic,
                kind::PERMISSION_RESOLVED,
                json!({"decision": "allow", "request_seq": b}),
            )])
            .unwrap();
        // request_seq 없는 해결 이벤트가 있어도 대기 목록이 비면 안 된다(NOT IN 의 NULL).
        store
            .append(vec![NewEvent::new(
                topic,
                kind::PERMISSION_RESOLVED,
                json!({"decision": "deny"}),
            )])
            .unwrap();
        // 다른 카드의 출력이 잔뜩 쌓여도 대기 요청은 남아 있어야 한다.
        let noise: Vec<NewEvent> = (0..600)
            .map(|i| NewEvent::new("project/p1/card/c2", kind::INSTANCE_OUTPUT, json!({"i": i})))
            .collect();
        store.append(noise).unwrap();
        drop(store);
        let open = pending_permissions(&ws.root).unwrap();
        let seqs: Vec<u64> = open.iter().filter_map(|e| e["seq"].as_u64()).collect();
        assert_eq!(seqs, vec![a]);
        assert_eq!(open[0]["body"]["instance"], "w-a");
        // 요청마다 events 를 다시 훑는 상관 서브쿼리가 아니어야 한다.
        let conn = jc_core::index::open_index_ro(&ws.root).unwrap();
        let plan: Vec<String> = conn
            .prepare(&format!(
                "EXPLAIN QUERY PLAN {}",
                jc_core::index::PENDING_PERMS_SQL
            ))
            .unwrap()
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        assert!(!plan.iter().any(|l| l.contains("CORRELATED")), "{plan:?}");
        drop(conn);
    }

    #[test]
    fn sha256_file_must_be_well_formed() {
        let h = "AB".repeat(32);
        assert_eq!(
            parse_sha256(&format!("{h}  jadecode.tar.gz\n")).unwrap(),
            h.to_ascii_lowercase()
        );
        assert!(parse_sha256("").is_err());
        assert!(parse_sha256("<html>Not Found</html>").is_err());
        assert!(parse_sha256(&"z".repeat(64)).is_err());
    }

    #[test]
    fn private_dir_is_fresh_and_0700() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = test_dir("private");
        let dir = tmp.path();
        let a = make_private_dir(dir, "jc-update").unwrap();
        let b = make_private_dir(dir, "jc-update").unwrap();
        assert_ne!(a, b);
        let mode = std::fs::metadata(&a).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    /// 실행 중인 파일도 갈아 끼운다(덮어쓰기는 리눅스에서 ETXTBSY).
    #[test]
    fn install_replaces_running_binary() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = test_dir("install");
        let dir = tmp.path();
        let (src, bin) = (dir.join("src"), dir.join("bin"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let target = bin.join("jadecode");
        std::fs::copy("/bin/sleep", &target).unwrap();
        let mut child = std::process::Command::new(&target)
            .arg("30")
            .spawn()
            .unwrap();
        std::fs::write(src.join("jadecode"), b"new-jadecode").unwrap();
        std::fs::write(src.join("jadecode-mcp"), b"new-mcp").unwrap();
        let r = install_binaries(&src, &bin, UPDATE_BINARIES);
        let _ = child.kill();
        let _ = child.wait();
        let done = r.unwrap();
        assert_eq!(done.len(), 2);
        assert_eq!(std::fs::read(&target).unwrap(), b"new-jadecode");
        assert_eq!(std::fs::read(bin.join("jadecode-mcp")).unwrap(), b"new-mcp");
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        // 임시 파일이 남지 않는다.
        let left: Vec<_> = std::fs::read_dir(&bin)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with('.'))
            .collect();
        assert!(left.is_empty());
    }

    #[test]
    fn install_fails_loudly_and_changes_nothing() {
        let tmp = test_dir("install-fail");
        let dir = tmp.path();
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        // 빈 아카이브
        assert!(install_binaries(&src, dir, UPDATE_BINARIES).is_err());
        // 쓸 수 없는 대상 폴더(없는 폴더)
        std::fs::write(src.join("jadecode"), b"x").unwrap();
        assert!(install_binaries(&src, &dir.join("missing"), UPDATE_BINARIES).is_err());
    }

    #[test]
    fn swap_dir_replaces_and_rolls_back() {
        let tmp = test_dir("swap");
        let dir = tmp.path();
        let (app, new) = (dir.join("x.app"), dir.join("x.app.new"));
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("v"), "old").unwrap();
        // 준비된 폴더가 없으면 원래 앱을 되돌린다.
        assert!(swap_dir(&new, &app).is_err());
        assert_eq!(std::fs::read_to_string(app.join("v")).unwrap(), "old");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("v"), "new").unwrap();
        swap_dir(&new, &app).unwrap();
        assert_eq!(std::fs::read_to_string(app.join("v")).unwrap(), "new");
        assert!(!new.exists());
        assert!(!dir.join("x.app.old").exists());
    }

    /// 시험마다 새 임시 폴더. 버려질 때 자기 폴더만 지운다(같은 이름을 지우고 다시 쓰지 않는다).
    pub(super) fn test_dir(tag: &str) -> jc_core::testkit::TempRoot {
        jc_core::testkit::TempRoot::new(&format!("jcc-{tag}-"))
    }

    /// 같은 꼬리표로 불러도 폴더가 겹치지 않고, 하나를 버려도 다른 것은 남는다
    /// (예전에는 같은 이름이면 다른 시험이 쓰는 폴더를 지웠다).
    #[test]
    fn test_dirs_do_not_clobber_each_other() {
        let a = test_dir("same");
        std::fs::write(a.path().join("x"), "1").unwrap();
        let b = test_dir("same");
        assert_ne!(a.path(), b.path());
        assert!(a.path().join("x").exists(), "남의 폴더를 지우지 않는다");
        let pb = b.to_path_buf();
        drop(b);
        assert!(!pb.exists());
        assert!(a.path().join("x").exists());
    }
}
