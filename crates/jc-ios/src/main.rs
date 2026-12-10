//! jadecode iOS 앱의 진입점.
//!
//! 짝짓기·저장·연결·셸은 모두 `jc_app::mobile`에 있다. 이 크레이트는 휴대폰 루트를 UIKit 앱으로
//! 띄우고, 기기 토큰을 Keychain에 두는 길을 이어 준다. 묶음(`.app`)은 `tools/ios-app.sh`가
//! 이 실행 파일과 `ios/Info.plist`로 만든다(Xcode 프로젝트 없이: 장면 설정은 nsh가 코드로 준다).

#[cfg(target_os = "ios")]
fn main() {
    // 짝짓기·저장 실패 같은 경고를 통합 로그에 남긴다(번들 id 아래, `log show`로 본다).
    nsh_platform_apple::unified_log::install(nsh_platform_apple::unified_log::Options::default());
    keychain::install();
    // 시뮬레이터 시험용: `simctl openurl`은 "열겠습니까?" 창에서 멈추므로, 스모크 시험은 짝짓기
    // 링크를 `SIMCTL_CHILD_JADECODE_LINK`로 실행 때 넘긴다. 실기기 빌드에는 이 길이 없다.
    #[cfg(target_abi = "sim")]
    if let Ok(link) = std::env::var("JADECODE_LINK") {
        jc_app::mobile::set_launch_link(link);
    }
    nsh_ios::run_app(
        nsh_ios::AppSource::Rust(jc_app::mobile::root()),
        nsh_ios::AppOptions::default(),
    )
}

#[cfg(not(target_os = "ios"))]
fn main() {
    eprintln!("jadecode-ios는 iOS 타깃(aarch64-apple-ios, aarch64-apple-ios-sim)에서만 돈다");
}

/// 기기 토큰을 Keychain의 일반 암호 항목 하나에 둔다. `paired.json`에는 그 항목을 가리키는
/// 표시(`MARK`)만 남는다. 항목은 처음 잠금 해제한 뒤부터 읽을 수 있고, 이 기기에만 있으며
/// 백업으로 다른 기기에 옮겨지지 않는다(`AfterFirstUnlockThisDeviceOnly`).
#[cfg(target_os = "ios")]
mod keychain {
    use jc_app::mobile::{Opened, Vault, set_vault};
    use security_framework::access_control::{ProtectionMode, SecAccessControl};
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password, generic_password, set_generic_password_options,
    };

    const SERVICE: &str = jc_app::mobile::APP_ID;
    const ACCOUNT: &str = "device-token";
    /// `paired.json`의 `token_sealed`에 들어가는 값.
    const MARK: &[u8] = b"keychain:device-token";
    /// 항목이 없다(`errSecItemNotFound`).
    const NOT_FOUND: i32 = -25300;

    pub fn install() {
        set_vault(Vault { seal, open, forget });
    }

    fn seal(plain: &[u8]) -> Result<Vec<u8>, String> {
        // 접근 제어가 다른 옛 항목이 있으면 갱신이 실패하므로 지우고 새로 넣는다.
        let _ = delete_generic_password(SERVICE, ACCOUNT);
        let access = SecAccessControl::create_with_protection(
            Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly),
            0,
        )
        .map_err(|e| format!("Keychain 접근 제어를 만들지 못했다: {e}"))?;
        let mut options = PasswordOptions::new_generic_password(SERVICE, ACCOUNT);
        options.set_access_control(access);
        set_generic_password_options(plain, options)
            .map_err(|e| format!("Keychain에 넣지 못했다({}): {e}", e.code()))?;
        Ok(MARK.to_vec())
    }

    /// 짝을 끊으면 Keychain 항목도 지운다(없어도 된다).
    fn forget() {
        let _ = delete_generic_password(SERVICE, ACCOUNT);
    }

    /// 항목이 없거나 표시가 다르면 다시는 열 수 없다(`Ok(None)`, 짝짓기로 돌아감).
    /// 그 밖의 오류(잠긴 기기의 `errSecInteractionNotAllowed` 등)는 잠깐의 고장이다.
    fn open(sealed: &[u8]) -> Opened {
        if sealed != MARK {
            return Ok(None);
        }
        match generic_password(PasswordOptions::new_generic_password(SERVICE, ACCOUNT)) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(format!("Keychain을 읽지 못했다({}): {e}", e.code())),
        }
    }
}
