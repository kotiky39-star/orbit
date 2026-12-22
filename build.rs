fn main() {
    println!("cargo:rerun-if-changed=android/AndroidManifest.xml");
    let manifest = include_str!("android/AndroidManifest.xml");
    let attr = |name| {
        manifest
            .split_once(&format!("android:{name}=\""))
            .and_then(|(_, s)| s.split_once('"'))
            .map(|(value, _)| value)
            .expect("AndroidManifest is missing a version attribute")
    };
    assert_eq!(
        attr("versionName"),
        env!("CARGO_PKG_VERSION"),
        "Android / Cargo version mismatch"
    );
    let code: i32 = attr("versionCode")
        .parse()
        .expect("Invalid Android versionCode");
    assert!(code > 0);
    std::fs::write(
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap())
            .join("orbit_version_code.rs"),
        format!("{code}i64"),
    )
    .unwrap();
    println!("cargo:rerun-if-env-changed=ORBIT_STATUS_URL");
    println!("cargo:rerun-if-env-changed=ORBIT_MANIFEST_URL");
    println!("cargo:rerun-if-env-changed=ORBIT_APK_URL");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-lib=dylib=c++_shared");
    }
    slint_build::compile("ui/app.slint").expect("slint compile");
}
