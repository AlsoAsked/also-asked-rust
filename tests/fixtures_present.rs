//! The conformance submodule must hold every scenario the manifest lists (plan section 2.15).

use std::path::PathBuf;

#[test]
fn conformance_fixtures_are_present() {
    let conformance = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("conformance");
    let manifest_path = conformance.join("scenarios/manifest.json");
    let manifest = match std::fs::read_to_string(&manifest_path) {
        Ok(text) => text,
        Err(error) => {
            let message = format!(
                "{}: {error}; run `git submodule update --init`",
                manifest_path.display()
            );
            assert!(std::env::var_os("CI").is_none(), "{message}");
            println!("skipping the fixture check: {message}");
            return;
        }
    };
    let document: serde_json::Value = match serde_json::from_str(&manifest) {
        Ok(document) => document,
        Err(error) => panic!("{}: {error}", manifest_path.display()),
    };
    let entries = document
        .get("scenarios")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut missing = Vec::new();
    for entry in &entries {
        if let Some(file) = entry.get("file").and_then(serde_json::Value::as_str)
            && !conformance.join(file).is_file()
        {
            missing.push(file.to_owned());
        }
    }
    if !missing.is_empty() {
        let message = format!(
            "the conformance submodule is missing {} scenario files (for example {}); run `git submodule update --init`",
            missing.len(),
            missing.first().map_or("", String::as_str)
        );
        assert!(std::env::var_os("CI").is_none(), "{message}");
        println!("skipping the fixture check: {message}");
        return;
    }
    assert!(
        !entries.is_empty(),
        "{} lists no scenarios; run `git submodule update --init`",
        manifest_path.display()
    );
}
