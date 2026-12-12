//! Fingerprints the code that reads and analyses audio, so the app can tell whether an analysis saved by an earlier
//! build is still what this build would compute. The version numbers are left out, since they change with every
//! release whether the analysis does or not.

use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;
use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            // The command line tool does not change what the app computes.
            if p.file_name().is_some_and(|n| n != "bin") {
                sources(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let lock = root.join("../Cargo.lock");
    let mut h = DefaultHasher::new();

    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    files.sort();
    for f in &files {
        h.write(f.strip_prefix(&root).unwrap().to_string_lossy().as_bytes());
        h.write(&std::fs::read(f).unwrap_or_default());
    }
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
    for line in manifest.lines().filter(|l| !l.starts_with("version")) {
        h.write(line.as_bytes());
    }
    // The versions of the libraries that decode the audio, without the app's own entries.
    let locked = std::fs::read_to_string(&lock).unwrap_or_default();
    for block in locked.split("[[package]]").filter(|b| !b.contains("name = \"mixmaster")) {
        h.write(block.as_bytes());
    }

    println!("cargo:rustc-env=MIXMASTER_CORE_BUILD={:016x}", h.finish());
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed={}", lock.display());
}
