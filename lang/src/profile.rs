//! Where a run's work goes (P10): per function and per built-in, calls, self cost and
//! inclusive cost. Compiled code's cost is fuel, read by the host at each call's entry and exit;
//! the interpreter's is the IR expressions and statements it evaluated.

use crate::ir::Builtin;
use std::collections::HashMap;

/// One function's or built-in's totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Row {
    pub calls: u64,
    /// Cost inside it, not counting the functions and built-ins it called.
    pub own: u64,
    /// Cost from entry to exit, counted once for a recursive function (its outermost call).
    pub inclusive: u64,
}

struct Frame {
    row: usize,
    start: u64,
    children: u64,
}

/// Rows by name; a run's calls, entered and exited with the cost counter at that point.
#[derive(Default)]
pub struct Profile {
    names: Vec<String>,
    index: HashMap<String, usize>,
    rows: Vec<Row>,
    /// How many frames of each row are open, so a recursive call adds to `inclusive` once.
    open: Vec<u32>,
    stack: Vec<Frame>,
}

impl Profile {
    /// The row named `name`, added if new.
    pub fn row(&mut self, name: &str) -> usize {
        if let Some(&i) = self.index.get(name) {
            return i;
        }
        self.index.insert(name.to_string(), self.names.len());
        self.names.push(name.to_string());
        self.rows.push(Row::default());
        self.open.push(0);
        self.names.len() - 1
    }

    /// A call to `row` starts with the counter at `at`. An unknown row is ignored.
    pub fn enter(&mut self, row: usize, at: u64) {
        if row < self.rows.len() {
            self.open[row] += 1;
            self.stack.push(Frame {
                row,
                start: at,
                children: 0,
            });
        }
    }

    /// The innermost call, which must be to `row`, ends with the counter at `at`. An exit that
    /// does not match is ignored (compiled code is not trusted to send matching pairs).
    pub fn exit(&mut self, row: usize, at: u64) {
        if self.stack.last().is_some_and(|f| f.row == row && f.start <= at) {
            self.close(at);
        }
    }

    /// Ends every call still open (a run stopped by an error or a limit) at `at`.
    pub fn finish(&mut self, at: u64) {
        while self.stack.last().is_some_and(|f| f.start <= at) {
            self.close(at);
        }
        self.stack.clear();
    }

    fn close(&mut self, at: u64) {
        let f = self.stack.pop().expect("an open call");
        let spent = at - f.start;
        self.open[f.row] -= 1;
        let r = &mut self.rows[f.row];
        r.calls += 1;
        r.own += spent.saturating_sub(f.children);
        if self.open[f.row] == 0 {
            r.inclusive += spent;
        }
        if let Some(parent) = self.stack.last_mut() {
            parent.children += spent;
        }
    }

    /// Adds `other`'s rows to these, by name (`kio test`: one profile over its runs).
    pub fn merge(&mut self, other: &Profile) {
        for (name, r) in other.rows() {
            let i = self.row(name);
            let row = &mut self.rows[i];
            row.calls += r.calls;
            row.own += r.own;
            row.inclusive += r.inclusive;
        }
    }

    /// Every row that was called, by self cost (then inclusive, then name).
    pub fn rows(&self) -> Vec<(&str, Row)> {
        let mut rows: Vec<(&str, Row)> = (self.names.iter().map(String::as_str).zip(self.rows.iter().copied()))
            .filter(|(_, r)| r.calls > 0)
            .collect();
        rows.sort_by(|a, b| (b.1.own, b.1.inclusive, a.0).cmp(&(a.1.own, a.1.inclusive, b.0)));
        rows
    }

    /// The profile as a table: a header with `total` (the run's whole cost, in `unit`), then a
    /// line per row by self cost, at most `top` of them.
    pub fn table(&self, total: u64, unit: &str, top: Option<usize>) -> String {
        let rows = self.rows();
        let shown = top.map_or(rows.len(), |n| n.min(rows.len()));
        let pct = |n: u64| match total {
            0 => 0.0,
            t => n as f64 * 100.0 / t as f64,
        };
        let mut out = format!(
            "{} {unit}; {shown} of {} functions and built-ins by self\n",
            commas(total),
            rows.len()
        );
        out += &format!(
            "{:>15} {:>6} {:>15} {:>6} {:>11}  function\n",
            "self", "%", "inclusive", "%", "calls"
        );
        for (name, r) in &rows[..shown] {
            out += &format!(
                "{:>15} {:>5.1}% {:>15} {:>5.1}% {:>11}  {name}\n",
                commas(r.own),
                pct(r.own),
                commas(r.inclusive),
                pct(r.inclusive),
                commas(r.calls)
            );
        }
        out
    }
}

/// `n` with a comma every three digits.
fn commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Whether a call to `b` is a profile row: the built-ins compiled code calls the runtime for,
/// whose work grows with their operands; the rest are a few instructions inline.
pub fn profiled(b: Builtin) -> bool {
    use Builtin as B;
    !matches!(
        b,
        B::StrLen
            | B::BytesLen
            | B::ListLen
            | B::MapLen
            | B::IntToFloat
            | B::FloatAbs
            | B::FloatFloor
            | B::FloatCeil
            | B::FloatSqrt
            | B::FloatIsNan
            | B::FloatIsFinite
            | B::FloatIsInfinite
            | B::IntMin
            | B::IntMax
            | B::FloatMin
            | B::FloatMax
            | B::IntBitAnd
            | B::IntBitOr
            | B::IntBitXor
            | B::IntShl
            | B::IntShr
            | B::IntAbs
            | B::OptionUnwrap
            | B::OptionExpect
            | B::ResultUnwrap
            | B::ResultExpect
            | B::ResultUnwrapErr
            | B::IntCmp
            | B::StrByteAt
            | B::OptionUnwrapOr
            | B::ResultUnwrapOr
            | B::OptionIsSome
            | B::OptionIsNone
            | B::ResultIsOk
            | B::ResultIsErr
            | B::ResultOk
            | B::ResultErr
            | B::OptionOkOr
            | B::SqlIsNull
            | B::SqlAsInt
            | B::SqlAsFloat
            | B::SqlAsStr
            | B::SqlAsBytes
            | B::JsonWith
            | B::OptionMap
            | B::OptionAndThen
            | B::ResultMap
            | B::ResultMapErr
            | B::ResultAndThen
            | B::ListMap
            | B::ListFilter
            | B::ListAny
            | B::ListAll
            | B::BytesAny
            | B::BytesAll
            | B::OptionUnwrapOrElse
            | B::ResultUnwrapOrElse
            | B::Sha256New
    )
}

/// A built-in's row name, as the program writes it: `StrSplit` is `Str.split`, `IoErrToStr`
/// `IoErr.to_str`.
pub fn builtin_name(b: Builtin) -> String {
    let debug = format!("{b:?}");
    let caps: Vec<usize> = debug
        .char_indices()
        .filter(|(_, c)| c.is_ascii_uppercase())
        .map(|(i, _)| i)
        .collect();
    let mut cut = caps.get(1).copied().unwrap_or(debug.len());
    if debug[cut..].starts_with("Err") && caps.len() > 2 {
        cut = caps[2];
    }
    let mut method = String::new();
    for (i, c) in debug[cut..].char_indices() {
        if c.is_ascii_uppercase() && i > 0 {
            method.push('_');
        }
        method.push(c.to_ascii_lowercase());
    }
    format!("{}.{method}", &debug[..cut])
}
