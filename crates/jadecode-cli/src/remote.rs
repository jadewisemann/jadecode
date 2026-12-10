//! `jadecode remote …`: 이 컴퓨터 하나에 하나인 원격 접속 게이트웨이(기준 C4).
//! 설정과 기기 목록은 사용자 설정 폴더에 둔다(워크스페이스가 아니다). 코드는 `jc_server::gateway`.
//! 기기를 더하거나 바꾸는 명령은 에이전트 안에서 돌면 거절한다.

use anyhow::{bail, Context, Result};
use jc_core::cli_args::{all_values, flag, has_flag};
use jc_server::gateway::{self, store, Config, Paths};
use std::path::{Path, PathBuf};

pub const USAGE: &str =
    "remote enable [--addr <host:port>] [--url <https://…>] [--root <dir>]… [--no-service]
       remote disable | status | pair | devices | revoke <기기> | roots [add|remove <dir>] | serve";

pub fn run(args: &[String]) -> Result<()> {
    let paths = match flag(args, "--config") {
        Some(d) => Paths::at(d),
        None => Paths::from_env()?,
    };
    let sub = args.get(1).map(String::as_str);
    // 읽기만 하는 명령 말고는 에이전트 안에서 거절한다.
    if !matches!(sub, Some("status") | Some("devices") | None) {
        if let Some(why) = gateway::inside_agent(&paths) {
            bail!("에이전트 안에서는 원격 접속을 바꿀 수 없다: {why}");
        }
    }
    let mut runner = jc_server::service::runner_from_env();
    match sub {
        Some("enable") => {
            let mut cfg = Config::load(&paths)?;
            if let Some(a) = flag(args, "--addr") {
                a.parse::<std::net::SocketAddr>()
                    .with_context(|| format!("--addr는 host:port: {a}"))?;
                cfg.addr = a;
            }
            if let Some(u) = flag(args, "--url") {
                if !u.is_empty() && !u.starts_with("https://") && !u.starts_with("http://") {
                    bail!("--url은 http(s)://로 시작해야 한다: {u}");
                }
                cfg.url = u;
            }
            let roots = all_values(args, "--root");
            if !roots.is_empty() {
                cfg.roots = roots;
            }
            cfg.save(&paths)?;
            if cfg.exposed() {
                println!(
                    "경고: {}에서 받는다. 같은 망의 누구나 페이지에 닿고 내용은 암호화되지 않는다.\n\
                     휴대폰은 Tailscale Serve(https)나 ssh 터널로 붙는 것을 권한다.",
                    cfg.addr
                );
            }
            let service = !has_flag(args, "--no-service");
            let got = gateway::enable(&paths, &exe()?, service, runner.as_mut())?;
            println!("원격 접속을 켰다: {}", cfg.base_url());
            match got {
                Some(i) => {
                    println!(
                        "서비스 {}: {}",
                        jc_server::service::GATEWAY_ID,
                        i.unit.display()
                    );
                    println!("로그: {}", i.log.display());
                    for n in i.notes {
                        println!("참고: {n}");
                    }
                }
                None => println!("서비스 없이 켰다. 띄우려면: jadecode remote serve"),
            }
            println!("휴대폰 연결: jadecode remote pair");
            Ok(())
        }
        Some("disable") => {
            let had = gateway::disable(&paths, runner.as_mut())?;
            println!(
                "원격 접속을 껐다{}",
                if had { " (서비스를 내렸다)" } else { "" }
            );
            Ok(())
        }
        Some("status") | None => {
            print!("{}", status_text(&paths, runner.as_mut())?);
            Ok(())
        }
        Some("pair") => {
            let cfg = Config::load(&paths)?;
            if !cfg.enabled {
                bail!("원격 접속이 꺼져 있다. 먼저: jadecode remote enable");
            }
            let (code, expires) = store::new_pairing(&paths)?;
            let url = gateway::pair_url(&cfg, &code);
            if let Some(q) = gateway::qr_text(&url) {
                print!("{q}");
            }
            println!("주소: {url}");
            println!("코드: {}", store::show_code(&code));
            let left = expires.saturating_sub(jc_core::event::now_ms()) / 60_000;
            println!(
                "이 코드는 {left}분 동안 한 번만 쓸 수 있다. 다시 부르면 앞 코드는 무효가 된다."
            );
            if cfg.url.trim().is_empty() && !cfg.exposed() {
                println!(
                    "참고: 지금은 이 컴퓨터 안에서만 열린다. 휴대폰에서 열려면 예를 들어\n  \
                     tailscale serve --bg {}\n  jadecode remote enable --url https://<기기>.<tailnet>.ts.net",
                    cfg.addr.rsplit(':').next().unwrap_or("7391")
                );
            }
            Ok(())
        }
        Some("devices") => {
            let list = gateway::api::manage::devices(&paths)?;
            if list.is_empty() {
                println!("연결한 기기가 없다 (jadecode remote pair)");
            }
            for d in list {
                println!(
                    "{}  {}  연결 {}  마지막 {}",
                    d["id"].as_str().unwrap_or(""),
                    d["name"].as_str().unwrap_or(""),
                    when(d["created"].as_u64().unwrap_or(0)),
                    when(d["last_seen"].as_u64().unwrap_or(0)),
                );
            }
            Ok(())
        }
        Some("revoke") => {
            let who = args.get(2).context("remote revoke <기기 id 또는 이름>")?;
            if gateway::api::manage::revoke(&paths, who)? {
                println!("기기를 지웠다: {who} (그 기기의 세션도 바로 끝난다)");
                Ok(())
            } else {
                bail!("그런 기기가 없다: {who} (jadecode remote devices)")
            }
        }
        Some("roots") => {
            let mut cfg = Config::load(&paths)?;
            match args.get(2).map(String::as_str) {
                Some("add") => {
                    let d = args.get(3).context("remote roots add <dir>")?;
                    let p = absolute(d)?;
                    if !cfg.roots.contains(&p) {
                        cfg.roots.push(p);
                    }
                    cfg.save(&paths)?;
                }
                Some("remove") => {
                    let d = args.get(3).context("remote roots remove <dir>")?;
                    let p = absolute(d).unwrap_or_else(|_| d.clone());
                    cfg.roots.retain(|r| r != d && *r != p);
                    cfg.save(&paths)?;
                }
                None => {}
                Some(x) => bail!("remote roots [add|remove <dir>]: {x}"),
            }
            for r in cfg.root_dirs() {
                println!("{}", r.display());
            }
            Ok(())
        }
        Some("serve") => serve(paths),
        _ => bail!("{USAGE}"),
    }
}

