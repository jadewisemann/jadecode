//! 세션, 실패 횟수 제한, 보안 기록.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 세션 쿠키 이름(짧게 산다, 메모리에만 있다).
pub const SESSION_COOKIE: &str = "jc_s";
/// 기기 쿠키 이름(오래 산다, 로그인에만 쓴다).
pub const DEVICE_COOKIE: &str = "jc_d";
/// 세션 수명.
pub const SESSION_TTL: Duration = Duration::from_secs(12 * 3600);
/// 실패를 세는 창.
pub const FAIL_WINDOW: Duration = Duration::from_secs(10 * 60);
/// 창 안에서 주소 하나가 틀릴 수 있는 횟수.
pub const FAIL_PER_ADDR: usize = 5;
/// 창 안에서 모두 합쳐 틀릴 수 있는 횟수.
pub const FAIL_GLOBAL: usize = 30;

#[derive(Debug, Clone)]
pub struct Session {
    pub device: String,
    pub name: String,
    pub csrf: String,
    pub expires: Instant,
}

/// 메모리 세션 표.
#[derive(Default)]
pub struct Sessions {
    map: Mutex<HashMap<String, Session>>,
}

impl Sessions {
    /// 새 세션: (쿠키 값, CSRF 토큰).
    pub fn open(&self, device: &str, name: &str) -> (String, String) {
        let token = super::store::random_hex(32);
        let csrf = super::store::random_hex(16);
        let mut m = self.map.lock().unwrap();
        let now = Instant::now();
        m.retain(|_, s| s.expires > now);
        m.insert(
            token.clone(),
            Session {
                device: device.into(),
                name: name.into(),
                csrf: csrf.clone(),
                expires: now + SESSION_TTL,
            },
        );
        (token, csrf)
    }

    pub fn get(&self, token: &str) -> Option<Session> {
        let m = self.map.lock().unwrap();
        // 해시 표 찾기는 길이·내용에 따라 시간이 달라도 토큰 자체를 드러내지 않는다(키는 무작위 256비트).
        m.get(token).filter(|s| s.expires > Instant::now()).cloned()
    }

    pub fn close(&self, token: &str) {
        self.map.lock().unwrap().remove(token);
    }

    /// 지운 기기의 세션을 모두 닫는다.
    pub fn drop_device(&self, device: &str) {
        self.map.lock().unwrap().retain(|_, s| s.device != device);
    }

    /// 이 기기 id들만 남긴다(다른 프로세스가 기기를 지웠을 때).
    pub fn keep_devices(&self, ids: &[String]) {
        self.map
            .lock()
            .unwrap()
            .retain(|_, s| ids.contains(&s.device));
    }
}

/// 실패 횟수 제한: 주소마다, 그리고 모두 합쳐.
#[derive(Default)]
pub struct Limiter {
    fails: Mutex<Vec<(IpAddr, Instant)>>,
}

impl Limiter {
    /// 지금 막혀 있는가.
    pub fn blocked(&self, ip: IpAddr) -> bool {
        let mut f = self.fails.lock().unwrap();
        let now = Instant::now();
        f.retain(|(_, t)| now.duration_since(*t) < FAIL_WINDOW);
        f.len() >= FAIL_GLOBAL || f.iter().filter(|(a, _)| *a == ip).count() >= FAIL_PER_ADDR
    }

    pub fn fail(&self, ip: IpAddr) {
        self.fails.lock().unwrap().push((ip, Instant::now()));
    }
}

/// 보안 기록. 같은 종류는 10초에 한 줄만 쓰고, 그 사이 건너뛴 수를 다음 줄에 붙인다.
#[derive(Default)]
pub struct SecLog {
    last: Mutex<HashMap<&'static str, (Instant, u64)>>,
}

impl SecLog {
    pub fn note(&self, what: &'static str, detail: &str) {
        let mut m = self.last.lock().unwrap();
        let now = Instant::now();
        let e = m.entry(what).or_insert((now - Duration::from_secs(60), 0));
        if now.duration_since(e.0) < Duration::from_secs(10) {
            e.1 += 1;
            return;
        }
        let skipped = std::mem::take(&mut e.1);
        e.0 = now;
        let more = if skipped > 0 {
            format!(" (그사이 {skipped}번 더)")
        } else {
            String::new()
        };
        eprintln!(
            "[remote] {} {what}: {}{more}",
            jc_core::event::now_ms(),
            detail.replace(['\r', '\n'], " ")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_blocks_per_address_then_globally() {
        let l = Limiter::default();
        let a: IpAddr = "10.0.0.1".parse().unwrap();
        let b: IpAddr = "10.0.0.2".parse().unwrap();
        for _ in 0..FAIL_PER_ADDR {
            assert!(!l.blocked(a));
            l.fail(a);
        }
        assert!(l.blocked(a));
        assert!(!l.blocked(b));
        for i in 0..FAIL_GLOBAL {
            l.fail(format!("10.1.0.{}", i % 250).parse().unwrap());
        }
        assert!(l.blocked(b));
    }

    #[test]
    fn sessions_expire_with_their_device() {
        let s = Sessions::default();
        let (t, csrf) = s.open("d1", "폰");
        assert_eq!(s.get(&t).unwrap().csrf, csrf);
        s.drop_device("d1");
        assert!(s.get(&t).is_none());
        let (t, _) = s.open("d2", "폰");
        s.keep_devices(&["d3".into()]);
        assert!(s.get(&t).is_none());
    }
}
