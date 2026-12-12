// SPDX-License-Identifier: GPL-3.0-only
// Bundles pdfium for the `pdf` feature: downloads a pinned prebuilt shared
// library from bblanchon/pdfium-binaries and exposes its path via
// COSMIC_EXT_PREVIEWER_PDFIUM_BLOB; src/viewers/pdf.rs embeds the blob with
// include_bytes! and binds it at runtime (extracted to the user cache dir).
//
// Drift note: pdfium-render's `static` feature only enables link-time static
// bindings — it does not bundle a library, and no prebuilt static pdfium
// archives are published (building one needs the full chromium toolchain).
// Bundling the pinned SHARED library into the executable achieves the same
// "works without any system libpdfium" property.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// Pinned pdfium-binaries release (bblanchon/pdfium-binaries).
const RELEASE: &str = "chromium/7999";
const URL_BASE: &str = "https://github.com/bblanchon/pdfium-binaries/releases/download";

/// sha256 of each artifact's .tgz, keyed by artifact name.
const DIGESTS: &[(&str, &str)] = &[
    (
        "pdfium-linux-arm",
        "2b1236ec8a543e022460876d733d8c4ff6c79e2acf6a5744a86f19f74c0452ef",
    ),
    (
        "pdfium-linux-arm64",
        "a19862a36e2b2da3c3fb43f0deef45fbbc331f58cd47943782ae4bd9db4c66d9",
    ),
    (
        "pdfium-linux-musl-arm64",
        "4fbd180be8ebbb0f53534735d31b789fa20a80cb98b6b34bfb32c6e62b245998",
    ),
    (
        "pdfium-linux-musl-x64",
        "38315552a382937e40f5406e4d0f5749a046122da52c9da9fc610ff62e7117a4",
    ),
    (
        "pdfium-linux-musl-x86",
        "26aedaf91ac8aabd7604d1efdd079019db2a451f7b2a820261c78177f9283e9a",
    ),
    (
        "pdfium-linux-x64",
        "c3af580f9df0fef9545b44115bc5ea440f286956b5f231df69fb373b8efc4f69",
    ),
    (
        "pdfium-linux-x86",
        "33f2e74386df6c7ce9c0e6778c91173d1d82a651f34fcf002996f57b5972090d",
    ),
    (
        "pdfium-mac-arm64",
        "e214ee33f22b2204daa765a545aee1e425d88448e6154dac95c6a06206b7437f",
    ),
    (
        "pdfium-mac-x64",
        "4b924d948d2ec4863435d375a94541b4003c59f8adc28cc5e4236b0ab81a355d",
    ),
    (
        "pdfium-win-arm64",
        "ccc39582f8d9ac0bd57b8e279e8cfc5067cc0f0b4db9bc179ddf7cd3636c0bd6",
    ),
    (
        "pdfium-win-x64",
        "55329d5cb5de8a379a2fc563106492d7f385a1f795d18970922c71f708f9fbb4",
    ),
    (
        "pdfium-win-x86",
        "8f2e2c6d65654ff96e46d62c60549e3e7bdac224ad4163068d763a61ee430ba0",
    ),
];

/// (artifact, library file inside the archive's `lib/` dir) for the target
/// triple, or None when no prebuilt artifact is published.
fn artifact_for(os: &str, arch: &str, env: &str) -> Option<(&'static str, &'static str)> {
    match (os, arch, env) {
        ("linux", "x86_64", "gnu") => Some(("pdfium-linux-x64", "libpdfium.so")),
        ("linux", "x86_64", "musl") => Some(("pdfium-linux-musl-x64", "libpdfium.so")),
        ("linux", "x86", "gnu") => Some(("pdfium-linux-x86", "libpdfium.so")),
        ("linux", "x86", "musl") => Some(("pdfium-linux-musl-x86", "libpdfium.so")),
        ("linux", "aarch64", "gnu") => Some(("pdfium-linux-arm64", "libpdfium.so")),
        ("linux", "aarch64", "musl") => Some(("pdfium-linux-musl-arm64", "libpdfium.so")),
        ("linux", "arm", "gnu") => Some(("pdfium-linux-arm", "libpdfium.so")),
        ("macos", "x86_64", _) => Some(("pdfium-mac-x64", "libpdfium.dylib")),
        ("macos", "aarch64", _) => Some(("pdfium-mac-arm64", "libpdfium.dylib")),
        ("windows", "x86_64", _) => Some(("pdfium-win-x64", "pdfium.dll")),
        ("windows", "x86", _) => Some(("pdfium-win-x86", "pdfium.dll")),
        ("windows", "aarch64", _) => Some(("pdfium-win-arm64", "pdfium.dll")),
        _ => None,
    }
}

