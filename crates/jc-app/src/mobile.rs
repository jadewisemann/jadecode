//! 휴대폰 진입점: 짝짓기 → 저장한 토큰으로 서버에 붙기 → 데스크톱과 같은 셸.
//!
//! - 처음에는 짝짓기 화면이 뜬다. 서버 머신에서 `jadecode pair`가 보여 준 QR을 카메라로 찍으면
//!   `jadecode://pair?…` 링크로 앱이 열리고 바로 짝짓는다. 주소를 붙여 넣어도 된다.
//! - 짝지은 결과(서버 주소·기기 토큰)는 앱 데이터 폴더의 `paired.json`에 둔다(앱만 읽는 폴더,
//!   unix에서는 0600). 호스트가 [`Vault`]를 주면(Android Keystore) 토큰은 봉인해서만 쓴다.
//!   다음 실행부터는 이 파일로 곧장 붙는다.
//! - 붙지 못하면 다시 시도하거나 짝을 끊고 처음부터 할 수 있다. 설정 화면에서도 짝을 끊는다.
//!
//! 서버와 이야기하는 일은 std 스레드의 tokio 런타임이 하고, 결과는 채널로 엔진 스레드에 넘긴다.

use crate::bridge::{self, Boot};
use crate::parts::rgb;
use crate::parts::*;
use crate::shell;
use crate::state::BackendInfo;
use jc_client_core::controller::{Client, NoHost};
use jc_client_core::pair::{self, DeviceInfo, PairUri, Paired};
use nsh_core::platform::Os;
use nsh_core::prelude::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// 휴대폰 앱이 지금 어느 단계에 있는가. `global::<Gate>()`로 어디서나 읽고 바꾼다.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Gate {
    /// 짝짓기 화면. 앞서 실패했으면 까닭을 보인다.
    #[default]
    Pairing,
    PairFailed(String),
    /// 서버에 붙는 중.
    Connecting(String),
    /// 저장한 짝으로 붙지 못했다(서버가 꺼졌거나 토큰이 해지됐다).
    Offline(String),
    /// 셸이 떠 있다.
    Ready,
}

// ---------- 저장 ----------

/// 짝 정보를 둘 파일 이름.
pub const STORE_FILE: &str = "paired.json";

static STORE_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// 짝 정보를 둘 폴더를 정한다(시험·특별한 호스트). 정하지 않으면 nsh의 앱 데이터 폴더를 쓴다.
pub fn set_store_dir(dir: impl Into<PathBuf>) {
    if let Ok(mut g) = STORE_DIR.lock() {
        *g = Some(dir.into());
    }
}

/// 짝 정보 파일 경로. 엔진 스레드에서 부른다(앱 데이터 폴더는 엔진이 안다).
fn store_path() -> Option<PathBuf> {
    let dir = STORE_DIR
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .or_else(nsh_core::element::data_dir)?;
    Some(dir.join(STORE_FILE))
}

/// [`Vault::open`]의 답: `Ok(Some)` 열었다, `Ok(None)` 다시는 열 수 없다, `Err` 지금은 답이 없다.
pub type Opened = Result<Option<Vec<u8>>, String>;

/// 기기 토큰을 플랫폼의 보안 저장소 키로 봉인하고 여는 길(Android는 Keystore의 AES-GCM 키,
/// `jc-android`가 준다). 키는 저장소 밖으로 나오지 않으므로 파일만 빼 가서는 토큰을 쓸 수 없다.
#[derive(Clone, Copy)]
pub struct Vault {
    pub seal: fn(&[u8]) -> Result<Vec<u8>, String>,
    /// `Ok(None)`: 이 값은 다시는 열리지 않는다(키가 바뀌었거나 사라짐, 값이 깨짐).
    /// `Err`: 저장소가 지금 답하지 않는다(나중에 다시 해 볼 만하다).
    pub open: fn(&[u8]) -> Opened,
    /// 짝을 끊을 때 저장소에 남은 것을 지운다(키 하나로 봉인만 하는 저장소는 할 일이 없다).
    pub forget: fn(),
}

