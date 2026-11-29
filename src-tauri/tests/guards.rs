//! Guards on the source and config: settings that keep the app safe and responsive, which a
//! later edit could undo without any other test noticing. They only read files.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn sources() -> Vec<(String, String)> {
    let dir = root().join("src");
    let mut out: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .map(|p: PathBuf| (name(&p), std::fs::read_to_string(&p).unwrap()))
        .collect();
    out.sort();
    out
}

fn name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

fn conf() -> serde_json::Value {
    serde_json::from_str(&read("tauri.conf.json")).unwrap()
}

#[test]
fn locks_go_through_the_poison_tolerant_helper() {
    // One panic while a lock is held must not make every later command panic too (app::lock).
    for (file, text) in sources() {
        assert!(!text.contains(".lock().unwrap()"), "{file}: use app::lock instead of .lock().unwrap()");
    }
}

#[test]
fn windows_are_made_in_rust_with_the_navigation_guards() {
    // Made in window.rs: hidden until loaded, and kept from leaving the app.
    assert_eq!(conf()["app"]["windows"], serde_json::json!([]), "tauri.conf.json must not define windows");
    let window = read("src/window.rs");
    for guard in [".visible(false)", ".on_page_load(", ".on_navigation(", ".on_new_window(", ".on_download("] {
        assert!(window.contains(guard), "window.rs lost {guard}");
    }
    for (file, text) in sources() {
        if file != "window.rs" {
            assert!(!text.contains("WebviewWindowBuilder::new"), "{file}: create windows through window::create");
        }
    }
}

#[test]
fn csp_allows_no_inline_or_eval_script() {
    let csp = &conf()["app"]["security"]["csp"];
    for key in ["default-src", "script-src"] {
        let v = csp[key].as_str().unwrap_or_else(|| panic!("csp has no {key}"));
        assert!(!v.contains("unsafe-inline") && !v.contains("unsafe-eval"), "csp {key}: {v}");
    }
    assert_eq!(csp["object-src"], "'none'");
}

#[test]
fn no_devtools_in_the_build_and_minimal_capabilities() {
    let cargo = read("Cargo.toml");
    let tauri_line = cargo.lines().find(|l| l.starts_with("tauri =")).expect("tauri dependency");
    assert!(!tauri_line.contains("devtools"), "{tauri_line}");
    let caps: serde_json::Value = serde_json::from_str(&read("capabilities/default.json")).unwrap();
    let perms: Vec<&str> = caps["permissions"].as_array().unwrap().iter().filter_map(|p| p.as_str()).collect();
    assert!(!perms.contains(&"core:default"), "{perms:?}");
}

#[test]
fn the_version_comes_from_cargo_only() {
    // tauri.conf.json would otherwise override the Cargo version (scripts/pack.ps1 checks package.json).
    assert!(conf().get("version").is_none(), "tauri.conf.json must not set a version");
}
