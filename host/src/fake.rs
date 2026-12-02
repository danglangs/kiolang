//! T4a: a fake `Http` for `kio test`. `--http hook=fake:FILE` answers from FILE's entries instead
//! of a server. Only `kio test`'s binder builds one (`Origin::fake`); `Origin::parse` refuses
//! `fake:`. The host's own checks run before a lookup, as on a real grant (`State::prepare`).
use std::collections::HashMap;
use std::io::Write;
use std::sync::{Arc, Mutex, PoisonError};

/// One entry of FILE: its line, `METHOD /path` or `METHOD https://host[:port]/path` (H57), and
/// the answer.
#[derive(Debug)]
pub struct Entry {
    pub line: usize,
    pub method: &'static str,
    pub path: String,
    /// `path` as `request_key` spells it, so two spellings of one URL match.
    key: String,
    answer: Answer,
}

/// What a request gets: a response as written, `timeout`, `unreachable`, or no entry (`denied`).
#[derive(Clone, Debug)]
pub(crate) enum Answer {
    /// The body is shared: an answer is not copied until `--io` allows it (`fake_result`).
    Response(u16, Vec<String>, Arc<[u8]>),
    Timeout,
    Unreachable,
    Unmatched,
}

/// FILE parsed: its entries, in order. Read once, shared by every test.
#[derive(Debug)]
pub struct FakeFile {
    pub entries: Vec<Entry>,
    /// The origins its URL entries name (`scheme://host:port`), once each, in order: the set the
    /// fake stands in for (H57). With none or one, it stands in for a one-origin grant.
    pub origins: Vec<String>,
}

/// Parse FILE's `text`; `name` is how errors name it (`hook.http:7: ..`). Entries are separated by
/// a line `---`; each is `METHOD /path`, a status 100-599, `timeout` or `unreachable`, `name: value`
/// headers, a blank line and the body (to the next `---`, its last newline dropped). Blank lines
/// and lines starting with `#` before the request line are skipped.
pub fn parse(name: &str, text: &str) -> Result<FakeFile, String> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    // An empty FILE has no lines, so its error names line 1.
    if text.ends_with('\n') || text.is_empty() {
        lines.pop();
    }
    let mut entries = Vec::new();
    let mut start = 0;
    while start <= lines.len() {
        let end = (start..lines.len())
            .find(|&i| lines[i].trim_end_matches('\r') == "---")
            .unwrap_or(lines.len());
        entries.push(entry(name, &lines[start..end], start + 1)?);
        start = end + 1;
    }
    let mut origins: Vec<String> = Vec::new();
    for o in entries.iter().filter_map(|e| key_origin(&e.key)) {
        if !origins.iter().any(|x| x == o) {
            origins.push(o.to_string());
        }
    }
    Ok(FakeFile { entries, origins })
}

/// `scheme://host:port` of a `request_key` that is a URL; `None` for a path.
pub(crate) fn key_origin(key: &str) -> Option<&str> {
    let (scheme, rest) = key.split_once("://")?;
    let end = scheme.len() + 3 + rest.find('/')?;
    Some(&key[..end])
}