static VAULT: OnceLock<Vault> = OnceLock::new();

static LAUNCH_LINK: Mutex<Option<String>> = Mutex::new(None);

/// 앱이 뜰 때 들어온 것으로 칠 링크. 시스템이 링크로 앱을 열 수 없는 곳의 대역이다(iOS
/// 시뮬레이터의 `simctl openurl`은 "열겠습니까?" 창에서 멈춘다). 루트가 처음 그려질 때 한 번 쓴다.
pub fn set_launch_link(link: String) {
    if let Ok(mut l) = LAUNCH_LINK.lock() {
        *l = Some(link);
    }
}

/// 호스트가 한 번 부른다. 부르지 않으면(데스크톱 `--phone` 등) 토큰을 파일에 그대로 둔다.
pub fn set_vault(vault: Vault) {
    let _ = VAULT.set(vault);
}

/// 저장한 짝을 읽은 결과.
#[derive(Debug)]
pub enum Loaded {
    /// 읽었다. `plain`이면 토큰이 봉인되지 않은 채 파일에 있다(봉인 전에 쓴 파일, 봉인 실패).
    Ok { paired: Paired, plain: bool },
    /// 없거나 깨졌거나 봉인이 다시는 열리지 않는다: 다시 짝짓는다.
    NeedsPairing,
    /// 보안 저장소가 지금 답하지 않는다: 파일은 그대로 두고 다시 시도하게 한다.
    /// 여기서 짝짓기로 보내면 사람이 다시 짝지어 서버에 쓰지 않는 기기 기록이 남는다.
    Unavailable(String),
}

/// 저장한 짝을 읽는다.
pub fn load(path: &Path) -> Loaded {
    load_with(path, VAULT.get())
}

