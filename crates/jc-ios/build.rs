//! 시뮬레이터 빌드에 "모사 권한"을 넣는다.
//!
//! 시뮬레이터는 권한을 코드 서명에서 읽지 않고 실행 파일의 `__TEXT,__entitlements` 섹션에서
//! 읽는다(Xcode·rules_apple·nsh CLI가 하는 방법). 이 섹션이 없으면 Keychain이
//! `errSecMissingEntitlement`(-34018)를 돌려준다. 권한을 임시 서명(`codesign -s -`)에 넣으면
//! 시뮬레이터가 앱을 띄우지 않으므로 서명은 그대로 두고 섹션만 넣는다. 실기기 빌드는
//! 프로비저닝 프로필의 권한으로 서명하므로(`tools/ios-app.sh device`) 여기서 손대지 않는다.

use std::path::PathBuf;

fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    if !(target == "aarch64-apple-ios-sim" || target == "x86_64-apple-ios") {
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let xml = manifest.join("../../ios/simulator.xcent");
    let xml = xml.canonicalize().unwrap_or(xml);
    println!("cargo:rerun-if-changed={}", xml.display());
    println!(
        "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__entitlements,{}",
        xml.display()
    );

    // Xcode처럼 DER 사본도 넣는다(`__ents_der`). derq는 macOS에만 있다.
    let derq = std::path::Path::new("/usr/bin/derq");
    if derq.exists() {
        let der = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("simulator.der");
        let ok = std::process::Command::new(derq)
            .args(["query", "-f", "xml", "-i"])
            .arg(&xml)
            .arg("-o")
            .arg(&der)
            .arg("--raw")
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            println!(
                "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__ents_der,{}",
                der.display()
            );
        } else {
            println!("cargo:warning=derq가 권한을 DER로 바꾸지 못해 XML 섹션만 넣는다");
        }
    }
}
