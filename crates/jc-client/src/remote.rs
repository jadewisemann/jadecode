//! 설정 → 원격 접속: 이 컴퓨터의 원격 접속 게이트웨이를 켜고 끄고, 휴대폰을 연결한다.
//! 파일과 서비스는 `jc_server::gateway`가 다룬다(CLI `jadecode remote`와 같은 코드).
//!
//! 앱은 게이트웨이를 자식으로 띄우지 않는다. 앱 안의 로컬 백엔드는 앱 프로세스가 곧 서버라,
//! 앱의 자식은 서버가 에이전트로 본다. 그래서 켜기는 상주 서비스 설치로 한다.

use anyhow::Result;
use jc_server::gateway::{self, store, Config, Paths};
use jc_server::service::{Runner, Status};

/// 화면에 보일 원격 접속 상태.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RemoteView {
    pub enabled: bool,
    pub addr: String,
    pub url: String,
    /// 휴대폰이 여는 주소(설정의 `url`, 없으면 `http://<addr>`).
    pub base_url: String,
    pub exposed: bool,
    /// 게이트웨이가 지금 도는가.
    pub running: bool,
    pub service: Option<Status>,
    /// 새 워크스페이스를 만들 수 있는 폴더(`~`를 푼 경로).
    pub roots: Vec<String>,
    pub devices: Vec<DeviceRow>,
    pub workspaces: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceRow {
    pub id: String,
    pub name: String,
    pub last_seen: u64,
}

/// 막 만든 연결 코드(한 번만 보인다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairView {
    pub code: String,
    pub url: String,
    pub expires: u64,
    pub qr: Vec<Vec<bool>>,
}

pub fn paths() -> Result<Paths> {
    Paths::from_env()
}

/// 지금 상태를 읽는다.
pub fn load(p: &Paths, runner: &mut dyn Runner) -> Result<RemoteView> {
    let cfg = Config::load(p)?;
    let devices = store::Devices::load(p)?
        .devices
        .into_iter()
        .map(|d| DeviceRow {
            id: d.id,
            name: d.name,
            last_seen: d.last_seen.max(d.created),
        })
        .collect();
    Ok(RemoteView {
        enabled: cfg.enabled,
        base_url: cfg.base_url(),
        exposed: cfg.exposed(),
        addr: cfg.addr.clone(),
        url: cfg.url.clone(),
        running: gateway::running(p).is_some(),
        service: gateway::service_status(p, runner),
        roots: cfg
            .root_dirs()
            .iter()
            .map(|r| r.display().to_string())
            .collect(),
        devices,
        workspaces: store::Registry::load(p)
            .unwrap_or_default()
            .workspaces
            .len(),
    })
}

/// 켜거나 끈다. 켤 때 함께 깔린 `jadecode` CLI가 없으면 서비스 없이 켜고 그 사실을 알린다.
pub fn set_enabled(p: &Paths, on: bool, runner: &mut dyn Runner) -> Result<String> {
    if !on {
        gateway::disable(p, runner)?;
        return Ok("원격 접속을 껐습니다".into());
    }
    match crate::local::service_exe() {
        Ok(exe) => {
            crate::local::augment_path();
            gateway::enable(p, &exe, true, runner)?;
            Ok("원격 접속을 켰습니다. 휴대폰을 연결하세요".into())
        }
        Err(_) => {
            gateway::enable(p, std::path::Path::new("/"), false, runner)?;
            Ok("설정은 켰지만 jadecode CLI를 찾지 못해 서비스로 띄우지 못했습니다. 터미널에서 jadecode remote serve를 실행하세요".into())
        }
    }
}

/// 주소와 휴대폰 주소를 바꾼다. 떠 있는 게이트웨이는 다시 띄워야 새 주소로 받는다.
pub fn save_addr(p: &Paths, addr: &str, url: &str) -> Result<()> {
    let addr = addr.trim();
    let url = url.trim();
    addr.parse::<std::net::SocketAddr>()
        .map_err(|_| anyhow::anyhow!("주소는 127.0.0.1:7391 꼴이어야 합니다"))?;
    if !url.is_empty() && !url.starts_with("https://") && !url.starts_with("http://") {
        anyhow::bail!("휴대폰 주소는 https://로 시작해야 합니다");
    }
    let mut cfg = Config::load(p)?;
    cfg.addr = addr.to_string();
    cfg.url = url.to_string();
    cfg.save(p)
}