fn load_with(path: &Path, vault: Option<&Vault>) -> Loaded {
    let Some(v) = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
    else {
        return Loaded::NeedsPairing;
    };
    let s = |k: &str| v[k].as_str().map(str::to_string);
    let (token, plain) = match s("token_sealed") {
        Some(sealed) => {
            let Some(sealed) = from_hex(&sealed) else {
                return Loaded::NeedsPairing;
            };
            let Some(vault) = vault else {
                return Loaded::Unavailable("이 기기에는 보안 저장소가 없습니다".into());
            };
            match (vault.open)(&sealed) {
                Ok(Some(t)) => match String::from_utf8(t) {
                    Ok(t) => (t, false),
                    Err(_) => return Loaded::NeedsPairing,
                },
                Ok(None) => {
                    log::warn!("paired.json: the sealed token no longer opens");
                    return Loaded::NeedsPairing;
                }
                Err(e) => {
                    log::warn!("paired.json: keystore unavailable: {e}");
                    return Loaded::Unavailable(e);
                }
            }
        }
        None => match s("token") {
            Some(t) => (t, true),
            None => return Loaded::NeedsPairing,
        },
    };
    let Some(url) = s("url") else {
        return Loaded::NeedsPairing;
    };
    let paired = Paired {
        url,
        token,
        device_id: s("device_id").unwrap_or_default(),
        workspace_id: s("workspace_id").unwrap_or_default(),
        scopes: v["scopes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
    };
    Loaded::Ok { paired, plain }
}

/// 짝을 저장한다. 임시 파일에 쓰고 바꿔 끼워, 쓰다 멈춰도 반쪽 파일이 남지 않는다.
/// 봉인할 수 있으면 토큰은 `token_sealed`로만 쓴다. 봉인이 실패하면 예전처럼 그대로 쓴다
/// (앱만 읽는 폴더, 0600). 짝짓기가 저장소 고장으로 막히지 않게 하려는 것이다.
pub fn save(path: &Path, p: &Paired) -> std::io::Result<()> {
    save_with(path, p, VAULT.get())
}

fn save_with(path: &Path, p: &Paired, vault: Option<&Vault>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut body = json!({
        "url": p.url, "device_id": p.device_id,
        "workspace_id": p.workspace_id, "scopes": p.scopes,
    });
    match vault.map(|v| (v.seal)(p.token.as_bytes())) {
        Some(Ok(sealed)) => body["token_sealed"] = to_hex(&sealed).into(),
        Some(Err(e)) => {
            log::warn!("paired.json: cannot seal the token, storing it as is: {e}");
            body["token"] = p.token.clone().into();
        }
        None => body["token"] = p.token.clone().into(),
    }
    let tmp = path.with_extension("json.tmp");
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp)?;
        f.write_all(serde_json::to_string_pretty(&body)?.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// 이 기기의 짝을 지우고 짝짓기 화면으로 돌아간다(설정의 "짝 끊기").
/// 서버 쪽 기기 기록은 남는다. 서버에서 `jadecode devices revoke`로 지운다.
pub fn forget() {
    if let Some(p) = store_path() {
        let _ = std::fs::remove_file(p);
    }
    if let Some(v) = VAULT.get() {
        (v.forget)();
    }
    global::<Gate>().set(Gate::Pairing);
}

// ---------- 연결 ----------

enum Job {
    /// QR 주소로 짝짓고 저장한 뒤 붙는다.
    Pair {
        uri: String,
        device: DeviceInfo,
        store: Option<PathBuf>,
    },
    /// 저장한 짝으로 붙는다. `reseal`이면 붙은 뒤 그 파일을 봉인해 다시 쓴다(봉인 전에 쓴 파일).
    Resume {
        paired: Paired,
        reseal: Option<PathBuf>,
    },
}

/// 서버 주소에서 사람이 읽을 이름("100.64.0.2:7700").
fn host_of(url: &str) -> String {
    url.trim_start_matches("ws://")
        .trim_start_matches("wss://")
        .split('/')
        .next()
        .unwrap_or(url)
        .to_string()
}

/// 서버 스레드에서 돈다: 짝짓기(필요하면) → 보드 열기 → 동작·구독 스레드 시작.
fn connect(job: Job) -> Result<Boot, (bool, String)> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| (false, format!("{e}")))?;
    let (paired, fresh, reseal) = match job {
        Job::Pair { uri, device, store } => {
            let p = rt
                .block_on(pair::pair(&uri, &device))
                .map_err(|e| (true, format!("{e:#}")))?;
            if let Some(path) = store
                && let Err(e) = save(&path, &p)
            {
                log::warn!("짝 정보를 저장하지 못했다: {e}");
            }
            (p, true, None)
        }
        Job::Resume { paired, reseal } => (paired, false, reseal),
    };
    let conn = paired.connection();
    let board = rt
        .block_on(conn.open())
        .map_err(|e| (fresh, format!("{e:#}")))?;
    // 토큰이 서버에서 통한 뒤에 봉인해 다시 쓴다. 이 스레드에서 하면 Keystore 호출이 화면을 막지 않는다.
    if let Some(path) = reseal
        && let Err(e) = save(&path, &paired)
    {
        log::warn!("paired.json: could not reseal the token: {e}");
    }
    drop(rt);
    let client = Client::start(board, conn, Arc::new(NoHost));
    Ok(Boot::from_client(
        client,
        BackendInfo {
            label: format!("원격 · {}", host_of(&paired.url)),
            embedded: false,
            paired: true,
            listening: None,
        },
    ))
}

/// 이 기기를 서버에 소개하는 말.
fn device_info(name: &str) -> DeviceInfo {
    let platform = match nsh_core::element::try_os() {
        Some(Os::Android) => "android",
        Some(Os::Ios) => "ios",
        Some(Os::MacOs) => "macos",
        Some(Os::Windows) => "windows",
        _ => "linux",
    };
    DeviceInfo {
        name: name.trim().to_string(),
        platform: platform.into(),
        app_version: env!("CARGO_PKG_VERSION").into(),
    }
}