/// One entry: `lines`, the first of which is line `first` of FILE.
fn entry(name: &str, lines: &[&str], first: usize) -> Result<Entry, String> {
    let at = |i: usize| format!("{name}:{}", first + i);
    let skip = |l: &&str| l.trim().is_empty() || l.starts_with('#');
    let i = lines.iter().position(|l| !skip(l)).unwrap_or(lines.len());
    let request = lines.get(i).map(|l| l.trim_end_matches('\r'));
    let parsed = request.and_then(|l| l.split_once(' ')).and_then(|(m, p)| {
        let m = lang::HTTP_METHODS.iter().find(|k| **k == m)?;
        // A path or URL no request could carry would never match: refused here.
        Some((*m, p, crate::request_key(p)?))
    });
    let Some((method, path, key)) = parsed else {
        return Err(format!(
            "{}: expected METHOD /path or METHOD https://host/path ({})",
            at(i),
            "GET, HEAD, POST, PUT, PATCH, DELETE or OPTIONS"
        ));
    };
    let status = lines.get(i + 1).map(|l| l.trim());
    let bare = |word: &str, answer: Answer| match lines[i + 2..].iter().position(|l| !l.trim().is_empty()) {
        None => Ok(answer),
        Some(j) => Err(format!("{}: expected --- after {word}", at(i + 2 + j))),
    };
    let answer = match status {
        Some("timeout") => bare("timeout", Answer::Timeout)?,
        Some("unreachable") => bare("unreachable", Answer::Unreachable)?,
        Some(s) => match s.parse::<u16>() {
            Ok(n) if (100..=599).contains(&n) && s.bytes().all(|b| b.is_ascii_digit()) => {
                response(lines, i + 2, n, &at)?
            }
            _ => {
                return Err(format!(
                    "{}: expected a status 100-599, timeout or unreachable",
                    at(i + 1)
                ))
            }
        },
        None => {
            return Err(format!(
                "{}: expected a status 100-599, timeout or unreachable",
                at(i + 1)
            ))
        }
    };
    Ok(Entry {
        line: first + i,
        method,
        path: path.to_string(),
        key,
        answer,
    })
}

/// A response with `status`: the headers from `lines[from..]` to a blank line, then the body.
fn response(lines: &[&str], from: usize, status: u16, at: &dyn Fn(usize) -> String) -> Result<Answer, String> {
    let token = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    let mut headers = Vec::new();
    let mut i = from;
    while i < lines.len() && !lines[i].trim().is_empty() {
        let header = lines[i]
            .split_once(':')
            .filter(|(n, _)| !n.is_empty() && n.chars().all(token));
        let Some((n, v)) = header else {
            return Err(format!("{}: expected name: value", at(i)));
        };
        headers.push(format!("{}: {}", n.to_ascii_lowercase(), v.trim()));
        i += 1;
    }
    let body: Vec<&str> = (lines.get(i + 1..).unwrap_or_default().iter())
        .map(|l| l.trim_end_matches('\r'))
        .collect();
    let bytes = match body.split_first() {
        Some((&"base64:", rest)) => base64(rest, &|j| at(i + 2 + j))?,
        _ => body.join("\n").into_bytes(),
    };
    Ok(Answer::Response(status, headers, bytes.into()))
}

/// The bytes of a body given after a `base64:` line (H61): `lines` in standard base64, padding
/// optional, whitespace ignored; `at(j)` names line `j`. A line with another character is named;
/// a length no bytes have, the last line.
fn base64(lines: &[&str], at: &dyn Fn(usize) -> String) -> Result<Vec<u8>, String> {
    let hint = "hint: after `base64:`, write the body's bytes in standard base64 (A-Z a-z 0-9 + /, `=` padding optional), as `base64 < body.bin` prints them";
    let mut text = Vec::new();
    let mut last = 0;
    for (j, l) in lines.iter().enumerate() {
        for c in l.chars().filter(|c| !c.is_ascii_whitespace()) {
            let ok = c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=';
            // `=` only at the end: nothing but `=` after it.
            if !ok || (text.last() == Some(&b'=') && c != '=') {
                let c = crate::escape_shown(&c.to_string());
                return Err(format!("{}: `{c}` is not base64 here\n  {hint}", at(j)));
            }
            text.push(c as u8);
            last = j;
        }
    }
    let pad = text.iter().rev().take_while(|&&b| b == b'=').count();
    let data: Vec<u8> = text[..text.len() - pad]
        .iter()
        .map(|&b| match b {
            b'+' => b'-',
            b'/' => b'_',
            b => b,
        })
        .collect();
    // The padding, when given, completes the last group.
    let padded = pad == 0 || (pad <= 2 && text.len().is_multiple_of(4));
    match lang::conv::from_base64(&data, true).filter(|_| padded) {
        Some(bytes) => Ok(bytes),
        None => Err(format!(
            "{}: the base64 ends badly: its length, padding or last character is wrong\n  {hint}",
            at(last)
        )),
    }
}

/// The most unmatched requests `Fake::unmatched` names.
const SHOWN: usize = 5;

