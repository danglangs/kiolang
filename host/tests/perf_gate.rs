//! H40: bench/gate.py compares fuel only with a baseline of this kio's fuel model.

use std::path::Path;
use std::process::Command;

fn gate(baseline: &Path) -> (Option<i32>, String) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bench/gate.py");
    let out = Command::new("python3")
        .arg(script)
        .args(["--kio", env!("CARGO_BIN_EXE_kio"), "--baseline"])
        .arg(baseline)
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8(out.stderr).unwrap())
}

#[test]
fn a_baseline_of_another_fuel_model_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    for (name, header) in [("other", r#""fuel_model": 0,"#), ("none", "")] {
        let path = dir.path().join(format!("{name}.json"));
        std::fs::write(&path, format!(r#"{{"kio": "kio 0.0.1", {header} "rows": {{}}}}"#)).unwrap();
        let (code, err) = gate(&path);
        assert_eq!(code, Some(1), "{err}");
        let has = if name == "none" {
            "no fuel model"
        } else {
            "fuel model 0"
        };
        assert!(err.contains(&format!("has {has}, this kio counts model 1")), "{err}");
        assert!(
            err.contains("hint: regenerate it with `python3 bench/gen_data.py && python3 bench/gate.py --update`"),
            "{err}"
        );
    }
}

/// The committed baseline records what its fuel was counted under, and it is this kio's model.
#[test]
fn the_baseline_is_this_fuel_model() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bench/baseline.json");
    let base: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(base["fuel_model"], kio_host::FUEL_MODEL);
    assert!(base["wasmtime"].is_string() && base["engine"].is_string(), "{base}");
}