fn default_device_name() -> String {
    match nsh_core::element::try_os() {
        Some(Os::Android) => "Android 휴대폰".into(),
        Some(Os::Ios) => "iPhone".into(),
        _ => "휴대폰".into(),
    }
}

// ---------- 화면 ----------

/// 앱 id(Android 패키지 이름과 같다).
pub const APP_ID: &str = "dev.jadewisemann.jadecode";

/// 휴대폰 앱의 루트: 앱 id, 받을 링크 스킴(`jadecode://pair`), 어두운 모양.
/// Android 진입점(`jc-android`)이 이것을 띄운다.
pub fn root() -> nsh_core::element::Root {
    nsh_core::element::Root::of::<Phone>()
        .app_id(APP_ID)
        .url_schemes(["jadecode"])
        .appearance(nsh_core::platform::Appearance::Dark)
}

/// 휴대폰 앱의 루트 컴포넌트.
#[component]
pub fn Phone() -> impl IntoElement {
    crate::appearance::init();
    // 데스크톱(`jadecode-app --phone`)에서는 휴대폰 크기 창 하나에, 휴대폰에서는 화면 전체에 그린다.
    if nsh_core::element::os().is_desktop()
        && nsh_core::element::idiom() != nsh_core::platform::Idiom::Terminal
    {
        nsh_core::element::desktop::window()
            .id("main")
            .title("jadecode (휴대폰)")
            .default_size(size(px(390.), px(844.)))
            .content(|| phone_body().into_element())
            .into_element()
    } else {
        phone_body().into_element()
    }
}

fn phone_body() -> impl IntoElement {
    let gate = global::<Gate>();
    let uri = signal(String::new());
    let name = signal(default_device_name());

    // 서버 스레드 → 엔진 스레드.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Result<Boot, (bool, String)>>();
    spawn(async move {
        while let Some(r) = rx.recv().await {
            match r {
                Ok(boot) => {
                    bridge::install(boot);
                    gate.set(Gate::Ready);
                }
                // 짝짓기 도중 실패: 짝짓기 화면에 까닭을 보인다.
                Err((true, e)) => gate.set(Gate::PairFailed(e)),
                // 저장한 짝으로 붙지 못함: 다시 시도하거나 짝을 끊는다.
                Err((false, e)) => gate.set(Gate::Offline(e)),
            }
        }
    });
    let run = {
        let tx = tx.clone();
        move |job: Job| {
            let tx = tx.clone();
            let _ = std::thread::Builder::new()
                .name("jc-phone-connect".into())
                .spawn(move || {
                    let _ = tx.send(connect(job));
                });
        }
    };
    let begin_pair = {
        let run = run.clone();
        move || {
            let text = uri.get_untracked();
            if let Err(e) = PairUri::parse(&text) {
                gate.set(Gate::PairFailed(format!("{e}")));
                return;
            }
            gate.set(Gate::Connecting("짝짓는 중…".into()));
            run(Job::Pair {
                uri: text.trim().to_string(),
                device: device_info(&name.get_untracked()),
                store: store_path(),
            });
        }
    };
    let resume = {
        let run = run.clone();
        move || {
            let Some(path) = store_path() else {
                gate.set(Gate::Pairing);
                return;
            };
            match load(&path) {
                Loaded::Ok { paired, plain } => {
                    gate.set(Gate::Connecting(format!(
                        "{}에 붙는 중…",
                        host_of(&paired.url)
                    )));
                    let reseal = (plain && VAULT.get().is_some()).then_some(path);
                    run(Job::Resume { paired, reseal });
                }
                Loaded::NeedsPairing => gate.set(Gate::Pairing),
                Loaded::Unavailable(e) => {
                    gate.set(Gate::Offline(format!("보안 저장소를 열지 못했습니다: {e}")))
                }
            }
        }
    };

    // 처음 뜰 때: 저장한 짝이 있으면 곧장 붙는다.
    if !matches!(gate.get_untracked(), Gate::Ready) {
        resume();
    }

    // QR을 카메라로 찍어 들어온 `jadecode://pair` 링크.
    let take_link = {
        let begin_pair = begin_pair.clone();
        move |link: String| {
            if link.starts_with("jadecode://pair") {
                uri.set(link);
                if matches!(gate.get_untracked(), Gate::Pairing | Gate::PairFailed(_)) {
                    begin_pair();
                }
            }
        }
    };
    if let Some(link) = LAUNCH_LINK.lock().ok().and_then(|mut l| l.take()) {
        take_link(link);
    }
    spawn(async move {
        loop {
            let link = nsh_core::element::next_url_scheme_open().await;
            if link.is_empty() {
                break;
            }
            take_link(link);
        }
    });

    // 단계가 바뀔 때마다 그 단계 화면을 새로 그린다: 카드가 떠오르며 나타나고(`card`), 셸은 스며든다.
    view()
        .flex_1()
        .flex_col()
        // 외형을 바꾸면 바탕도 새 테마로(셸은 스스로 다시 그린다).
        .bg(move || {
            crate::appearance::get();
            rgb(BG)
        })
        .child(dynamic(move || match gate.get() {
            Gate::Ready => {
                bridge::mount();
                view()
                    .flex_1()
                    .flex_col()
                    .bind_motion(&motion().entering(fade_in()))
                    .child(shell::shell())
                    .into_element()
            }
            Gate::Pairing => pair_screen(uri, name, None, begin_pair.clone()).into_element(),
            Gate::PairFailed(e) => {
                pair_screen(uri, name, Some(e), begin_pair.clone()).into_element()
            }
            Gate::Connecting(what) => connecting(what).into_element(),
            Gate::Offline(e) => offline(e, resume.clone()).into_element(),
        }))
}

