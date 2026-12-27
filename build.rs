//! Names the build after its commit, so machines can tell whether they run the
//! same one.

use std::path::Path;
use std::process::Command;

fn main() {
    let commit = git(&["rev-parse", "HEAD"]).unwrap_or_default();
    let build = commit.get(..9).unwrap_or(env!("CARGO_PKG_VERSION"));
    let target = std::env::var("TARGET").expect("Cargo sets it");
    // Set where GitHub builds it for others to install.
    let is_published = std::env::var_os("SMELT_MUX_PUBLISH").is_some();
    println!("cargo:rustc-env=SMELT_MUX_BUILD={build}");
    println!("cargo:rustc-env=SMELT_MUX_COMMIT={commit}");
    println!("cargo:rustc-env=SMELT_MUX_TARGET={target}");
    println!(
        "cargo:rustc-env=SMELT_MUX_PUBLISHED={}",
        u8::from(is_published)
    );
    println!("cargo:rerun-if-env-changed=SMELT_MUX_PUBLISH");
    println!("cargo:rerun-if-changed=build.rs");
    // The log of the branch tells when it moves, also where Git packs it.
    for file in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git(&["rev-parse", "--git-path", file])
            && Path::new(&path).exists()
        {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    let printed = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| printed.trim().to_owned())
}