/// 만들 수 있는 폴더를 더하거나(`add`) 뺀다.
pub fn edit_root(p: &Paths, dir: &str, add: bool) -> Result<()> {
    let dir = dir.trim();
    if dir.is_empty() {
        anyhow::bail!("폴더를 적어 주세요");
    }
    if add && !(dir.starts_with('/') || dir.starts_with("~/") || dir == "~") {
        anyhow::bail!("절대 경로(/… 또는 ~/…)로 적어 주세요");
    }
    let mut cfg = Config::load(p)?;
    if cfg.roots.is_empty() {
        // 기본 폴더를 목록에 적어 두고 고친다.
        cfg.roots = cfg
            .root_dirs()
            .iter()
            .map(|r| r.display().to_string())
            .collect();
    }
    if add {
        if !cfg.roots.iter().any(|r| r == dir) {
            cfg.roots.push(dir.to_string());
        }
    } else {
        cfg.roots.retain(|r| r != dir);
        if cfg.roots.is_empty() {
            anyhow::bail!("하나는 남겨 두어야 합니다");
        }
    }
    cfg.save(p)
}

/// 새 연결 코드와 QR.
pub fn pair(p: &Paths) -> Result<PairView> {
    let cfg = Config::load(p)?;
    if !cfg.enabled {
        anyhow::bail!("먼저 원격 접속을 켜세요");
    }
    let (code, expires) = store::new_pairing(p)?;
    let url = gateway::pair_url(&cfg, &code);
    let qr = gateway::qr_modules(&url).unwrap_or_default();
    Ok(PairView {
        code: store::show_code(&code),
        url,
        expires,
        qr,
    })
}

pub fn revoke(p: &Paths, id: &str) -> Result<bool> {
    gateway::api::manage::revoke(p, id)
}

/// 화면 찍기용 데모 값(파일을 읽거나 쓰지 않는다).
#[doc(hidden)]
pub fn demo() -> (RemoteView, PairView) {
    let now = jc_core::event::now_ms();
    let base = "https://studio-mac.tail4c2e.ts.net";
    let code = "7KQM4XHD9RTW2PLN";
    let url = format!("{base}/#pair={code}");
    let v = RemoteView {
        enabled: true,
        addr: "127.0.0.1:7391".into(),
        url: base.into(),
        base_url: base.into(),
        exposed: false,
        running: true,
        service: Some(Status {
            installed: true,
            loaded: true,
            running: true,
            starting: false,
            pid: Some(4120),
        }),
        roots: vec!["~/jadecode".into(), "~/work".into()],
        devices: vec![
            DeviceRow {
                id: "d3f2a19c4e01".into(),
                name: "아이폰".into(),
                last_seen: now - 3 * 60 * 1000,
            },
            DeviceRow {
                id: "d9c0b27a51e8".into(),
                name: "아이패드".into(),
                last_seen: now - 2 * 86_400_000,
            },
        ],
        workspaces: 3,
    };
    let pv = PairView {
        code: store::show_code(code),
        qr: gateway::qr_modules(&url).unwrap_or_default(),
        url,
        expires: now + store::PAIR_TTL_MS,
    };
    (v, pv)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jc_server::service::DryRun;

    #[test]
    fn settings_round_trip_in_a_temp_config_dir() {
        let tmp = jc_core::testkit::TempRoot::new("jcrm");
        let p = Paths::at(tmp.path().join("cfg"));
        let mut run = DryRun::new(false);
        let v = load(&p, &mut run).unwrap();
        assert!(!v.enabled);
        assert_eq!(v.addr, "127.0.0.1:7391");
        assert!(pair(&p).is_err(), "꺼져 있으면 코드를 만들지 않는다");
        gateway::enable(&p, std::path::Path::new("/bin/sh"), false, &mut run).unwrap();
        save_addr(&p, "127.0.0.1:7400", "https://box.tail1.ts.net").unwrap();
        assert!(save_addr(&p, "nope", "").is_err());
        let r = tmp.path().join("ws-root").display().to_string();
        edit_root(&p, &r, true).unwrap();
        assert!(edit_root(&p, "relative/dir", true).is_err());
        let pv = pair(&p).unwrap();
        assert!(
            pv.url.starts_with("https://box.tail1.ts.net/#pair="),
            "{}",
            pv.url
        );
        assert!(!pv.qr.is_empty());
        let v = load(&p, &mut run).unwrap();
        assert!(v.enabled && !v.exposed);
        assert!(v.roots.contains(&r), "{:?}", v.roots);
        // 코드는 해시로만 남는다.
        let raw: String = pv.code.chars().filter(|c| *c != '-').collect();
        let stored = std::fs::read_to_string(p.pairing()).unwrap();
        assert!(!stored.contains(&raw));
    }
}