/// 가운데 맞춘 좁은 카드 모양 칸(휴대폰 폭에 맞고, 넓은 창에서도 가운데에 선다).
fn frame() -> View {
    let inset = safe_area();
    view()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .pt(px(inset.top.0 + SP_6))
        .pb(px(inset.bottom.0 + SP_6))
        .px(sp(SP_5))
}

/// 단계 화면의 카드(대화상자와 같은 면). 단계가 바뀌어 새로 그려질 때 떠오르며 나타난다.
fn card() -> View {
    view()
        .w_full()
        .max_w(px(420.))
        .flex_col()
        .gap(px(18.))
        .p(sp(SP_5))
        .rounded(rad(R_XL))
        .bg(rgb(OVERLAY))
        .border_1()
        .border_color(rgb(LINE))
        .bind_motion(&rising())
}

/// 상표 줄(데스크톱 사이드바와 같은 표시).
fn brand_row() -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .child(brand_mark(28.))
        .child(txt(FS_TITLE, TEXT, "jadecode").font_weight(W_SEMI))
}

/// 이름표와 칸 한 묶음(사이 6).
fn group(label: &'static str, field: impl IntoElement) -> View {
    view()
        .flex_col()
        .gap(px(6.))
        .child(section(label))
        .child(field)
}

/// 읽는 설명 글(한국어가 빽빽하지 않게 줄 간격을 둔다).
fn para(color: u32, t: impl Into<SharedString>) -> Text {
    txt(FS_SM, color, t).line_height(lh(20.))
}

/// 오류 상자: 옅은 빨강 면에 경고 아이콘과 글. 떠오르며 나타난다.
fn error_box(e: String) -> View {
    view()
        .flex_row()
        .items_start()
        .gap(sp(SP_2))
        .p(px(10.))
        .rounded(rad(R_MD))
        .bg(rgba_of(RED, 0.08))
        .border_1()
        .border_color(rgba_of(RED, 0.3))
        .bind_motion(&rising())
        .child(view().pt(px(1.)).child(icon(Icon::Warning, 16., RED)))
        .child(
            txt(FS_SM, TEXT, e)
                .line_height(lh(19.))
                .selectable(true)
                .flex_1()
                .min_w(px(0.)),
        )
}

