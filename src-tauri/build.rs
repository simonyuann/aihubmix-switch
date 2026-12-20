fn main() {
    build_launcher();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_claude_resources().expect("Unable to embed Claude localization resources");
    }
    tauri_build::build();

    // Windows: Embed Common Controls v6 manifest for test binaries
    //
    // When running `cargo test`, the generated test executables don't include
    // the standard Tauri application manifest. Without Common Controls v6,
    // `tauri::test` calls fail with STATUS_ENTRYPOINT_NOT_FOUND.
    //
    // This workaround:
    // 1. Embeds the manifest into test binaries via /MANIFEST:EMBED
    // 2. Uses /MANIFEST:NO for the main binary to avoid duplicate resources
    //    (Tauri already handles manifest embedding for the app binary)
    // Only the MSVC linker accepts /MANIFEST options. Build scripts run on
    // the host, so check the target environment for cross builds as well.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        let manifest_path = std::path::PathBuf::from(
            std::env::var("CARGO_MANIFEST_DIR").expect("missing CARGO_MANIFEST_DIR"),
        )
        .join("common-controls.manifest");
        let manifest_arg = format!("/MANIFESTINPUT:{}", manifest_path.display());

        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg={}", manifest_arg);
        // Avoid duplicate manifest resources in binary builds.
        println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
        println!("cargo:rerun-if-changed={}", manifest_path.display());
    }
}

fn build_launcher() {
    use std::{env, path::PathBuf, process::Command};
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    if !matches!(os.as_str(), "windows" | "macos") {
        return;
    }
    let target = env::var("TARGET").unwrap();
    let root = PathBuf::from("codex-launcher").join(&os);
    println!("cargo:rerun-if-changed={}", root.display());
    std::fs::create_dir_all("binaries").unwrap();
    let output = format!("binaries/codex-launcher-{target}");
    let mut compiler = if os == "windows" {
        let csc = PathBuf::from(env::var_os("SystemRoot").unwrap())
            .join(r"Microsoft.NET\Framework64\v4.0.30319\csc.exe");
        let mut command = Command::new(csc);
        command
            .args([
                "/nologo",
                "/target:winexe",
                "/platform:x64",
                "/codepage:65001",
                "/r:System.Web.Extensions.dll",
            ])
            .arg(format!("/out:{output}.exe"));
        command
    } else {
        let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
            "aarch64" => "arm64",
            "x86_64" => "x86_64",
            _ => panic!("Unsupported macOS architecture"),
        };
        let triple = format!("{arch}-apple-macosx12.0");
        let object = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("libproc.o");
        assert!(Command::new("xcrun")
            .args(["clang", "-target", &triple, "-c"])
            .arg(root.join("CLibProcBridge.c"))
            .arg("-o")
            .arg(&object)
            .status()
            .expect("Failed to run clang")
            .success());
        let mut command = Command::new("xcrun");
        command
            .args([
                "swiftc",
                "-target",
                &triple,
                "-O",
                "-o",
                &output,
                "-import-objc-header",
            ])
            .arg(root.join("CLibProcBridge.h"))
            .arg(object);
        command
    };
    let ext = if os == "windows" { "cs" } else { "swift" };
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|s| s == ext) {
            compiler.arg(path);
        }
    }
    assert!(
        compiler
            .status()
            .expect("Cannot run Codex launcher compiler")
            .success(),
        "Codex launcher compilation failed"
    );
}

fn embed_claude_resources() -> std::io::Result<()> {
    use std::{fs, path::PathBuf};
    let root =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("resources/claude_zh");
    let mut files = vec![
        PathBuf::from("LICENSE"),
        PathBuf::from("NOTICE.md"),
        PathBuf::from("scripts/install_windows.ps1"),
    ];
    for entry in fs::read_dir(root.join("resources"))? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            files.push(PathBuf::from("resources").join(entry.file_name()));
        }
    }
    files.sort();
    println!("cargo:rerun-if-changed={}", root.display());
    let mut source = String::from("const CLAUDE_RESOURCES: &[(&str, &[u8])] = &[\n");
    for relative in files {
        source.push_str(&format!(
            "({:?}, include_bytes!({:?})),\n",
            relative.to_string_lossy().replace('\\', "/"),
            root.join(relative).to_string_lossy(),
        ));
    }
    source.push_str("];\n");
    fs::write(
        PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("claude_resources.rs"),
        source,
    )
}
