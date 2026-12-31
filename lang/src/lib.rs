extern crate alloc;

pub mod ast;
mod caps_gen;
pub mod check;
pub mod contract;
pub mod conv;
pub mod digest;
pub mod eval;
pub mod fmath;
pub mod hmap;
pub mod init;
pub mod ir;
pub mod json;
pub mod lex;
pub mod lower;
pub mod parse;
pub mod profile;
pub mod prop;
pub mod report;
pub mod sort;
pub mod statements;
pub mod test_detail;

pub use check::{
    check, check_files, check_files_for_tests, reserved_names, CapTable, Program, TestFn, CLAUSE_RESERVED,
};
pub use eval::{run, run_entry, Caps, Key, RunErr, Value};
pub use report::{
    authority, contract_clauses, entry_authority, entry_report, first_use, grant_span, items_used, library_report,
    main_http_paths, main_http_verbs, match_leaves, operators, origins, reachable, reachable_with_contracts, report,
    report_diff, shown, shown_report, takes_fn, users, Authority, AuthorityDiff, Binding, ClauseKind, ContractClause,
    Shown, COVERS, HTTP_METHODS,
};

/// Byte offsets `start..end` into source file number `file`; 0 is the root.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub file: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diag {
    pub span: Span,
    pub msg: String,
    pub hint: Option<String>,
}

/// The 1-based line and column of byte `at` in `src`, the column in characters from the line's
/// start, as `kio check --json` reports a diagnostic.
pub fn line_col(src: &str, at: usize) -> (usize, usize) {
    let at = (0..=at.min(src.len()))
        .rev()
        .find(|&i| src.is_char_boundary(i))
        .unwrap_or(0);
    let start = src[..at].rfind('\n').map_or(0, |i| i + 1);
    (
        src[..start].matches('\n').count() + 1,
        src[start..at].chars().count() + 1,
    )
}