fn field(id: &'static str, value: Signal<String>, placeholder: &'static str) -> Input {
    input_box(
        nsh_base::input()
            .test_id(id)
            .value(value)
            .on_change(move |t: &str| value.set(t.to_string()))
            .placeholder(placeholder),
    )
    .py(px(10.))
}

fn pair_screen(
    uri: Signal<String>,
    name: Signal<String>,
    error: Option<String>,
    go: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    let mut c = card()
        .test_id("pair")
        .child(brand_row())
        .child(
            view()
                .flex_col()
                .gap(px(6.))
                .child(txt(FS_BODY, TEXT, "서버와 짝짓기").font_weight(W_SEMI))
                .child(para(
                    MUTED,
                    "서버 머신에서 `jadecode pair`를 실행하면 QR이 나옵니다. 휴대폰 카메라로 찍으면 이 앱이 열리며 바로 짝짓습니다. 주소를 복사해 붙여 넣어도 됩니다.",
                )),
        )
        .child(group(
            "짝짓기 주소",
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(field("pair-uri", uri, "jadecode://pair?host=…#code=…").flex_1())
                .child(
                    btn_sm("붙여넣기", Btn::Secondary)
                        .test_id("pair-paste")
                        .on_press(move || {
                            spawn(async move {
                                let t = nsh_core::element::clipboard_text().await;
                                if !t.trim().is_empty() {
                                    uri.set(t.trim().to_string());
                                }
                            });
                        }),
                ),
        ))
        .child(group(
            "이 기기 이름",
            field("pair-device", name, "서버의 기기 목록에 보일 이름"),
        ));
    if let Some(e) = error {
        c = c.child(error_box(e).test_id("pair-error"));
    }
    frame().child(c.child(btn("짝짓기", Btn::Primary).test_id("pair-go").on_press(go)))
}

fn connecting(what: String) -> impl IntoElement {
    frame().child(
        card().test_id("connecting").child(brand_row()).child(
            view()
                .flex_col()
                .gap(px(6.))
                .child(
                    // 멈춘 것처럼 보이지 않게 도는 고리를 붙인다.
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.))
                        .child(spinner(16., ACCENT))
                        .child(txt(FS_BODY, TEXT, what)),
                )
                .child(para(
                    FAINT,
                    "서버가 응답하지 않으면 잠시 뒤 다시 알려 드립니다.",
                )),
        ),
    )
}

