fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/app.rc");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR");
        let obj = std::path::Path::new(&out_dir).join("app_res.o");
        for tool in ["windres", "x86_64-w64-mingw32-windres"] {
            if let Ok(status) = std::process::Command::new(tool)
                .args(["assets/app.rc", "-O", "coff", "-o"])
                .arg(&obj)
                .status()
            {
                if status.success() {
                    println!("cargo:rustc-link-arg={}", obj.display());
                    break;
                }
            }
        }
    }
}