fn exe() -> Result<PathBuf> {
    std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .context("jadecode 실행 파일 경로를 알 수 없다")
}

fn absolute(d: &str) -> Result<String> {
    if d == "~" || d.starts_with("~/") {
        return Ok(d.to_string());
    }
    let p = Path::new(d);
    let p = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()?.join(p)
    };
    Ok(p.display().to_string())
}

fn when(ms: u64) -> String {
    if ms == 0 {
        return "-".into();
    }
    let ago = jc_core::event::now_ms().saturating_sub(ms) / 1000;
    match ago {
        0..=59 => "방금".into(),
        60..=3599 => format!("{}분 전", ago / 60),
        3600..=86399 => format!("{}시간 전", ago / 3600),
        _ => format!("{}일 전", ago / 86400),
    }
}

/// `remote status` 출력.
pub fn status_text(paths: &Paths, runner: &mut dyn jc_server::service::Runner) -> Result<String> {
    let cfg = Config::load(paths)?;
    let mut o = String::new();
    o.push_str(&format!("설정: {}\n", paths.config().display()));
    o.push_str(&format!(
        "원격 접속: {}\n",
        if cfg.enabled { "켜짐" } else { "꺼짐" }
    ));
    o.push_str(&format!("주소: {}\n", cfg.addr));
    if !cfg.url.trim().is_empty() {
        o.push_str(&format!("휴대폰 주소: {}\n", cfg.url));
    }
    if cfg.exposed() {
        o.push_str("경고: 이 컴퓨터 밖에서도 닿는 주소다\n");
    }
    match gateway::running(paths) {
        Some(v) => o.push_str(&format!(
            "게이트웨이: 도는 중 (pid {}, {})\n",
            v["pid"],
            v["addr"].as_str().unwrap_or("")
        )),
        None => o.push_str("게이트웨이: 멈춤\n"),
    }
    if let Some(st) = gateway::service_status(paths, runner) {
        o.push_str(&format!(
            "서비스: {}\n",
            if !st.installed {
                "설치 안 됨"
            } else if st.running {
                "도는 중"
            } else if st.starting {
                "곧 뜬다"
            } else {
                "설치됨(멈춤)"
            }
        ));
    }
    let devices = gateway::api::manage::devices(paths)?;
    o.push_str(&format!("기기: {}개\n", devices.len()));
    o.push_str("만들 수 있는 곳:\n");
    for r in cfg.root_dirs() {
        o.push_str(&format!("  {}\n", r.display()));
    }
    let known = gateway::api::manage::known(paths);
    o.push_str(&format!("워크스페이스: {}개\n", known.len()));
    for k in known {
        o.push_str(&format!("  {}\n", k.display()));
    }
    Ok(o)
}

fn serve(paths: Paths) -> Result<()> {
    let cfg = Config::load(&paths)?;
    if !cfg.enabled {
        bail!("원격 접속이 꺼져 있다 (jadecode remote enable)");
    }
    let service = jc_server::service::take_service_env();
    if service.is_some() {
        if let Err(e) =
            jc_server::service::rotate_log(&paths.log(), jc_server::service::LOG_MAX_BYTES)
        {
            eprintln!("로그를 넘기지 못했다: {e:#}");
        }
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let opts = gateway::Options {
        paths,
        launch: gateway::Launch::Process(exe()?),
        discover_services: true,
        addr: None,
    };
    rt.block_on(gateway::serve(
        opts,
        |a| println!("jadecode remote: http://{a}"),
        async {
            use tokio::signal::unix::{signal, SignalKind};
            let mut term = signal(SignalKind::terminate()).expect("SIGTERM");
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
        },
    ))
}