/// A fake for one test: FILE's entries, what this test has asked of them, and where
/// `--http-record` writes each request (T4b).
#[derive(Debug)]
pub struct Fake {
    file: Arc<FakeFile>,
    asked: Mutex<Asked>,
    record: Option<Record>,
}

/// `--http-record grant=dir`: the grant's name (a kio identifier, so no path characters) and the
/// open handle of the test's default temporary `Dir` the records go into.
#[derive(Debug)]
pub struct Record {
    pub grant: String,
    pub dir: cap_std::fs::Dir,
}

/// Requests so far: per entry request line (`METHOD`, `Entry::key`) how many, in all how many,
/// and those with no entry.
#[derive(Debug, Default)]
struct Asked {
    counts: HashMap<(&'static str, String), usize>,
    total: usize,
    unmatched: Vec<String>,
}

impl Fake {
    pub fn new(file: Arc<FakeFile>, record: Option<Record>) -> Fake {
        Fake {
            file,
            asked: Mutex::default(),
            record,
        }
    }

    /// The origins the file's URL entries name (`FakeFile::origins`).
    pub(crate) fn origins(&self) -> &[String] {
        &self.file.origins
    }

    /// Whether requests are recorded (`--http-record`).
    pub(crate) fn records(&self) -> bool {
        self.record.is_some()
    }

    /// The answer to the next `method path`: the n-th entry for it answers the n-th such request
    /// and the last repeats; no entry is `Unmatched`, and kept. A URL's entries are those for
    /// that URL (any spelling of its origin), else those for its bare path; a path's, else on a
    /// file naming one origin that origin's URL's (H57). With
    /// `--http-record`, `request`
    /// (its head, then its body) is written first as `<grant>-<n>`, n counting this test's
    /// requests from 1; an unmatched request too, since it was sent. A failed write is the error,
    /// and the request is not counted.
    pub(crate) fn answer(
        &self,
        method: &'static str,
        path: &str,
        request: Option<(&[u8], &[u8])>,
    ) -> Result<Answer, String> {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        if let (Some(r), Some((head, body))) = (&self.record, request) {
            let name = format!("{}-{}", r.grant, asked.total + 1);
            // A new file only: a record never replaces one, even one the program wrote first.
            let mut opts = cap_std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            let written =
                (r.dir.open_with(&name, &opts)).and_then(|mut f| f.write_all(head).and_then(|()| f.write_all(body)));
            if let Err(e) = written {
                return Err(format!(
                    "--http-record {}: cannot write `{name}`: {e}; a record is a new file, so leave `{}-*` names to the host",
                    r.grant, r.grant
                ));
            }
        }
        asked.total += 1;
        let of = |key: &str| -> Vec<&Entry> {
            (self.file.entries.iter())
                .filter(|e| e.method == method && e.key == key)
                .collect()
        };
        let key = crate::request_key(path).unwrap_or_default();
        let mut entries = of(&key);
        if entries.is_empty() {
            match (crate::split_url(path), &self.file.origins[..]) {
                (Some((_, _, _, bare)), _) => entries = of(bare),
                // On one origin, a path and that origin's URL are one request.
                (None, [one]) => entries = of(&format!("{one}{key}")),
                _ => {}
            }
        }
        let Some(last) = entries.last() else {
            asked.unmatched.push(format!("{method} {path}"));
            return Ok(Answer::Unmatched);
        };
        let n = asked.counts.entry((method, last.key.clone())).or_default();
        let e = entries.get(*n).unwrap_or(last);
        *n += 1;
        Ok(e.answer.clone())
    }

    /// `3 requests, 1 unmatched: POST /v1/evnts` (the first `SHOWN` unmatched), or `None` when
    /// every request had an entry. The paths are the program's: the caller escapes them.
    pub fn unmatched(&self) -> Option<String> {
        let asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        if asked.unmatched.is_empty() {
            return None;
        }
        let requests = if asked.total == 1 { "request" } else { "requests" };
        let more = if asked.unmatched.len() > SHOWN { ", .." } else { "" };
        Some(format!(
            "{} {requests}, {} unmatched: {}{more}",
            asked.total,
            asked.unmatched.len(),
            asked.unmatched[..asked.unmatched.len().min(SHOWN)].join(", ")
        ))
    }
}