fn offline(error: String, retry: impl Fn() + Clone + 'static) -> impl IntoElement {
    frame().child(
        card()
            .test_id("offline")
            .child(brand_row())
            .child(
                view()
                    .flex_col()
                    .gap(px(10.))
                    .child(txt(FS_BODY, TEXT, "서버에 붙지 못했습니다").font_weight(W_SEMI))
                    .child(error_box(error))
                    .child(para(
                        MUTED,
                        "서버가 꺼져 있거나 같은 네트워크(Tailscale 등)에 있지 않을 수 있습니다. 서버에서 이 기기를 해지했다면 짝을 끊고 다시 짝지으세요.",
                    )),
            )
            .child(
                view()
                    .flex_row()
                    .gap(sp(SP_2))
                    .child(
                        btn("다시 시도", Btn::Primary)
                            .test_id("retry")
                            .on_press(retry),
                    )
                    .child(
                        btn("짝 끊기", Btn::Secondary)
                            .test_id("unpair")
                            .on_press(forget),
                    ),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_pairing_round_trips() {
        let dir = std::env::temp_dir().join(format!("jc-phone-{}", std::process::id()));
        let path = dir.join(STORE_FILE);
        let p = Paired {
            url: "ws://100.64.0.2:7700/jadecode".into(),
            token: "jcd_secret".into(),
            device_id: "d1".into(),
            workspace_id: "w1".into(),
            scopes: vec!["act".into()],
        };
        save(&path, &p).unwrap();
        let back = loaded(load_with(&path, None));
        assert_eq!(back.url, p.url);
        assert_eq!(back.token, p.token);
        assert_eq!(back.scopes, p.scopes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(host_of(&p.url), "100.64.0.2:7700");
        std::fs::write(&path, "{").unwrap();
        assert!(matches!(load_with(&path, None), Loaded::NeedsPairing));
        assert!(matches!(
            load_with(&dir.join("none.json"), None),
            Loaded::NeedsPairing
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn loaded(l: Loaded) -> Paired {
        match l {
            Loaded::Ok { paired, .. } => paired,
            other => panic!("{other:?}"),
        }
    }

    // 시험용 봉인: 앞에 표지를 붙이고 바이트를 뒤집는다(표지가 다르면 다른 키로 본다).
    fn fake_seal(b: &[u8]) -> Result<Vec<u8>, String> {
        Ok([b"v1".as_slice(), &b.iter().map(|x| !x).collect::<Vec<_>>()].concat())
    }
    fn fake_open(b: &[u8]) -> Opened {
        Ok(b.strip_prefix(b"v1")
            .map(|body| body.iter().map(|x| !x).collect()))
    }
    fn wrong_key(_: &[u8]) -> Opened {
        Ok(None)
    }
    fn busy(_: &[u8]) -> Opened {
        Err("keystore busy".into())
    }
    fn broken(_: &[u8]) -> Result<Vec<u8>, String> {
        Err("keystore unavailable".into())
    }

    #[test]
    fn sealed_token_stays_off_disk() {
        let dir = std::env::temp_dir().join(format!("jc-phone-seal-{}", std::process::id()));
        let path = dir.join(STORE_FILE);
        let p = Paired {
            url: "ws://100.64.0.2:7700/jadecode".into(),
            token: "jcd_secret".into(),
            device_id: "d1".into(),
            workspace_id: "w1".into(),
            scopes: vec!["act".into()],
        };
        let vault = Vault {
            seal: fake_seal,
            open: fake_open,
            forget: || {},
        };
        save_with(&path, &p, Some(&vault)).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("jcd_secret"), "{raw}");
        assert!(raw.contains("token_sealed"), "{raw}");
        match load_with(&path, Some(&vault)) {
            Loaded::Ok { paired, plain } => {
                assert_eq!(paired.token, "jcd_secret");
                assert!(!plain);
            }
            other => panic!("{other:?}"),
        }
        // 다른 키(앱을 다시 깔아 키가 사라짐)면 다시 짝짓는다.
        let other = Vault {
            seal: fake_seal,
            open: wrong_key,
            forget: || {},
        };
        assert!(matches!(
            load_with(&path, Some(&other)),
            Loaded::NeedsPairing
        ));
        // 저장소가 잠깐 답하지 않거나 없으면 파일을 두고 다시 시도하게 한다.
        let flaky = Vault {
            seal: fake_seal,
            open: busy,
            forget: || {},
        };
        assert!(matches!(
            load_with(&path, Some(&flaky)),
            Loaded::Unavailable(_)
        ));
        assert!(matches!(load_with(&path, None), Loaded::Unavailable(_)));
        // 봉인이 실패하면 그대로 쓰고, 그 파일은 봉인 없이도 읽힌다(예전 파일과 같다).
        let failing = Vault {
            seal: broken,
            open: busy,
            forget: || {},
        };
        save_with(&path, &p, Some(&failing)).unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("token_sealed")
        );
        match load_with(&path, None) {
            Loaded::Ok { paired, plain } => {
                assert_eq!(paired.token, "jcd_secret");
                assert!(plain, "봉인되지 않은 파일은 다시 봉인할 대상이다");
            }
            other => panic!("{other:?}"),
        }
        // 다시 봉인하면(붙은 뒤 connect가 하는 일) 토큰이 파일에서 사라진다.
        save_with(&path, &p, Some(&vault)).unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("jcd_secret")
        );
        assert_eq!(
            from_hex(&to_hex(&[0, 1, 0xab, 0xff])),
            Some(vec![0, 1, 0xab, 0xff])
        );
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
