//! jadecode Android 앱의 Rust 쪽 진입점.
//!
//! nsh Android 호스트(`AppActivity`)가 `Native.runRust`를 부르면 휴대폰 루트를 띄운다.
//! 짝짓기·저장·연결·셸은 모두 `jc_app::mobile`에 있고, 이 크레이트는 그것을 libnsh.so로 묶고
//! 기기 토큰을 Android Keystore로 봉인하는 길(`Vault.java`)을 이어 준다.
//! 빌드와 패키징은 `docs/architecture/mobile.md`의 "Android 빌드"를 본다.

#[cfg(target_os = "android")]
mod android {
    use nsh_android::jni::JNIEnv;
    use nsh_android::jni::objects::{GlobalRef, JByteArray, JClass, JValue};
    use nsh_android::jni::sys::jlong;
    use std::sync::OnceLock;

    /// `dev.jadewisemann.jadecode.Vault` 클래스. 엔진·tokio 스레드처럼 JNI에 붙기만 한 스레드에서는
    /// `FindClass`가 시스템 클래스 로더를 써서 앱 클래스를 찾지 못하므로, Java가 부르는
    /// `runRust`에서 한 번 찾아 둔다.
    static VAULT: OnceLock<GlobalRef> = OnceLock::new();

    /// `nsh_android::main!`과 같은 일을 하되, 루트를 띄우기 전에 Vault를 찾아 `jc_app`에 건넨다.
    #[unsafe(no_mangle)]
    extern "system" fn Java_com_longbridge_nsh_Native_runRust(
        mut env: JNIEnv<'_>,
        _: JClass<'_>,
        handle: jlong,
    ) {
        let found = env
            .find_class("dev/jadewisemann/jadecode/Vault")
            .and_then(|c| env.new_global_ref(c));
        match found {
            Ok(class) => {
                let _ = VAULT.set(class);
                // 짝을 끊으면 파일만 지운다. Keystore 키는 남겨 다음 짝에 다시 쓴다.
                jc_app::mobile::set_vault(jc_app::mobile::Vault {
                    seal,
                    open,
                    forget: || {},
                });
            }
            Err(e) => {
                // 찾지 못하면 예전처럼 앱 전용 폴더의 파일(0600)에 둔다.
                let _ = env.exception_clear();
                log::warn!("jadecode: Keystore vault unavailable: {e}");
            }
        }
        nsh_android::run_root(handle, jc_app::mobile::root());
    }

    fn seal(plain: &[u8]) -> Result<Vec<u8>, String> {
        call("seal", plain)?.ok_or_else(|| "Vault.seal returned null".into())
    }

    /// `Vault.open`은 다시는 열 수 없는 값에 null을 준다(`Ok(None)`). 예외는 일시적인 고장이다.
    fn open(sealed: &[u8]) -> jc_app::mobile::Opened {
        call("open", sealed)
    }

    /// `Vault.<name>(byte[]) -> byte[]`(null이면 `None`). Java 예외는 `with_env`가 로그에 적고 지운다.
    fn call(name: &str, input: &[u8]) -> jc_app::mobile::Opened {
        let class = VAULT.get().ok_or("vault not set")?;
        nsh_android::with_env(|env| {
            let arg = env.byte_array_from_slice(input)?;
            let out = env
                .call_static_method(
                    <&JClass<'_>>::from(class.as_obj()),
                    name,
                    "([B)[B",
                    &[JValue::Object(&arg)],
                )?
                .l()?;
            if out.is_null() {
                return Ok(None);
            }
            env.convert_byte_array(JByteArray::from(out)).map(Some)
        })
        .map_err(|e| format!("Vault.{name}: {e}"))
    }
}
