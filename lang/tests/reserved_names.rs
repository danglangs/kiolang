//! D12: the reserved names listed in docs/language.md are the checker's.
mod common;

use lang::{check, reserved_names};

/// The names in the fenced block after the `<!-- reserved-names -->` marker.
fn documented() -> Vec<String> {
    let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/language.md")).unwrap();
    let after = doc
        .split("<!-- reserved-names -->")
        .nth(1)
        .expect("marker in language.md");
    let block = after.split("```").nth(1).expect("fenced block after the marker");
    block.split_whitespace().map(String::from).collect()
}

#[test]
fn language_md_lists_the_reserved_names() {
    let caps = common::caps();
    let mut want = reserved_names(&caps);
    let mut got = documented();
    want.sort();
    got.sort();
    assert_eq!(got, want, "update the block in docs/language.md");
    for name in &got {
        let d = check(&format!("struct {name} {{ x: Int }}\nfn main() {{ }}\n"), &caps).unwrap_err();
        assert_eq!(
            (d[0].msg.as_str(), d[0].hint.as_deref()),
            (&*format!("`{name}` is a built-in type"), Some("rename your type"))
        );
    }
}

#[test]
fn a_direct_self_reference_is_refused() {
    let caps = common::caps();
    let d = check("enum Kind { One, Many(Kind) }\nfn main() { }\n", &caps).unwrap_err();
    assert_eq!(d[0].msg, "enum `Kind` contains itself");
    assert_eq!(d[0].hint.as_deref(), Some("use indexes into a `List` instead"));
    assert!(check("enum Kind { One, Many(List<Kind>) }\nfn main() { }\n", &caps).is_ok());
}
