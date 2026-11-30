//! With the `embedded-web` feature, puts every file of the built web app into the program, as a
//! sorted table of `(path, bytes)` in `$OUT_DIR/web_app.rs`. The folder is `web/dist` at the
//! repository root, or `ZEROHEAD_EMBED_WEB_DIR`. Without the feature this does nothing.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=ZEROHEAD_EMBED_WEB_DIR");
    if std::env::var_os("CARGO_FEATURE_EMBEDDED_WEB").is_none() {
        return;
    }
    let dir = match std::env::var_os("ZEROHEAD_EMBED_WEB_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/dist"),
    };
    let dir = dir.canonicalize().unwrap_or_else(|_| {
        panic!(
            "the embedded-web feature needs the built web app in {} (run `pnpm --dir web build`, or set ZEROHEAD_EMBED_WEB_DIR)",
            dir.display()
        )
    });
    assert!(
        dir.join("index.html").is_file(),
        "{} has no index.html: build the web app first",
        dir.display()
    );
    println!("cargo:rerun-if-changed={}", dir.display());

    let mut files = Vec::new();
    collect(&dir, &dir, &mut files);
    files.sort();
    let mut out = String::from("pub(crate) static FILES: &[(&str, &[u8])] = &[\n");
    for (name, path) in &files {
        out.push_str(&format!("    ({name:?}, include_bytes!({path:?})),\n"));
    }
    out.push_str("];\n");
    let target = Path::new(&std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("web_app.rs");
    std::fs::write(target, out).expect("write web_app.rs");
}

/// Every file under `dir`, as (path relative to `root` with `/` separators, absolute path).
fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).expect("read the web app folder") {
        let path = entry.expect("read the web app folder").path();
        if path.is_dir() {
            collect(root, &path, files);
        } else {
            let relative = path.strip_prefix(root).expect("inside the web app folder");
            let name = relative
                .components()
                .map(|part| part.as_os_str().to_str().expect("UTF-8 file names"))
                .collect::<Vec<_>>()
                .join("/");
            let absolute = path.to_str().expect("UTF-8 paths").to_owned();
            files.push((name, absolute));
        }
    }
}