/// The shared target dir: OUT_DIR is target/<profile>/build/<pkg>-<hash>/out.
fn target_dir() -> PathBuf {
    PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set"))
        .ancestors()
        .nth(4)
        .expect("OUT_DIR inside target dir")
        .to_path_buf()
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn download(url: &str, to: &PathBuf) {
    for tool in ["curl", "wget"] {
        let mut cmd = Command::new(tool);
        let cmd = match tool {
            "curl" => cmd.args(["-sSL", "--fail", "-o"]).arg(to).arg(url),
            _ => cmd.args(["-q", "-O"]).arg(to).arg(url),
        };
        if cmd.status().map(|s| s.success()).unwrap_or(false) {
            return;
        }
    }
    panic!(
        "failed to download {url} (need curl or wget, and network access; \
         or set COSMIC_EXT_PREVIEWER_PDFIUM_BLOB=/path/to/libpdfium.so to bundle a local copy)"
    );
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=COSMIC_EXT_PREVIEWER_PDFIUM_BLOB");
    println!("cargo:rustc-check-cfg=cfg(pdfium_embedded)");
    if env::var_os("CARGO_FEATURE_PDF").is_none() {
        return; // pdf feature off: nothing to bundle
    }

    // Manual override: bundle a locally provided library file instead of
    // downloading (offline builds / custom pdfium builds).
    if let Some(path) = env::var_os("COSMIC_EXT_PREVIEWER_PDFIUM_BLOB") {
        let path = PathBuf::from(path);
        assert!(
            path.is_file(),
            "COSMIC_EXT_PREVIEWER_PDFIUM_BLOB is not a file: {path:?}"
        );
        println!(
            "cargo:rustc-env=COSMIC_EXT_PREVIEWER_PDFIUM_BLOB={}",
            path.display()
        );
        println!("cargo:rustc-cfg=pdfium_embedded");
        println!("cargo:rerun-if-changed={}", path.display());
        return;
    }

    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let env_ = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let Some((artifact, lib_file)) = artifact_for(&os, &arch, &env_) else {
        println!(
            "cargo:warning=no prebuilt pdfium for {os}-{arch}-{env_}; \
             the pdf viewer will try the system libpdfium at runtime"
        );
        return;
    };

    let cache = target_dir().join(".cosmic-ext-previewer-pdfium");
    fs::create_dir_all(&cache).expect("create pdfium cache dir");
    let tgz = cache.join(format!("{artifact}.tgz"));
    if !tgz.is_file() {
        let tmp = cache.join(format!("{artifact}.tgz.part"));
        download(&format!("{URL_BASE}/{RELEASE}/{artifact}.tgz"), &tmp);
        fs::rename(&tmp, &tgz).expect("finalize pdfium download");
    }

    let bytes = fs::read(&tgz).expect("read pdfium archive");
    let digest = DIGESTS
        .iter()
        .find(|(name, _)| *name == artifact)
        .map(|(_, d)| *d)
        .unwrap_or_else(|| panic!("no pinned digest for {artifact}"));
    assert_eq!(
        sha256(&bytes),
        digest,
        "sha256 mismatch for {artifact} (pinned release {RELEASE}); \
         refusing to bundle a tampered/stale artifact"
    );

    let extract = cache.join(artifact);
    let lib = extract.join("lib").join(lib_file);
    if !lib.is_file() {
        fs::create_dir_all(&extract).expect("create pdfium extract dir");
        // Pull the library plus the license files (bundling compliance).
        let status = Command::new("tar")
            .arg("xzf")
            .arg(&tgz)
            .arg("-C")
            .arg(&extract)
            .args(["lib", "LICENSE", "licenses"])
            .status()
            .expect("failed to run tar (install tar to build the pdf feature)");
        assert!(status.success(), "tar extraction failed for {artifact}");
    }

    println!(
        "cargo:rustc-env=COSMIC_EXT_PREVIEWER_PDFIUM_BLOB={}",
        lib.display()
    );
    println!("cargo:rustc-cfg=pdfium_embedded");
    println!("cargo:rerun-if-changed={}", lib.display());
}
