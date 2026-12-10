//! jadecode Android 앱의 Rust 쪽 진입점.
//!
//! nsh Android 호스트(`AppActivity`)가 `Native.runRust`를 부르면 휴대폰 루트를 띄운다.
//! 짝짓기·저장·연결·셸은 모두 `jc_app::mobile`에 있고, 이 크레이트는 그것을 libnsh.so로 묶기만 한다.
//! 빌드와 패키징은 `docs/architecture/mobile.md`의 "Android 빌드"를 본다.

#[cfg(target_os = "android")]
nsh_android::main!(jc_app::mobile::root());
