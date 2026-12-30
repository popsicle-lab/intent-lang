fn main() {
    // Embed the source commit so `intent --version` tells builds apart.
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    // Always set: a published crate is built outside any repository.
    match git(&["rev-parse", "--short=7", "HEAD"]) {
        Some(c) => {
            println!("cargo:rustc-env=INTENT_GIT_COMMIT={c}");
            println!("cargo:rustc-env=INTENT_VERSION={version} ({c})");
        }
        None => println!("cargo:rustc-env=INTENT_VERSION={version}"),
    }
    // Rebuild when HEAD moves: HEAD itself and the branch ref it points at.
    if let Some(dir) = git(&["rev-parse", "--git-dir"]) {
        let dir = std::path::Path::new(&dir);
        println!("cargo:rerun-if-changed={}", dir.join("HEAD").display());
        if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
            println!("cargo:rerun-if-changed={}", dir.join(r).display());
        }
        println!(
            "cargo:rerun-if-changed={}",
            dir.join("packed-refs").display()
        );
    }
}
