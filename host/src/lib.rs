//! Runs compiled kio under Wasmtime. The host checks, lowers and compiles a program (compiled.rs),
//! then runs it in the `compiled` world of caps.wit. `dir` is backed by cap-std; `http` is a ureq
//! client fixed to one granted origin; `incoming` and `outgoing` hold one request and its first
//! response; `kv` is a store shared across runs (kv.rs); `ws-message` and `ws-send` hold one
//! WebSocket event and its sends (ws.rs); `rng`, `clock` and `log` are the OS's randomness (or a
//! seeded stream), the system clock (or a fixed time) and an appended file (or stderr); `db` is
//! a fenced SQLite connection shared across runs (db.rs); `hmac` signs and verifies under a key
//! the host read at start; `secret` compares a value the host read at start; `value` reads one
//! the operator gave at start. Every import is
//! counted and, if asked, written to an audit log.
use cap_std::ambient_authority;
use cap_std::fs::{Dir as RealDir, OpenOptions, OpenOptionsExt};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Seek, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use wasmtime::component::{Resource, ResourceTable};
use wasmtime::Result;
use wasmtime::{Engine, Store};

mod bindings {
    // Trappable imports let a host function stop the run by returning `Err`.
    wasmtime::component::bindgen!({ world: "compiled", path: "../caps.wit", imports: { default: trappable } });
}
use bindings::kio;

mod compiled;
mod config;
pub mod db;
pub mod fake;
mod grants;
#[cfg(feature = "test-hooks")]
mod interp;
pub mod kv;
mod runtime_cache;
pub use compiled::{Kio, Server, Shared};
pub use config::{MAX_STACK, RUN_STACK};
#[cfg(feature = "test-hooks")]
pub use interp::Interp;
pub mod listen;
pub mod ws;

/// A checker, grant or runtime error: byte span into source file number `file`, message and an
/// optional fix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diag {
    pub start: u32,
    pub end: u32,
    pub message: String,
    pub hint: Option<String>,
    pub file: u32,
    /// A failed `assert_eq`'s two values, set only where the error is made (the interpreter's
    /// `RunErr`, a compiled trap at an `ASSERT_EQ` site), never read from a message (L47).
    pub sides: Option<[String; 2]>,
    /// A violated `requires` clause's call site (L54, C30): the interpreter's `RunErr::call_site`,
    /// or the site a compiled `CONTRACT` trap names.
    pub call_site: Option<lang::Span>,
}

impl From<lang::Diag> for Diag {
    fn from(d: lang::Diag) -> Self {
        Diag {
            start: d.span.start as u32,
            end: d.span.end as u32,
            message: d.msg,
            hint: d.hint,
            file: d.span.file,
            sides: None,
            call_site: None,
        }
    }
}

/// The authority report, one line per function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub lines: Vec<String>,
}

/// What a run produced: the report, main's value printed, and whether main returned `Err`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub report: Report,
    pub value: String,
    pub failed: bool,
}

/// A run's outcome, or the checker's, the grants' or a runtime error.
pub type RunResult = std::result::Result<Outcome, Vec<Diag>>;

/// A run stopped by one of its limits; the message names the limit and its flag.
#[derive(Debug)]
pub struct Stopped(pub String);

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a run used: its fuel, capability calls, bytes of I/O and peak memory, as the audit log's
/// `end` record counts them, and its wall time from binding its grants.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Used {
    pub fuel: u64,
    pub calls: u32,
    pub io: u64,
    pub peak_memory: usize,
    pub ms: f64,
}

/// What fuel counts (docs/proposals/fuel-model.md): Wasmtime's `consume_fuel`, about one an
/// instruction and one a byte of a bulk operation. A change to what fuel counts takes the next
/// number, so fuel is compared only within one model (H40).
pub const FUEL_MODEL: u32 = 1;

/// The Wasmtime version this binary links (host/build.rs, from Cargo.lock).
pub const WASMTIME_VERSION: &str = env!("KIO_WASMTIME");

/// `config::fingerprint` of the engine configuration every run uses, in hex: it covers the
/// target, CPU features, compiler flags, fuel and epoch settings and the Wasmtime version, not
/// `--stack` or the limits.
pub fn engine_hash() -> &'static str {
    static HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HASH.get_or_init(|| {
        let engine = Engine::new(&config::compile_config()).expect("the run engine's configuration");
        format!("{:016x}", config::fingerprint(&engine))
    })
}

/// The kind `kio run --json` gives a `Stopped` message: the limit it names, or `denied` for a
/// call the host stopped (`state_limit`'s read-only write or call not in the report).
pub fn stop_kind(msg: &str) -> &'static str {
    let limits = [
        ("out of fuel", "fuel"),
        ("out of memory", "memory"),
        ("timed out", "timeout"),
        ("stack overflow", "stack"),
        ("too many host calls", "calls"),
        ("too much I/O", "io"),
    ];
    limits
        .iter()
        .find(|(p, _)| msg.starts_with(p))
        .map_or("denied", |(_, k)| k)
}

/// The message of a run stopped by a limit, or `None` for any other error.
pub fn explain(e: &wasmtime::Error) -> Option<String> {
    e.downcast_ref::<Stopped>().map(|s| s.0.clone())
}

/// Bind `grants` (`(name, kind)` each) to `program`'s `main` parameters as a run does, without
/// running it (`kio check --grants`): the grant errors, if any.
pub fn bind_grants(program: &lang::Program, grants: &[(String, &str)]) -> std::result::Result<(), Vec<Diag>> {
    let module = lang::lower::lower(program, &lang::CapTable::v0());
    // `init`'s grants are bound too (L36): each is a grant of the program.
    match grants::bind(&grants::entry_params(&module), &vec![], program.has_init(), grants) {
        Ok(_) => Ok(()),
        Err(diags) => Err(diags.into_iter().map(Diag::from).collect()),
    }
}

/// Check `files` (root first) in the host: the report `kio check` prints (`lang::shown_report`),
/// or the diagnostics.
pub fn check_files(files: &[(String, String)]) -> std::result::Result<Report, Vec<Diag>> {
    check_program(files).map(|p| Report {
        lines: lang::shown_report(&p).lines().map(String::from).collect(),
    })
}

/// Check `files` (root first) in the host: the checked program, or the diagnostics.
pub fn check_program(files: &[(String, String)]) -> std::result::Result<lang::Program, Vec<Diag>> {
    let pairs: Vec<(&str, &str)> = files.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
    lang::check_files(&pairs, &lang::CapTable::v0()).map_err(|diags| diags.into_iter().map(Diag::from).collect())
}

/// `check_program` for a program its tests run: `main` may be missing (`kio test`, a review's
/// test root, H67). The same program or diagnostics as `check_program` when `main` is there.
pub fn check_for_tests(files: &[(String, String)]) -> std::result::Result<lang::Program, Vec<Diag>> {
    let pairs: Vec<(&str, &str)> = files.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
    lang::check_files_for_tests(&pairs, &lang::CapTable::v0())
        .map_err(|diags| diags.into_iter().map(Diag::from).collect())
}

/// The authority report a run of `entry` (`main`, or a test's key) is held to: `main`'s report,
/// or the test's line alone (`lang::entry_report`). `None` if `files` do not check or there is
/// no such test.
fn entry_report(files: &[(String, String)], entry: &str) -> Option<String> {
    let pairs: Vec<(&str, &str)> = files.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
    if entry == "main" {
        let p = lang::check_files(&pairs, &lang::CapTable::v0()).ok()?;
        return Some(lang::report(&p));
    }
    let p = lang::check_files_for_tests(&pairs, &lang::CapTable::v0()).ok()?;
    p.tests()
        .iter()
        .any(|t| t.name == entry)
        .then(|| lang::entry_report(&p, entry))
}

/// The authority `new` has over `old` and the reverse (see `lang::report_diff`), or the
/// diagnostics of the first side that fails to check: `Err((true, ..))` for `old`.
pub fn diff_files(
    old: &[(String, String)],
    new: &[(String, String)],
) -> std::result::Result<lang::AuthorityDiff, (bool, Vec<Diag>)> {
    let check = |files: &[(String, String)]| {
        let pairs: Vec<(&str, &str)> = files.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
        lang::check_files(&pairs, &lang::CapTable::v0()).map_err(|ds| ds.into_iter().map(Diag::from).collect())
    };
    let old = check(old).map_err(|d| (true, d))?;
    let new = check(new).map_err(|d| (false, d))?;
    Ok(lang::report_diff(&old, &new))
}

/// `--json`'s `authority.bindings[]` (L32): a row per leaf whose origins changed or that is new,
/// `{function, leaf, from, was}`, `was` null for a new leaf.
pub fn bindings_json(diff: &lang::AuthorityDiff) -> Vec<serde_json::Value> {
    (diff.bindings.iter())
        .map(|b| serde_json::json!({"function": b.function, "leaf": b.leaf, "from": b.from, "was": b.was}))
        .collect()
}

/// The most one `Dir.read` returns; a larger file is `too-large`.
const READ_CAP: u64 = 10 << 20;

/// A granted directory in the resource table, and whether it is granted `:ro` (H27). Every guest
/// path goes through it.
struct Granted(RealDir, bool);

/// One scheme, host and port of an `Http` grant, with the run's pinned DNS answer for it; clones
/// share the pin, and `Origin::for_run` gives a run its own.
#[derive(Clone, Debug)]
struct Site {
    https: bool,
    /// As granted; an IPv6 literal in brackets.
    host: String,
    port: u16,
    /// Non-public addresses are allowed: the host is an IP literal.
    any_addr: bool,
    /// The host's addresses from its first resolution; every later request and hop reuses them.
    pinned: Arc<Mutex<Option<Vec<SocketAddr>>>>,
}

impl Site {
    fn scheme(&self) -> &'static str {
        if self.https {
            "https"
        } else {
            "http"
        }
    }

    /// `scheme://host:port`, as the audit header and `kio check --grants` name it.
    fn label(&self) -> String {
        format!("{}://{}:{}", self.scheme(), self.host, self.port)
    }

    /// `scheme://host[:port]`, the port only when not the scheme's default: what a URL starts with.
    fn base(&self) -> String {
        let default = if self.https { 443 } else { 80 };
        match self.port == default {
            true => format!("{}://{}", self.scheme(), self.host),
            false => format!("{}://{}:{}", self.scheme(), self.host, self.port),
        }
    }

    fn is(&self, https: bool, host: &str, port: u16) -> bool {
        self.https == https && self.host.eq_ignore_ascii_case(host) && self.port == port
    }
}

/// The most origins one `Http` grant may list (H57).
pub const ORIGINS_MAX: usize = 256;

/// The origins an `Http` grant reaches (H57: one, or a set of up to `ORIGINS_MAX`). Guest input
/// never changes them: a request names one of them or is `denied`.
#[derive(Clone, Debug)]
pub struct Origin {
    /// In the order granted; empty only for a fake.
    sites: Vec<Site>,
    /// Real lookups made, by every run of this grant (at most one per origin per run).
    lookups: Arc<AtomicU32>,
    /// Response body bytes read through this grant, cut-off reads included.
    read: Arc<AtomicU64>,
    /// The methods `--http-methods` added; GET is always allowed.
    methods: Vec<&'static str>,
    /// `--http-header`: headers (names lowercased) the host adds to every request and hop.
    inject: Vec<(String, Secret)>,
    /// `kio test`'s fake (T4a): requests that pass the host's checks are answered from it, and
    /// never sent. Set only by `Origin::fake`.
    fake: Option<Arc<fake::Fake>>,
}

/// A header value from `--http-header`, an `--hmac` key or a `--secret` value. It is only ever
/// written to a request, keyed into an HMAC or compared in constant time: it has no `Display`,
/// and its `Debug` prints `<redacted>`, so no message or log can carry it.
#[derive(Clone)]
pub struct Secret(Arc<str>);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// The request methods a program may name; any other is `invalid`.
use lang::HTTP_METHODS as METHODS;

/// `host[:port]` after a scheme: the host (an IPv6 literal kept in brackets) and the port, the
/// scheme's default when absent. The host is letters, digits, `-`, `.` (or an IPv6 literal), so
/// no `@`, `/`, `?`, `#` or `\`.
fn host_port(rest: &str, https: bool) -> std::result::Result<(String, u16), &'static str> {
    let (host, port) = match rest.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            // Written canonically (RFC 5952, as the `url` crate writes a redirect's), so one
            // address has one spelling: `[0:0:0:0:0:0:0:1]` is `[::1]`.
            Some((h, p)) => match (h.parse::<std::net::Ipv6Addr>(), p) {
                (Ok(ip), "") => (format!("[{ip}]"), None),
                (Ok(ip), p) => (format!("[{ip}]"), Some(p.strip_prefix(':').ok_or("bad port")?)),
                (Err(_), _) => return Err("bad IPv6 address"),
            },
            _ => return Err("bad IPv6 address"),
        },
        None => match rest.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (rest.to_string(), None),
        },
    };
    let hostname = host.trim_matches(['[', ']']);
    if hostname.is_empty() || !hostname.chars().all(|c| c.is_ascii_alphanumeric() || "-.:".contains(c)) {
        return Err("bad host");
    }
    let port = match port {
        None if https => 443,
        None => 80,
        Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => {
            p.parse::<u16>().ok().filter(|&p| p > 0).ok_or("bad port")?
        }
        Some(_) => return Err("bad port"),
    };
    Ok((host, port))
}

/// A request URL a program names (H57): `http://` or `https://`, `host[:port]` as `host_port`
/// reads it, then a path `request_path` allows (none is `/`). `(https, host, port, path)`, or
/// `None` for anything else (credentials, a fragment, a backslash, another scheme).
pub(crate) fn split_url(url: &str) -> Option<(bool, String, u16, &str)> {
    let (https, rest) = match url.split_once("://")? {
        ("https", r) => (true, r),
        ("http", r) => (false, r),
        _ => return None,
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, "/"),
    };
    let (host, port) = host_port(authority, https).ok()?;
    request_path(path).then_some((https, host, port, path))
}

/// A request's `/path`, or its URL as `scheme://host:port/path` (host lowercased, the port
/// always written), so two spellings of one request compare equal: how a fake matches requests
/// to entries. `None` for what no request may carry.
pub(crate) fn request_key(path: &str) -> Option<String> {
    if path.starts_with('/') {
        return request_path(path).then(|| path.to_string());
    }
    let (https, host, port, path) = split_url(path)?;
    let scheme = if https { "https" } else { "http" };
    Some(format!("{scheme}://{}:{port}{path}", host.to_ascii_lowercase()))
}

impl Origin {
    /// Parse a comma-separated list of 1 to `ORIGINS_MAX` origins, each `host[:port]` (HTTPS),
    /// `http://host[:port]` or `https://host[:port]`, none twice; nothing else.
    pub fn parse(spec: &str) -> std::result::Result<Self, String> {
        // Only `kio test`'s binder makes a fake, as an object (`Origin::fake`): never from a flag.
        if spec.starts_with("fake:") {
            return Err("a fake answers tests only".into());
        }
        let parts: Vec<&str> = spec.split(',').collect();
        if parts.len() > ORIGINS_MAX {
            return Err(format!(
                "{} origins; at most {ORIGINS_MAX}\n  hint: split the grant into two `--http` grants",
                parts.len()
            ));
        }
        let mut sites: Vec<Site> = Vec::with_capacity(parts.len());
        for (i, part) in parts.iter().enumerate() {
            if part.is_empty() {
                return Err(format!(
                    "empty origin at position {}\n  hint: separate origins with one comma: `a.example,b.example`",
                    i + 1
                ));
            }
            if part.trim() != *part {
                return Err(format!(
                    "origin {} {part:?} has a space around it\n  hint: separate origins with commas only: `a.example,b.example`",
                    i + 1
                ));
            }
            let site = Self::site(part)?;
            if sites.iter().any(|s| s.is(site.https, &site.host, site.port)) {
                return Err(format!(
                    "`{part}` is listed twice (as {})\n  hint: list each origin once",
                    site.label()
                ));
            }
            sites.push(site);
        }
        Ok(Origin {
            sites,
            lookups: Arc::default(),
            read: Arc::default(),
            methods: Vec::new(),
            inject: Vec::new(),
            fake: None,
        })
    }

    /// One origin of a grant: `host[:port]` (HTTPS), `http://host[:port]` or `https://host[:port]`.
    fn site(spec: &str) -> std::result::Result<Site, String> {
        let bad = |why: &str| format!("{spec:?}: {why}; expected host, http://host:port or https://host:port");
        if spec.starts_with("fake:") {
            return Err(bad("a fake answers tests only"));
        }
        let (https, rest) = match spec.split_once("://") {
            Some(("http", r)) => (false, r),
            Some(("https", r)) => (true, r),
            Some(_) => return Err(bad("unknown scheme")),
            None => (true, spec),
        };
        let (host, port) = host_port(rest, https).map_err(bad)?;
        Ok(Site {
            https,
            any_addr: host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok(),
            host,
            port,
            pinned: Arc::default(),
        })
    }

    /// A grant answered from `file` (T4a), with what one test asks of it: `kio test`'s binder
    /// only. Methods and headers apply as to a real grant; nothing is ever sent. With `record`,
    /// each request is also written into the test's `Dir` (T4b). It stands in for the origins
    /// its file's URL entries name (`url`).
    pub fn fake(file: Arc<fake::FakeFile>, record: Option<fake::Record>) -> Self {
        Origin {
            sites: Vec::new(),
            lookups: Arc::default(),
            read: Arc::default(),
            methods: Vec::new(),
            inject: Vec::new(),
            fake: Some(Arc::new(fake::Fake::new(file, record))),
        }
    }

    /// How many origins the grant lists; for a fake, how many its URL entries name.
    pub fn origins(&self) -> usize {
        match &self.fake {
            Some(f) => f.origins().len(),
            None => self.sites.len(),
        }
    }

    /// Each origin as `(https, host, port)`, the host as granted (an IPv6 literal in brackets),
    /// the port after the scheme's default: what `kio review --envelope` compares (RV8c).
    pub fn sites(&self) -> Vec<(bool, &str, u16)> {
        self.sites.iter().map(|s| (s.https, s.host.as_str(), s.port)).collect()
    }

    /// The origins as `kio check --grants` lists them: `https://a.example:443, https://b.example:443`.
    pub fn labels(&self) -> String {
        self.sites.iter().map(Site::label).collect::<Vec<_>>().join(", ")
    }

    /// The first origin as a URL starts (`https://a.example`), for a hint; empty for a fake.
    pub fn first_base(&self) -> String {
        self.sites.first().map_or(String::new(), Site::base)
    }

    /// Whether a request may name `path` on this grant (`url`): a literal the code passes is
    /// checked with it at startup.
    pub fn admits(&self, path: &str) -> bool {
        self.url(path).is_some()
    }

    /// The fake's unmatched requests (`Fake::unmatched`); `None` for a real grant.
    pub fn fake_unmatched(&self) -> Option<String> {
        self.fake.as_ref().and_then(|f| f.unmatched())
    }

    /// On a fake grant, its answer to `method path` (counted, and with `--http-record` recorded as
    /// `head` then `body`); `None` for a real grant. Called only once the host's checks passed and
    /// the record charged. A record that cannot be written is the error, which stops the run
    /// (`State::stop_record`).
    fn fake_answer(
        &self,
        method: &'static str,
        path: &str,
        head: Option<&[u8]>,
        body: &[u8],
    ) -> std::result::Result<Option<fake::Answer>, String> {
        let Some(f) = &self.fake else {
            return Ok(None);
        };
        f.answer(method, path, head.map(|h| (h, body))).map(Some)
    }

    /// With `--http-record`, the record of a request up to its body, as HTTP writes it: `METHOD
    /// /path`, the program's headers then each injected one as `name: <injected>` (`perform`'s
    /// order, never a value), a blank line. `None` when nothing is recorded.
    fn record_head(&self, method: &str, path: &str, headers: &[(String, String)]) -> Option<Vec<u8>> {
        if !self.fake.as_ref().is_some_and(|f| f.records()) {
            return None;
        }
        let mut out = format!("{method} {path}\n");
        for (name, value) in headers {
            out += &format!("{name}: {value}\n");
        }
        for (name, _) in &self.inject {
            out += &format!("{name}: <injected>\n");
        }
        out.push('\n');
        Some(out.into_bytes())
    }

    /// The methods the grant allows: GET, then those `--http-methods` added.
    pub fn granted_methods(&self) -> Vec<&'static str> {
        std::iter::once("GET").chain(self.methods.iter().copied()).collect()
    }

    /// This grant for one run: the same origin and methods with nothing resolved yet, so no run
    /// connects to an address another run's lookup returned (each `--listen` request too).
    fn for_run(&self) -> Origin {
        let fresh = |s: &Site| Site {
            pinned: Arc::default(),
            ..s.clone()
        };
        Origin {
            sites: self.sites.iter().map(fresh).collect(),
            ..self.clone()
        }
    }

    /// Allow the methods in `list` (`POST,PUT`, any case) besides GET: `--http-methods`.
    pub fn allow_methods(&mut self, list: &str) -> std::result::Result<(), String> {
        for m in list.split(',') {
            let m = m.trim().to_ascii_uppercase();
            let Some(known) = METHODS.iter().find(|k| **k == m) else {
                return Err(format!(
                    "unknown method {m:?}; expected a list of {}",
                    METHODS.join(", ")
                ));
            };
            if *known != "GET" && !self.methods.contains(known) {
                self.methods.push(known);
            }
        }
        Ok(())
    }

    /// Add `header: value` to every request on this grant (`--http-header`). Refused: a name
    /// that is not a token, is reserved or is already injected; an empty value or one with a
    /// control character; an `http://` origin that is not loopback. No error names the value.
    pub fn inject(&mut self, header: &str, value: String) -> std::result::Result<(), String> {
        let name = header.to_ascii_lowercase();
        let token = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
        if name.is_empty() || !name.chars().all(token) {
            return Err(format!(
                "{header:?} is not a header name\n  hint: a name is letters, digits and !#$%&'*+-.^_`|~, as `Authorization`"
            ));
        }
        if RESERVED_HEADERS.contains(&name.as_str()) || name.starts_with("proxy-") {
            return Err(format!(
                "`{header}` is set by the host\n  hint: inject an application header, as `Authorization`"
            ));
        }
        if self.injects(&name) {
            return Err(format!(
                "`{header}` is injected twice on this grant\n  hint: give each header once"
            ));
        }
        if value.is_empty() {
            return Err("the value is empty\n  hint: set it to the secret".into());
        }
        let control = |c: char| (c.is_ascii_control() && c != '\t') || c == '\u{7f}';
        if value.len() > HEADER_MAX || value.chars().any(control) {
            return Err(format!(
                "the value has a control character (CR, LF, NUL..) or is over {HEADER_MAX} bytes\n  hint: store the value alone, on one line"
            ));
        }
        // H57: an origin that echoes a request hands the value over; a set multiplies them. A
        // fake standing in for a set is refused too, so its test fails as the real run would.
        if self.origins() > 1 {
            return Err(inject_on_set(self.origins()));
        }
        for site in &self.sites {
            let host = site.host.trim_matches(['[', ']']);
            // Only a loopback IP literal: a name like `localhost` connects only if it resolves to
            // a public address (`Pinned`), which would carry the header in clear.
            if !site.https && !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()) {
                return Err(format!(
                    "`http://{}:{}` would carry the header in clear\n  hint: grant `https://{}`, or `http://127.0.0.1:PORT` for a local server",
                    site.host, site.port, site.host
                ));
            }
        }
        self.inject.push((name, Secret(value.into())));
        Ok(())
    }

    /// Whether the host injects the header `name` (lowercase) on this grant.
    fn injects(&self, name: &str) -> bool {
        self.inject.iter().any(|(n, _)| n == name)
    }

    /// The audit field naming the injected headers, never their values; empty without any.
    fn injected(&self) -> String {
        if self.inject.is_empty() {
            return String::new();
        }
        let names: Vec<String> = self.inject.iter().map(|(n, _)| json(n)).collect();
        format!(r#","injected":[{}]"#, names.join(","))
    }

    /// Whether the grant allows `method`, one of `METHODS`.
    pub fn allows(&self, method: &str) -> bool {
        method == "GET" || self.methods.contains(&method)
    }

    /// Each origin's `scheme://host:port`, separated by spaces, with the methods added to GET
    /// and the injected header names if any, for the audit log.
    fn target(&self) -> String {
        let methods = match self.methods.is_empty() {
            true => String::new(),
            false => format!(" methods=GET,{}", self.methods.join(",")),
        };
        let inject: Vec<&str> = self.inject.iter().map(|(n, _)| n.as_str()).collect();
        let inject = match inject.is_empty() {
            true => String::new(),
            false => format!(" injects={}", inject.join(",")),
        };
        let sites: Vec<String> = self.sites.iter().map(Site::label).collect();
        let sites = if self.fake.is_some() {
            "fake".into()
        } else {
            sites.join(" ")
        };
        format!("{sites}{methods}{inject}")
    }

    /// Allow loopback and private addresses for named hosts, so tests can use `localhost`.
    #[cfg(feature = "test-hooks")]
    pub fn allow_private_addrs(&mut self) {
        self.sites.iter_mut().for_each(|s| s.any_addr = true);
    }

    /// How many times a host name was actually looked up.
    #[cfg(feature = "test-hooks")]
    pub fn lookups(&self) -> u32 {
        self.lookups.load(Relaxed)
    }

    /// Response body bytes read through this grant so far, by every worker.
    #[cfg(feature = "test-hooks")]
    pub fn body_bytes_read(&self) -> u64 {
        self.read.load(Relaxed)
    }

    /// The origin of the grant that `https`, `host` and `port` name, if any.
    fn site_of(&self, https: bool, host: &str, port: u16) -> Option<&Site> {
        self.sites.iter().find(|s| s.is(https, host, port))
    }

    /// Resolve `location` against `current`; `None` unless the result is exactly one of the
    /// grant's origins (scheme, host and port, no credentials), so a redirect can never leave
    /// the grant (H57: any origin of the set, as a request could name it).
    fn follow(&self, current: &str, location: &str) -> Option<String> {
        let mut next = url::Url::parse(current).ok()?.join(location).ok()?;
        let https = match next.scheme() {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        let granted = (next.host_str().zip(next.port_or_known_default()))
            .is_some_and(|(h, p)| self.site_of(https, h, p).is_some())
            && next.username().is_empty()
            && next.password().is_none();
        next.set_fragment(None);
        granted.then(|| next.into())
    }

    /// The URL a request on `path` is sent to, or `None` (`denied`). `path` is a path (a single
    /// `/` first, no backslash, `#`, space or control character: `request_path`), allowed on a
    /// grant of one origin, or a URL (`split_url`) whose scheme, host and port are one of the
    /// grant's origins (H57). The URL is built from that origin and the path, never from the
    /// program's spelling of the host. A fake stands in for the origins its URL entries name:
    /// with none or one, a one-origin grant (paths, and that origin's URLs).
    fn url(&self, path: &str) -> Option<String> {
        if let Some(f) = &self.fake {
            let origins = f.origins();
            let admitted = match request_key(path)? {
                key if key.starts_with('/') => origins.len() < 2,
                key => fake::key_origin(&key).is_some_and(|o| origins.iter().any(|x| x == o)),
            };
            return admitted.then(|| path.to_string());
        }
        if path.starts_with('/') {
            let [site] = &self.sites[..] else { return None };
            return request_path(path).then(|| format!("{}{path}", site.base()));
        }
        let (https, host, port, path) = split_url(path)?;
        Some(format!("{}{path}", self.site_of(https, &host, port)?.base()))
    }
}

/// The refusal of `--http-header` on a grant of `n` origins (H57).
pub fn inject_on_set(n: usize) -> String {
    format!(
        "the grant lists {n} origins, so the header would go to each\n  hint: grant the origin that needs it by itself, as its own `--http`"
    )
}

/// Whether `path` is one a request may carry (`Origin::url`): it starts with a single `/`, is at
/// most `PATH_MAX` bytes and holds no backslash, `#`, space or control character.
fn request_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.starts_with("//")
        && path.len() <= PATH_MAX
        && !path.chars().any(|c| c.is_ascii_control() || " \\#".contains(c))
}

/// Most detached workers for file, store and database calls alive at once, process-wide (only
/// calls the deadline cut off linger). Past it such a call stops its run as a timeout until a
/// worker ends. HTTP workers have their own pool, so requests never fill this one.
pub const MAX_WORKERS: usize = 256;
/// Most HTTP workers alive at once, process-wide: 16 runs each with a full `send_all`. Past it a
/// new `get`, `send` or batch is `timeout` at once, with nothing sent (audited `"busy":true`).
/// A server raises it to a full batch per worker (`size_http_pool`).
pub const MAX_HTTP_WORKERS: usize = 1024;

/// Let `workers` runs each hold a full `send_all` at once: under `--listen` a live run never
/// sees `busy`; the worker pool (a 503) is the bound, and only workers a deadline left behind
/// could reach the ceiling (#164).
pub fn size_http_pool(workers: usize) {
    let fit = workers.saturating_mul(BATCH_MAX).max(MAX_HTTP_WORKERS);
    HTTP_POOL.max.store(fit, Relaxed);
}

/// A process-wide count of live workers and its ceiling.
struct Pool {
    live: AtomicUsize,
    max: AtomicUsize,
}

static HOST_POOL: Pool = Pool {
    live: AtomicUsize::new(0),
    max: AtomicUsize::new(MAX_WORKERS),
};
static HTTP_POOL: Pool = Pool {
    live: AtomicUsize::new(0),
    max: AtomicUsize::new(MAX_HTTP_WORKERS),
};

/// One worker's place in a pool, given back when the worker ends, even if it panics.
struct Slot(&'static Pool);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Relaxed);
    }
}

impl Pool {
    /// `n` places at once, or none if they would take the pool past its ceiling.
    fn take(&'static self, n: usize) -> Option<Vec<Slot>> {
        let had = self.live.fetch_add(n, Relaxed);
        if had + n > self.max.load(Relaxed) {
            self.live.fetch_sub(n, Relaxed);
            return None;
        }
        Some((0..n).map(|_| Slot(self)).collect())
    }
}

/// Lower the HTTP worker ceiling, so a test can reach it.
#[cfg(feature = "test-hooks")]
pub fn set_http_worker_ceiling(n: usize) {
    HTTP_POOL.max.store(n, Relaxed);
}

/// HTTP workers alive now, process-wide.
#[cfg(feature = "test-hooks")]
pub fn http_workers() -> usize {
    HTTP_POOL.live.load(Relaxed)
}

/// File, store and database workers alive now, process-wide.
#[cfg(feature = "test-hooks")]
pub fn host_workers() -> usize {
    HOST_POOL.live.load(Relaxed)
}

/// The workers one run has alive; `State::within_all` keeps it at most `BATCH_MAX`.
#[derive(Default)]
struct RunWorkers {
    live: Mutex<usize>,
    freed: std::sync::Condvar,
}

/// One worker's place in its run, given back when the worker ends.
struct RunSlot(Arc<RunWorkers>);

impl Drop for RunSlot {
    fn drop(&mut self) {
        *self.0.live.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.0.freed.notify_all();
    }
}

/// The longest wait for one request; the run deadline can cut it shorter.
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

/// Redirects followed per request (GET and HEAD only); the next one is `denied` for `get`, and
/// `send` returns it as the response.
const MAX_REDIRECTS: usize = 5;
/// The most a `send` body may hold; more is `too-large` before anything is sent.
const BODY_CAP: usize = 8 << 20;
/// The most headers one request may carry, and the longest `name: value`; more is `invalid`.
const HEADERS_MAX: usize = 64;
const HEADER_MAX: usize = 8 << 10;
/// The most requests in one `send_all`; more is `invalid` for every one, and nothing is sent.
const BATCH_MAX: usize = 64;
/// Response bytes a worker reads at a time, each chunk taken from the run's I/O budget.
const CHUNK: usize = 64 << 10;
/// Headers the host sets or that frame the connection: a program naming one is `invalid`, with
/// any `proxy-*`.
const RESERVED_HEADERS: [&str; 8] = [
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "upgrade",
    "te",
    "trailer",
    "keep-alive",
];

/// IPv4 ranges that are not globally routable, beyond `Ipv4Addr`'s own checks (RFC 6890).
const V4_NOT_PUBLIC: [(Ipv4Addr, u32); 8] = [
    (Ipv4Addr::new(0, 0, 0, 0), 8),       // "this network", unspecified included
    (Ipv4Addr::new(100, 64, 0, 0), 10),   // shared (CGNAT)
    (Ipv4Addr::new(192, 0, 0, 0), 24),    // IETF protocol assignments
    (Ipv4Addr::new(192, 0, 2, 0), 24),    // documentation
    (Ipv4Addr::new(198, 18, 0, 0), 15),   // benchmarking
    (Ipv4Addr::new(198, 51, 100, 0), 24), // documentation
    (Ipv4Addr::new(203, 0, 113, 0), 24),  // documentation
    (Ipv4Addr::new(240, 0, 0, 0), 4),     // reserved, broadcast included
];

/// Ranges inside global unicast (`2000::/3`) that are not globally routable, or tunnels that can
/// embed such an address (6to4, Teredo: refused outright, both deprecated).
const V6_NOT_PUBLIC: [(Ipv6Addr, u32); 7] = [
    (Ipv6Addr::new(0x2001, 0, 0, 0, 0, 0, 0, 0), 32),     // Teredo
    (Ipv6Addr::new(0x2001, 2, 0, 0, 0, 0, 0, 0), 48),     // benchmarking
    (Ipv6Addr::new(0x2001, 0x10, 0, 0, 0, 0, 0, 0), 28),  // ORCHID
    (Ipv6Addr::new(0x2001, 0x20, 0, 0, 0, 0, 0, 0), 28),  // ORCHIDv2
    (Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0), 32), // documentation
    (Ipv6Addr::new(0x2002, 0, 0, 0, 0, 0, 0, 0), 16),     // 6to4
    (Ipv6Addr::new(0x3fff, 0, 0, 0, 0, 0, 0, 0), 20),     // documentation
];

/// Whether a connection may go to `ip`: not loopback, private, link-local, multicast, or in a
/// range above. IPv4-mapped (`::ffff:0:0/96`), IPv4-compatible (`::/96`, so `::` and `::1` too)
/// and NAT64 (`64:ff9b::/96`) addresses are judged as the IPv4 address inside; any other IPv6
/// address outside global unicast (`2000::/3`) is not public.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let in_range = |&(p, len): &(Ipv4Addr, u32)| (v4.to_bits() ^ p.to_bits()) >> (32 - len) == 0;
            !(v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || V4_NOT_PUBLIC.iter().any(in_range))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(v4.into());
            }
            let s = v6.segments();
            if s[..6] == [0; 6] || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                return is_public(Ipv4Addr::from_bits(v6.to_bits() as u32).into());
            }
            let in_range = |&(p, len): &(Ipv6Addr, u32)| (v6.to_bits() ^ p.to_bits()) >> (128 - len) == 0;
            v6.segments()[0] & 0xe000 == 0x2000 && !V6_NOT_PUBLIC.iter().any(in_range)
        }
    }
}

/// `Pinned::resolve`'s error when the granted name has no public address: the one connection
/// failure that is `denied` (the host's rule), not `unreachable`.
#[derive(Debug)]
struct NoPublicAddress;

impl std::fmt::Display for NoPublicAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no public address")
    }
}

impl std::error::Error for NoPublicAddress {}

/// The error a request that got no response gives the program (H38): the request's own
/// timeout is `timeout`; a malformed request `invalid`; `Pinned`'s `NoPublicAddress` is `denied`;
/// everything else (a refused or reset connection, a name that does not resolve, TLS, and
/// connect(2)'s own EACCES or EPERM from a firewall or sandbox) is `unreachable`: the grant
/// allowed the request, and nothing answered it.
fn connect_error(e: ureq::Error) -> kio::caps::net::HttpErr {
    use kio::caps::net::HttpErr;
    match e {
        ureq::Error::Timeout(_) => HttpErr::Timeout,
        ureq::Error::Io(e) if e.kind() == io::ErrorKind::TimedOut => HttpErr::Timeout,
        ureq::Error::Io(e) if e.get_ref().is_some_and(|i| i.is::<NoPublicAddress>()) => HttpErr::Denied,
        ureq::Error::Http(_) => HttpErr::Invalid,
        _ => HttpErr::Unreachable,
    }
}

/// Resolves only the grant's origins, each once per run: later requests and hops to it reuse the
/// first answer, so DNS rebinding cannot change where the run connects. Non-public addresses are
/// dropped.
#[derive(Debug)]
struct Pinned(Origin);

impl ureq::unversioned::resolver::Resolver for Pinned {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> std::result::Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let o = &self.0;
        let https = match uri.scheme_str() {
            Some("https") => true,
            Some("http") => false,
            _ => return Err(ureq::Error::HostNotFound),
        };
        let port = uri.port_u16().unwrap_or(if https { 443 } else { 80 });
        let Some(site) = uri.host().and_then(|h| o.site_of(https, h, port)) else {
            return Err(ureq::Error::HostNotFound);
        };
        let mut pinned = site.pinned.lock().unwrap_or_else(PoisonError::into_inner);
        if pinned.is_none() {
            o.lookups.fetch_add(1, Relaxed);
            let found = ureq::unversioned::resolver::DefaultResolver::default().resolve(uri, config, timeout);
            let kept = (found.iter().flat_map(|f| f.iter()))
                .copied()
                .filter(|a| site.any_addr || is_public(a.ip()))
                .collect();
            // An all-refused answer is pinned too, and a failed lookup pins no address (its first
            // request gets the error): a run looks the name up once whatever happens.
            *pinned = Some(kept);
            found?;
        }
        // A name with no public address is the host's refusal, `denied`: `connect_error` tells it
        // by this payload (not by the kind: connect(2) itself can fail with EACCES).
        let addrs = pinned.as_deref().unwrap_or_default();
        if addrs.is_empty() {
            return Err(ureq::Error::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                NoPublicAddress,
            )));
        }
        let mut out = self.empty();
        addrs.iter().for_each(|a| out.push(*a));
        Ok(out)
    }
}

/// A request the host checked: the first URL, a method the grant allows, headers that passed
/// `parse_headers`, the body, and how long the whole request (every hop) may take.
struct Outbound {
    url: String,
    method: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    timeout: Duration,
    /// `get`'s rules: a non-2xx status is `Status`, a redirect not followed is `denied`, and the
    /// body is read only on 2xx. `send`'s: every status is a response, with its body.
    as_get: bool,
    /// On a fake grant, its answer, looked up once every check passed (in request order, so a
    /// batch counts in list order); `perform` sends nothing.
    fake: Option<fake::Answer>,
}

/// What a request got back.
struct Inbound {
    status: u16,
    /// `name: value`, names lowercased, in order.
    headers: Vec<String>,
    body: Vec<u8>,
}

/// A request done: the redirects sent (each a call reserved before it was sent), whether one
/// was not sent for want of a call, the body bytes read (charged even when refused), the time it
/// took, and the response or the error.
struct Performed {
    hops: usize,
    /// The last URL sent when `hops` > 0 (H57: a hop may reach another origin of the set).
    to: String,
    /// A redirect not sent: the run had no call left to reserve for it.
    over: bool,
    read: usize,
    ms: f64,
    /// Not sent: the process had `MAX_HTTP_WORKERS` HTTP workers alive.
    busy: bool,
    /// Timed out at the run's deadline, not at the request's own timeout.
    cut: bool,
    result: std::result::Result<Inbound, kio::caps::net::HttpErr>,
}

/// `name: value` headers checked: at most `HEADERS_MAX`, each at most `HEADER_MAX` bytes, the
/// name a token (lowercased here) that is not reserved, the value free of control characters
/// (so no CR or LF). `None` if any fails.
fn parse_headers(headers: &[String]) -> Option<Vec<(String, String)>> {
    if headers.len() > HEADERS_MAX {
        return None;
    }
    let token = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    let mut out = Vec::with_capacity(headers.len());
    for h in headers {
        let (name, value) = h.split_once(": ").filter(|_| h.len() <= HEADER_MAX)?;
        let name = name.to_ascii_lowercase();
        let reserved = RESERVED_HEADERS.contains(&name.as_str()) || name.starts_with("proxy-");
        if name.is_empty() || !name.chars().all(token) || reserved {
            return None;
        }
        let value = value.trim_matches([' ', '\t']);
        if value
            .chars()
            .any(|c| (c.is_ascii_control() && c != '\t') || c == '\u{7f}')
        {
            return None;
        }
        out.push((name, value.to_string()));
    }
    Some(out)
}

/// Read a response body `CHUNK` bytes at a time into `body` until it ends (`Ok(true)`), or it
/// passes `READ_CAP` or a chunk takes `budget` below zero (`Ok(false)`: too large), or a read
/// fails; with the bytes read. `budget` is what the run may still read; a batch's workers share
/// one, so together they hold little more than it however many respond at once. Bytes past
/// `body`'s capacity (no `Content-Length`, or a short one) fill pieces of `CHUNK`, joined once
/// into an exactly sized `body`: a doubling buffer's freed blocks stayed resident on macOS (H48).
fn read_body(mut r: impl Read, budget: &AtomicI64, body: &mut Vec<u8>) -> (usize, io::Result<bool>) {
    let mut buf = vec![0u8; CHUNK];
    let mut pieces: Vec<Vec<u8>> = Vec::new();
    let mut moved = body.len();
    loop {
        let n = match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return (moved, Err(e)),
        };
        let mut rest = &buf[..n];
        while !rest.is_empty() {
            let into = match pieces.last_mut() {
                None if body.len() < body.capacity() => &mut *body,
                Some(p) if p.len() < CHUNK => p,
                _ => {
                    pieces.push(Vec::with_capacity(CHUNK));
                    pieces.last_mut().unwrap()
                }
            };
            let k = rest.len().min(into.capacity() - into.len());
            into.extend_from_slice(&rest[..k]);
            rest = &rest[k..];
        }
        moved += n;
        let had = budget.fetch_sub(n as i64, Relaxed);
        if had < n as i64 || moved as u64 > READ_CAP {
            return (moved, Ok(false));
        }
    }
    if !pieces.is_empty() {
        let mut all = Vec::with_capacity(moved);
        all.append(body);
        pieces.iter().for_each(|p| all.extend_from_slice(p));
        *body = all;
    }
    (moved, Ok(true))
}

/// Do `req` with no proxy, connecting only to `origin`'s pinned addresses, following a redirect
/// within the origin (GET and HEAD only, `MAX_REDIRECTS` at most). Each hop is bounded by what
/// is left of `req.timeout` and of `deadline`; the body is read through the same cap as
/// `Dir.read` and within `budget` (`read_body`). Each redirect reserves one of `calls`, the calls
/// the run has left (shared by a batch's workers), before it is sent; one that cannot is not sent.
fn perform(origin: &Origin, req: &Outbound, deadline: Instant, budget: &AtomicI64, calls: &AtomicI64) -> Performed {
    use kio::caps::net::HttpErr;
    let start = Instant::now();
    let until = deadline.min(start + req.timeout);
    let timed_out = |e: &io::Error| e.kind() == io::ErrorKind::TimedOut;
    let follows = matches!(req.method, "GET" | "HEAD");
    let mut done = Performed {
        hops: 0,
        to: String::new(),
        over: false,
        read: 0,
        ms: 0.0,
        busy: false,
        cut: false,
        result: Err(HttpErr::Denied),
    };
    if let Some(answer) = &req.fake {
        done.result = fake_result(origin, req, answer, budget, &mut done.read);
        return done;
    }
    let mut url = req.url.clone();
    let result = loop {
        let config = ureq::Agent::config_builder()
            .proxy(None) // ureq's default reads proxy variables from the environment
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(until.saturating_duration_since(Instant::now())))
            .build();
        let agent = ureq::Agent::with_parts(
            config,
            ureq::unversioned::transport::DefaultConnector::default(),
            Pinned(origin.clone()),
        );
        let mut b = ureq::http::Request::builder().method(req.method).uri(url.as_str());
        for (name, value) in &req.headers {
            b = b.header(name.as_str(), value.as_str());
        }
        // `prepare` refused a program header of the same name, so each is sent once.
        for (name, Secret(value)) in &origin.inject {
            b = b.header(name.as_str(), &**value);
        }
        // A method that carries a body sends it with its length, `Content-Length: 0` when empty
        // (ureq would otherwise send an empty chunked body); any other sends none unless given one.
        let with_body = !req.body.is_empty() || matches!(req.method, "POST" | "PUT" | "PATCH");
        let sent = match with_body {
            true => b
                .body(req.body.as_slice())
                .map_err(ureq::Error::from)
                .and_then(|r| agent.run(r)),
            false => b.body(()).map_err(ureq::Error::from).and_then(|r| agent.run(r)),
        };
        let resp = match sent {
            Ok(r) => r,
            Err(e) => break Err(connect_error(e)),
        };
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = resp.headers().get("location").and_then(|v| v.to_str().ok());
            match location.and_then(|l| origin.follow(&url, l)) {
                Some(next) if follows && done.hops < MAX_REDIRECTS => {
                    if calls.fetch_sub(1, Relaxed) <= 0 {
                        done.over = true;
                        break Err(HttpErr::Denied);
                    }
                    done.hops += 1;
                    url = next;
                    continue;
                }
                // `get` refuses a redirect it cannot follow; `send` hands it to the program.
                _ if req.as_get => break Err(HttpErr::Denied),
                _ => {}
            }
        }
        if req.as_get && !(200..300).contains(&status) {
            break Err(HttpErr::Status(status));
        }
        let headers = (resp.headers().iter())
            .map(|(n, v)| format!("{}: {}", n.as_str(), String::from_utf8_lossy(v.as_bytes())))
            .collect();
        // One buffer of the declared size (capped), not a doubling series, as `Dir.read` (H45):
        // 100 GETs of 9.5 MB reached 650 MB RSS (H47). Without the header, `read_body` joins pieces.
        let declared = (resp.headers().get("content-length"))
            .and_then(|v| v.to_str().ok()?.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let mut body = Vec::with_capacity(declared.min(READ_CAP) as usize);
        let (moved, read) = read_body(resp.into_body().into_reader(), budget, &mut body);
        done.read = moved;
        origin.read.fetch_add(moved as u64, Relaxed);
        // A connection that fails while the body is read is `unreachable` too: no complete response.
        break match read {
            Ok(true) => Ok(Inbound { status, headers, body }),
            Ok(false) => Err(HttpErr::TooLarge),
            Err(e) if timed_out(&e) => Err(HttpErr::Timeout),
            Err(_) => Err(HttpErr::Unreachable),
        };
    };
    if done.hops > 0 {
        done.to = url;
    }
    done.ms = start.elapsed().as_secs_f64() * 1000.0;
    done.cut = until == deadline && matches!(result, Err(HttpErr::Timeout));
    done.result = result;
    done
}

/// A fake's `answer` to `req`, as `perform` treats a server's: no entry is `denied`; `get` turns a
/// non-2xx (a 3xx too: nothing is followed) into `Status`; a body is charged to `budget` and is
/// `too-large` past it, before it is copied. `read` gets the body bytes.
fn fake_result(
    origin: &Origin,
    req: &Outbound,
    answer: &fake::Answer,
    budget: &AtomicI64,
    read: &mut usize,
) -> std::result::Result<Inbound, kio::caps::net::HttpErr> {
    use kio::caps::net::HttpErr;
    match answer {
        fake::Answer::Unmatched => Err(HttpErr::Denied),
        fake::Answer::Timeout => Err(HttpErr::Timeout),
        fake::Answer::Unreachable => Err(HttpErr::Unreachable),
        fake::Answer::Response(status, _, _) if req.as_get && !(200..300).contains(status) => {
            Err(HttpErr::Status(*status))
        }
        fake::Answer::Response(status, headers, body) => {
            *read = body.len();
            origin.read.fetch_add(body.len() as u64, Relaxed);
            if budget.fetch_sub(body.len() as i64, Relaxed) < body.len() as i64 {
                return Err(HttpErr::TooLarge);
            }
            Ok(Inbound {
                status: *status,
                headers: headers.clone(),
                body: body.to_vec(),
            })
        }
    }
}

/// `path` with symlinks resolved, though it may not exist yet: its nearest existing ancestor made
/// canonical, then the rest. `None` when the rest has a `..` or `.`, which could lead anywhere.
pub fn resolve(path: &Path) -> Option<std::path::PathBuf> {
    let path = std::path::absolute(path).ok()?;
    let (base, rest) = path
        .ancestors()
        .find_map(|a| Some((std::fs::canonicalize(a).ok()?, path.strip_prefix(a).ok()?)))?;
    let normal = rest.components().all(|c| matches!(c, std::path::Component::Normal(_)));
    normal.then(|| base.join(rest))
}

/// Open a directory to grant: the host's only ambient filesystem call, made once per `--dir`.
pub fn open_dir(path: &Path) -> io::Result<RealDir> {
    RealDir::open_ambient_dir(path, ambient_authority())
}

/// A file's device and inode. A granted directory is compared by the identity of the handle
/// opened for it: the path it was opened by may name another directory by now.
pub type FileId = (u64, u64);

/// The identity of the opened directory `dir`.
pub fn dir_id(dir: &RealDir) -> io::Result<FileId> {
    use std::os::unix::fs::MetadataExt;
    let m = dir.try_clone()?.into_std_file().metadata()?;
    Ok((m.dev(), m.ino()))
}

/// The identity of what `path` names, symlinks followed.
pub fn path_id(path: &Path) -> io::Result<FileId> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path)?;
    Ok((m.dev(), m.ino()))
}

/// The identities of every directory `path` is reached through: each ancestor of the path as
/// given (made absolute; from its last `..` on), and for each name in the symlink chain from it,
/// each ancestor of that name in its resolved directory, and of the file the chain ends at.
/// Empty when nothing is at `path`.
pub fn reached_through(path: &Path) -> Vec<FileId> {
    chain(path).0
}

/// `reached_through(path)`, and the identity of the file its symlink chain ends at, if it ends.
fn chain(path: &Path) -> (Vec<FileId>, Option<FileId>) {
    let Ok(mut name) = std::path::absolute(path) else {
        return (vec![], None);
    };
    let mut places = vec![];
    let mut end = None;
    // 40 links, as Linux follows: a longer chain does not resolve.
    for _ in 0..40 {
        if std::fs::symlink_metadata(&name).is_err() {
            break;
        }
        places.push(name.clone());
        let Some((dir, file)) = name
            .parent()
            .and_then(|p| std::fs::canonicalize(p).ok())
            .zip(name.file_name())
        else {
            break;
        };
        let named = dir.join(file);
        places.push(named.clone());
        let Ok(target) = std::fs::read_link(&named) else {
            end = lstat_id(&named);
            break;
        };
        name = dir.join(target);
    }
    if !places.is_empty() {
        places.extend(std::fs::canonicalize(path).ok());
    }
    // Up to a `..`, a name is not one the file is in: `d/../app.kio` is not in `d`.
    let ancestors = places.iter().flat_map(|p| {
        let comps: Vec<_> = p.components().collect();
        let up = comps
            .iter()
            .rposition(|c| *c == std::path::Component::ParentDir)
            .unwrap_or(0);
        p.ancestors().skip(1).take_while(move |a| a.components().count() > up)
    });
    (ancestors.filter_map(|a| path_id(a).ok()).collect(), end)
}

/// The identity of `path` itself, a symlink not followed.
fn lstat_id(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(path).ok()?;
    Some((m.dev(), m.ino()))
}

/// The contents of the program file at `path`, and the identity of the file read: opened once,
/// so the identity is of the file the contents came from (`changed_refusal`). Anything but a
/// regular file (a FIFO or device would block or never end) is `NOT_REGULAR`: opened without
/// blocking, then looked at before any read.
pub fn read_source(path: &Path) -> io::Result<(String, FileId)> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(path)?;
    if !f.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, NOT_REGULAR));
    }
    let mut src = String::new();
    f.read_to_string(&mut src)?;
    let m = f.metadata()?;
    Ok((src, (m.dev(), m.ino())))
}

/// `read_source`'s error for a path that is not a regular file.
pub const NOT_REGULAR: &str = "not a regular file";

/// Whether `dir` is a directory `place` is reached through (`reached_through`).
pub fn within(place: &Path, dir: FileId) -> bool {
    reached_through(place).contains(&dir)
}

/// `source_places`: each directory with the file name it holds, and each file's name with its
/// identity.
pub type Places = (Vec<(FileId, String)>, Vec<(Option<FileId>, String)>);

/// The directories each of a program's `files` (root first, then each module beside it, as
/// `Kio::run_files` takes them) is reached through, with its name as given; and for each file in
/// order, its name and the identity of the file its symlink chain ends at, from the same walk
/// (`changed_refusal`). A name with nothing on disk at it has no places and no identity.
pub fn source_places(files: &[(String, String)]) -> Places {
    let Some((root, _)) = files.first() else {
        return (vec![], vec![]);
    };
    let dir = Path::new(root).parent().unwrap_or(".".as_ref());
    let paths: Vec<PathBuf> = std::iter::once(Path::new(root).to_path_buf())
        .chain(files[1..].iter().map(|(n, _)| dir.join(n)))
        .collect();
    places_of(&paths)
}

/// `source_places` of the files at `paths`, in order: for a program whose files are not all
/// beside the root (a dependency in `kio.deps`, PK1), and for `kio.deps` itself.
pub fn places_of(paths: &[PathBuf]) -> Places {
    let (mut places, mut ends) = (vec![], vec![]);
    for p in paths {
        let name = p.display().to_string();
        let (dirs, end) = chain(p);
        places.extend(dirs.into_iter().map(|id| (id, name.clone())));
        ends.push((end, name));
    }
    (places, ends)
}

/// A module loaded through `kio.deps` (PK1): its name, its path as `kio.deps` gives it, and the
/// sha256 (hex) of the source read; `via`, the module whose `mod` line loaded it when the root
/// has none (L43).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dep {
    pub name: String,
    pub path: String,
    pub sha256: String,
    pub via: Option<String>,
}

/// Why startup is refused, if it is: a program file checked (`ends`, from `source_places`) is not
/// the file read (`read`, from `read_source`, in the same order), so the checks were made of
/// another file than the one that runs.
pub fn changed_refusal(ends: &[(Option<FileId>, String)], read: &[FileId]) -> Option<String> {
    ends.iter().zip(read).find(|((end, _), id)| *end != Some(**id)).map(|((_, name), _)| {
        format!("`{name}` changed while kio was starting: the file checked is not the file read\n  hint: run again once nothing is changing it")
    })
}

/// Why a writable `Dir` grant is refused, if one is: it is a directory one of the program's
/// files is reached through (`places`, from `source_places`), so the program could rewrite
/// itself for the next run. `dirs` is each grant's `(name, path, identity)`, the path for the
/// message only (empty when unknown); a `:ro` grant (one of `read_only`) cannot write.
pub fn source_refusal(
    places: &[(FileId, String)],
    dirs: &[(String, String, FileId)],
    read_only: &[String],
) -> Option<String> {
    for (d, path, id) in dirs.iter().filter(|(d, _, _)| !read_only.contains(d)) {
        if let Some((_, file)) = places.iter().find(|(p, _)| p == id) {
            let grant = if path.is_empty() {
                d.clone()
            } else {
                format!("{d}={path}")
            };
            return Some(format!(
                "`--dir {grant}` contains the program's own source (`{file}`); it could rewrite itself for the next run\n  hint: keep the program outside every granted directory"
            ));
        }
    }
    None
}

/// Why a `:ro` `Dir` grant (one of `read_only`) is refused, if one is: the authority `report`
/// shows a write to it (H27). The host also refuses any write that reaches it.
pub fn read_only_refusal(report: &str, read_only: &[String]) -> Option<String> {
    read_only.iter().find_map(|name| {
        dir_write_in_report(report, name).map(|m| {
            format!("`{name}` is granted `:ro` but the program can write it (`{name} {m}`)\n  hint: drop `:ro`, or remove the write")
        })
    })
}

/// A grant refused before the run: a writable `Dir` holding the program's source, or a `:ro`
/// one the program can write.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Store state. `calls` counts every capability import the guest made.
pub struct State {
    pub calls: u32,
    pub peak_memory: usize,
    memory_limit: usize,
    /// Set when the guest asked for more memory than `memory_limit`.
    out_of_memory: bool,
    call_limit: u32,
    /// Set by the call that exceeded `call_limit`.
    too_many_calls: bool,
    /// Bytes read plus written so far, and the most allowed.
    io: u64,
    io_limit: u64,
    /// Set by the call that exceeded `io_limit`.
    too_much_io: bool,
    /// When the run's wall clock expires, and whether a host call was cut off by it.
    deadline: Instant,
    timed_out: bool,
    #[cfg(feature = "test-hooks")]
    fail_writes: bool,
    /// Test only: `create` links as on a filesystem without an exclusive rename.
    #[cfg(feature = "test-hooks")]
    link_fallback: bool,
    audit: Option<Audit>,
    /// Set by a call missing from the authority report.
    unexpected: bool,
    /// Set by a write to a read-only `Kv` store or `Db`.
    read_only_write: bool,
    /// Set by an `--http-record` that could not be written (T4b); `audit_msg` says why.
    record_failed: bool,
    /// `(capability parameter, method)` pairs on `main`'s report line; any other call is a checker
    /// bug. Set at the start of every run, whether or not a log is written.
    allowed: HashSet<(String, String)>,
    /// Grant name and kind of each handle.
    handles: HashMap<u32, (String, &'static str)>,
    audit_msg: String,
    /// More fields of the current call's audit line (`,"n":1`), set by the call; cleared after it.
    audit_extra: String,
    /// `send_all` calls so far: the next batch's id in the audit log.
    batches: u64,
    /// This run's live workers.
    workers: Arc<RunWorkers>,
    /// Compiled code: the third value of the next runtime error's message (compiled.rs).
    trap_c: i64,
    /// Compiled code: the texts of the next runtime error's message (compiled.rs), each capped.
    trap_texts: [Vec<u8>; 2],
    /// Compiled code: the contract clause (a site) the next runtime error happened inside, so
    /// it is reported at the clause as `contract clause stopped` (compiled.rs, C30).
    trap_clause: Option<u32>,
    /// `--fuel-profile` (P10): the run's calls, each entered and left at the fuel used so far
    /// (`u64::MAX` less the fuel left). Only a profiled program's hooks write it.
    pub(crate) profile: Option<lang::profile::Profile>,
    /// `calls` when `Outgoing.send` or `end` handed over the response; the trailer counts the
    /// calls after.
    sent_at: Option<u32>,
    /// Bytes the process's response spools may hold at once (`Limits::spool`): what a response
    /// written in pieces (H75) may spool past `SPOOL_MEMORY`, apart from the request spools'.
    spool_budget: u64,
    /// The request's response slot under `--listen` (`web_grants`): a response begun and not
    /// ended at a successful return is sent then, and the trailer says so (H75 review L2).
    outbox: Option<Sent>,
    /// The `kio mcp` tool this run is a call of (H59), for the audit start line.
    pub(crate) tool: Option<String>,
    /// Whether this run checks contract clauses (`kio run --contracts`, H73), for the start line.
    pub(crate) contracts: bool,
    /// Where the run's grants came from (REL6), for the start line.
    pub(crate) given: Given,
    table: ResourceTable,
}

impl State {
    /// State for a run under `limits`, its deadline counted from now. Nothing but caps.wit is
    /// linked: compiled code has no environment, and reaches a clock or randomness only through
    /// a `Clock` or `Rng` grant.
    fn limited(limits: &Limits) -> Self {
        // A timeout too large to represent caps at a year rather than panicking.
        let now = Instant::now();
        let year = Duration::from_secs(365 * 24 * 3600);
        let wait = Duration::from_secs(limits.timeout_secs).min(year);
        State {
            calls: 0,
            peak_memory: 0,
            memory_limit: limits.memory,
            out_of_memory: false,
            call_limit: limits.calls,
            too_many_calls: false,
            io: 0,
            io_limit: limits.io,
            too_much_io: false,
            deadline: now.checked_add(wait).unwrap_or(now),
            timed_out: false,
            #[cfg(feature = "test-hooks")]
            fail_writes: false,
            #[cfg(feature = "test-hooks")]
            link_fallback: false,
            audit: None,
            unexpected: false,
            read_only_write: false,
            record_failed: false,
            allowed: HashSet::new(),
            handles: HashMap::new(),
            audit_msg: String::new(),
            audit_extra: String::new(),
            batches: 0,
            workers: Arc::default(),
            trap_c: 0,
            trap_texts: Default::default(),
            trap_clause: None,
            profile: None,
            sent_at: None,
            spool_budget: limits.spool,
            outbox: None,
            tool: None,
            contracts: false,
            given: Given::default(),
            table: ResourceTable::new(),
        }
    }
}

/// Enforces the memory limit and records the peak.
impl wasmtime::ResourceLimiter for State {
    fn memory_growing(&mut self, _: usize, desired: usize, _: Option<usize>) -> Result<bool> {
        if desired > self.memory_limit {
            self.out_of_memory = true;
            return Ok(false);
        }
        self.peak_memory = self.peak_memory.max(desired);
        Ok(true)
    }
    fn table_growing(&mut self, _: usize, _: usize, _: Option<usize>) -> Result<bool> {
        Ok(true)
    }
}

use kio::caps::fs::IoErr;

impl kio::caps::fs::Host for State {}
impl kio::caps::net::Host for State {}
impl kio::caps::web::Host for State {}

/// Open `path` (already confined by cap-std) and refuse anything but a regular file. `O_NONBLOCK`
/// keeps opening a FIFO from waiting for a peer; the check then refuses it.
fn open_regular(dir: &RealDir, path: &str, opts: &mut OpenOptions) -> io::Result<cap_std::fs::File> {
    let file = dir.open_with(path, opts.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32))?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

/// Whether `presented` is the secret, in time that depends on `presented`'s length only, so the
/// secret's length does not show (H33 review). The secret is never empty.
fn secret_eq(secret: &[u8], presented: &[u8]) -> bool {
    let mut diff = u8::from(secret.len() != presented.len());
    for (i, p) in presented.iter().enumerate() {
        diff |= core::hint::black_box(secret[i % secret.len()] ^ p);
    }
    diff == 0
}

/// Map a cap-std error. cap-std reports an escape as a custom `PermissionDenied`; a real OS
/// permission error has no inner error. Anything unexpected is `denied`.
fn io_err(e: &io::Error) -> IoErr {
    match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => IoErr::NotFound,
        io::ErrorKind::PermissionDenied if e.get_ref().is_some() => IoErr::InvalidPath,
        _ => IoErr::Denied,
    }
}

/// Longest path the host accepts, so path handling cannot cost unbounded host memory or time.
const PATH_MAX: usize = 4096;

/// Empty paths and NUL bytes never reach cap-std, nor a path naming one of the host's temporary
/// files (`is_temp_name`), so a program cannot read, replace or remove one in flight.
fn check_path(path: &str) -> Result<(), IoErr> {
    if path.is_empty() || path.len() > PATH_MAX || path.contains('\0') || path.split('/').any(is_temp_name) {
        return Err(IoErr::InvalidPath);
    }
    Ok(())
}

/// The most names one `Dir.list` reads; a larger directory is `too-large`.
const LIST_CAP: usize = 10_000;

/// What `path` names, not following a final symlink; `None` if missing. A symlink that leads out
/// of the root is `invalid-path`, as for `read`.
fn kind(dir: &RealDir, path: &str) -> Result<Option<cap_std::fs::FileType>, IoErr> {
    match dir.symlink_metadata(path) {
        Ok(m) if m.is_symlink() => match dir.metadata(path) {
            Err(e) if matches!(io_err(&e), IoErr::InvalidPath) => Err(IoErr::InvalidPath),
            _ => Ok(Some(m.file_type())),
        },
        Ok(m) => Ok(Some(m.file_type())),
        Err(e) => match io_err(&e) {
            IoErr::NotFound => Ok(None),
            e => Err(e),
        },
    }
}

/// A name for the temporary file of `write` and `create` that a program cannot predict: a counter
/// and the time, hashed with std's per-process random keys. Created with `create_new`, so it never
/// replaces a file. `list` leaves such names out and `check_path` refuses them (H65).
fn temp_name() -> String {
    use std::hash::BuildHasher;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let seed = (NEXT.fetch_add(1, Relaxed), std::time::SystemTime::now());
    let h = std::collections::hash_map::RandomState::new().hash_one(seed);
    format!(".kio-{h:016x}.tmp")
}

/// Whether `name` has the form `temp_name` gives: `.kio-`, 16 hex digits, `.tmp`, in any ASCII
/// case, since on a case-insensitive filesystem (macOS) `.KIO-..` names the same file. The Kelvin
/// sign (U+212A) is read as `k`, as APFS folds it; no other character folds to one of these.
fn is_temp_name(name: &str) -> bool {
    let folded;
    let name = if name.contains('\u{212A}') {
        folded = name.replace('\u{212A}', "k");
        &folded
    } else {
        name
    };
    let b = name.as_bytes();
    b.len() == 25
        && b[..5].eq_ignore_ascii_case(b".kio-")
        && b[21..].eq_ignore_ascii_case(b".tmp")
        && b[5..21].iter().all(u8::is_ascii_hexdigit)
}

/// Give the file `temp` in `dir` the name `name` too, only if no entry has that name, atomically:
/// a rename that never replaces (Linux `RENAME_NOREPLACE`, macOS `RENAME_EXCL`). On a filesystem
/// without one (NFS, some FUSE), a hard link, which fails on an existing name too, then an unlink
/// of `temp`. Both names are single components of `dir`, so nothing outside it is touched and no
/// symlink is followed. A filesystem without hard links either (FAT, exFAT) refuses: `Denied`. If
/// the unlink fails after the link, the file keeps a second, hidden name: `create` still succeeded,
/// and `append` to the file is `Denied` until that name is deleted. `rename` false (tests only)
/// takes the fallback.
fn link_new(dir: &RealDir, temp: &str, name: &str, rename: bool) -> io::Result<()> {
    use rustix::{fs::AtFlags, io::Errno};
    let os = |e: Errno| io::Error::from_raw_os_error(e.raw_os_error());
    let renamed = match rename {
        true => rustix::fs::renameat_with(dir, temp, dir, name, rustix::fs::RenameFlags::NOREPLACE),
        false => Err(Errno::NOSYS),
    };
    match renamed {
        // A guard, not a pattern: on Linux `NOTSUP` and `OPNOTSUPP` are one value.
        Err(e) if [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP].contains(&e) => {
            rustix::fs::linkat(dir, temp, dir, name, AtFlags::empty()).map_err(os)?;
            let _ = rustix::fs::unlinkat(dir, temp, AtFlags::empty());
            Ok(())
        }
        r => r.map_err(os),
    }
}

/// The directory holding `path`'s last name, opened beneath the root (an escape, through `..`, a
/// symlink or a leading `/`, is `invalid-path`), and that name. `a/` is `denied`, as for `write`;
/// a last name of `.` or `..` is answered here by `dot` with what it names (a directory).
fn parent_of<'a>(
    dir: &RealDir,
    path: &'a str,
    dot: impl FnOnce(Option<cap_std::fs::FileType>) -> IoErr,
) -> Result<(RealDir, &'a str), IoErr> {
    let (parent, name) = path.rsplit_once('/').unwrap_or((".", path));
    match name {
        "" => return Err(IoErr::Denied),
        "." | ".." => return Err(dot(kind(dir, path)?)),
        _ => {}
    }
    let parent = dir
        .open_dir(if parent.is_empty() { "/" } else { parent })
        .map_err(|e| io_err(&e))?;
    Ok((parent, name))
}

/// `Dir.rename` (H86): the regular file `from` gets the name `to`, only if no entry has `to`.
/// Each parent is opened beneath the root, so both names are single components of a handle
/// inside it and the kernel follows no symlink at either. `from` is opened without following a
/// symlink and checked on the open file, which pins its identity (device, inode): whatever has
/// a name afterwards is compared with it, so an entry swapped in between (a symlink, a
/// directory) is put back and the call is `denied`. A missing `from` is `not-found`, anything
/// but a regular file `denied`, an existing `to` (a dangling symlink too) `exists`. The rename
/// never replaces (Linux `RENAME_NOREPLACE`, macOS `RENAME_EXCL`); on a filesystem without one,
/// a hard link of `from` as `to` (fails on an existing name, follows no symlink), then an unlink
/// of `from`, each name unlinked only while it still has the file's identity (`unlink_if`).
/// Never a copy: across filesystems (`EXDEV`) is `denied`. `native` false (tests only) takes
/// the fallback.
fn rename_file(dir: &RealDir, from: &str, to: &str, native: bool) -> Result<(), IoErr> {
    use rustix::{
        fs::{AtFlags, FileType, Mode, OFlags},
        io::Errno,
    };
    let (src, from) = parent_of(dir, from, |_| IoErr::Denied)?;
    let (dst, to) = parent_of(dir, to, |t| t.map_or(IoErr::NotFound, |_| IoErr::Exists))?;
    let err = |e: Errno| match e {
        Errno::EXIST => IoErr::Exists,
        e => io_err(&io::Error::from_raw_os_error(e.raw_os_error())),
    };
    // Linux: `O_PATH` needs no read permission and has no side effects. Elsewhere a read-only,
    // non-blocking open: a file the host cannot read is `denied`. A symlink is `ELOOP` (or, under
    // `O_PATH`, the link itself): `denied` either way.
    #[cfg(target_os = "linux")]
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    #[cfg(not(target_os = "linux"))]
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let file = rustix::fs::openat(&src, from, flags, Mode::empty()).map_err(err)?;
    let st = rustix::fs::fstat(&file).map_err(err)?;
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
        return Err(IoErr::Denied);
    }
    let id = (st.st_dev, st.st_ino);
    // A cheap early answer; the exclusive rename or link below still decides.
    if dst.symlink_metadata(to).is_ok() {
        return Err(IoErr::Exists);
    }
    // Test only: another writer swaps `from` for a symlink after the check.
    #[cfg(feature = "test-hooks")]
    if from == "hook-swap" {
        let _ = rustix::fs::renameat(&src, "hook-swap.link", &src, from);
    }
    let at = |d: &RealDir, name: &str| {
        let st = rustix::fs::statat(d, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
        Some((st.st_dev, st.st_ino))
    };
    let renamed = match native {
        true => rustix::fs::renameat_with(&src, from, &dst, to, rustix::fs::RenameFlags::NOREPLACE),
        false => Err(Errno::NOSYS),
    };
    match renamed {
        Ok(()) if at(&dst, to) == Some(id) => Ok(()),
        // Something else was moved: put it back (never replacing) and refuse. If `from` was taken
        // meanwhile, it stays at `to`, inside the root.
        Ok(()) => {
            let _ = rustix::fs::renameat_with(&dst, to, &src, from, rustix::fs::RenameFlags::NOREPLACE);
            Err(IoErr::Denied)
        }
        // A guard, not a pattern: on Linux `NOTSUP` and `OPNOTSUPP` are one value.
        Err(e) if [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP].contains(&e) => {
            rustix::fs::linkat(&src, from, &dst, to, AtFlags::empty()).map_err(err)?;
            // Unlink `name` only while it still has identity `want`: a name another writer took
            // meanwhile is left alone. Narrows the window between the check and the unlink.
            let unlink_if = |d: &RealDir, name: &str, want: Option<_>| match want.is_some() && at(d, name) == want {
                true => rustix::fs::unlinkat(d, name, AtFlags::empty()).map(|()| true),
                false => Ok(false),
            };
            if at(&dst, to) != Some(id) {
                // The link is not of this file (`from` was swapped): take back `to` if it is a
                // second name of what `from` now holds, and refuse.
                let _ = unlink_if(&dst, to, at(&src, from));
                return Err(IoErr::Denied);
            }
            // Test only: another writer replaces `from` between the link and the unlink.
            #[cfg(feature = "test-hooks")]
            if from == "hook-replace" {
                let _ = rustix::fs::renameat(&src, "hook-replace.new", &src, from);
            }
            match unlink_if(&src, from, Some(id)) {
                // `from` now names another file, or none: this file's only name is `to`, done.
                Ok(_) => Ok(()),
                Err(e) => {
                    let _ = unlink_if(&dst, to, Some(id));
                    Err(err(e))
                }
            }
        }
        r => r.map_err(err),
    }
}

/// The audit log (H8): one JSON line per host call. Sizes only, never contents. Under `--listen`
/// every request writes to one shared log, and `tag` (`"req":3,"conn":1,`) names the request and
/// its WebSocket connection at the start of each of its lines.
struct Audit {
    out: SharedLog,
    seq: u64,
    tag: String,
}

/// An audit log that runs share.
type SharedLog = Arc<Mutex<Box<dyn Write + Send>>>;

impl Audit {
    /// Write one line (a JSON object) with the tag and flush it. `State::call` does this after the
    /// work, so a crash of the host process inside a host call can lose that call's line.
    fn line(&mut self, line: &str) -> io::Result<()> {
        let tagged = format!("{{{}{}", self.tag, line.strip_prefix('{').unwrap_or(line));
        write_line(&self.out, &tagged)
    }
}

/// Write `line` and a newline to `out` in one write under its lock, then flush: lines from
/// concurrent requests never interleave.
fn write_line(out: &SharedLog, line: &str) -> io::Result<()> {
    let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
    out.write_all(format!("{line}\n").as_bytes())?;
    out.flush()
}

/// A JSON string literal, each character `escape_line` escapes as `\uXXXX` (all are in the BMP):
/// the value is unchanged, and the line holds no terminal escape or bidi control (H54).
fn json(s: &str) -> String {
    let mut o = String::from('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if hidden(c) => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The `(parameter, method)` pairs on `main`'s line of an authority report, such as
/// `main : input read, out create`.
fn main_calls(report: &str) -> HashSet<(String, String)> {
    line_calls(report, "main")
}

/// `main_calls` of both entries, `main` and `init` (L36): what a grant's refusal reads, since
/// both runs get the grant.
pub(crate) fn entry_calls(report: &str) -> HashSet<(String, String)> {
    let mut calls = main_calls(report);
    calls.extend(line_calls(report, "init"));
    calls
}

/// The entry whose report line has `cap method`: `main`, or `init` when only its line has it.
pub fn calling_entry(report: &str, cap: &str, method: &str) -> &'static str {
    let call = (cap.to_string(), method.to_string());
    match main_calls(report).contains(&call) {
        true => "main",
        false => "init",
    }
}

/// The `(parameter, method)` pairs on function `name`'s line of an authority report.
fn line_calls(report: &str, name: &str) -> HashSet<(String, String)> {
    let line = report
        .lines()
        .find_map(|l| l.strip_prefix(name)?.trim_start().strip_prefix(':'));
    let mut pairs = HashSet::new();
    for part in line.map(str::trim).filter(|&l| l != "none").unwrap_or("").split(',') {
        let mut words = part.split_whitespace();
        if let Some(cap) = words.next() {
            pairs.extend(words.map(|m| (cap.to_string(), m.to_string())));
        }
    }
    pairs
}

/// For calls that cannot fail.
fn ok<T>(_: &T) -> String {
    "ok".into()
}

/// `ok`, or the error variant as caps.wit spells it: `TooLarge` is `too-large`, `Status(404)`
/// is `status(404)`.
fn outcome<T, E: std::fmt::Debug>(r: &std::result::Result<T, E>) -> String {
    let Err(e) = r else { return "ok".into() };
    let mut out = String::new();
    let name = format!("{e:?}");
    let name = name.rsplit("::").next().unwrap_or_default();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

impl State {
    /// Run one host function `f` as a counted, checked call. Every host function goes through
    /// here, so none can skip the quota, the report check or the log. `arg` is the path (or the
    /// method name when there is none); `result` names the call's outcome. With a log, the call's
    /// line is written after the work and before this returns, so a crash of the host process
    /// inside a host call can lose that one line. A call refused by a quota, the deadline or the
    /// report check is logged with `stopped:<why>` before the run stops.
    fn call<T>(
        &mut self,
        handle: u32,
        method: &str,
        arg: &str,
        f: impl FnOnce(&mut Self) -> Result<T>,
        result: impl FnOnce(&T) -> String,
    ) -> Result<T> {
        let (start, io) = (Instant::now(), self.io);
        let r = self
            .count_call()
            .and_then(|()| self.check_report(handle, method))
            .and_then(|()| f(self));
        let extra = std::mem::take(&mut self.audit_extra);
        if self.audit.is_none() {
            return r;
        }
        let why = match &r {
            Ok(v) => result(v),
            Err(_) if self.unexpected => "stopped:unexpected".into(),
            Err(_) if self.read_only_write => "stopped:read-only".into(),
            Err(_) if self.too_many_calls => "stopped:calls".into(),
            Err(_) if self.too_much_io => "stopped:io".into(),
            Err(_) if self.timed_out => "stopped:time".into(),
            Err(_) => "stopped:error".into(),
        };
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let written = self.audit_line(handle, method, arg, self.io - io, &why, &extra, ms);
        let r = r?;
        written.map_err(|e| wasmtime::Error::msg(format!("audit: cannot write the log: {e}")))?;
        Ok(r)
    }

    /// One line of the audit log for a call of `method` on `handle`, with the next `seq`: `arg`
    /// cut at 256 characters, `bytes` of I/O, its `result`, `extra` fields (`,"n":1`) and its
    /// duration. Nothing without a log.
    #[allow(clippy::too_many_arguments)]
    fn audit_line(
        &mut self,
        handle: u32,
        method: &str,
        arg: &str,
        bytes: u64,
        result: &str,
        extra: &str,
        ms: f64,
    ) -> io::Result<()> {
        let Some(a) = self.audit.as_mut() else { return Ok(()) };
        let (cap, kind) = self.handles.get(&handle).cloned().unwrap_or(("?".into(), "?"));
        a.seq += 1;
        let line = format!(
            r#"{{"event":"call","seq":{},"cap":{},"kind":"{kind}","method":{},"arg":{},"bytes":{bytes},"result":{}{extra}{},"ms":{ms:.1}}}"#,
            a.seq,
            json(&cap),
            json(method),
            json(&arg.chars().take(256).collect::<String>()),
            json(result),
            if self.unexpected { r#","unexpected":true"# } else { "" },
        );
        a.line(&line)
    }

    /// Stop a call whose `(capability parameter, method)` is not on `main`'s
    /// report line: the checker was wrong.
    fn check_report(&mut self, handle: u32, method: &str) -> Result<()> {
        let cap = self.handles.get(&handle).map_or("?", |h| h.0.as_str());
        if self.allowed.contains(&(cap.to_string(), method.to_string())) {
            return Ok(());
        }
        self.unexpected = true;
        self.audit_msg = format!("audit: call `{cap}.{method}` not in the authority report (a checker bug)");
        Err(wasmtime::Error::msg(self.audit_msg.clone()))
    }

    /// Count one capability call; the call past `call_limit` stops the run.
    fn count_call(&mut self) -> Result<()> {
        self.calls = self.calls.saturating_add(1);
        if self.calls > self.call_limit {
            return Err(self.stop_calls());
        }
        Ok(())
    }

    /// `origin.fake_answer` (`None` for a real grant). With `--http-record`, the record's bytes
    /// beyond the body (already charged) are charged to `--io` first, so records stay within it.
    fn fake_lookup(
        &mut self,
        origin: &Origin,
        method: &'static str,
        path: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> Result<Option<fake::Answer>> {
        let head = origin.record_head(method, path, headers);
        if let Some(h) = &head {
            self.spend_io(h.len())?;
        }
        (origin.fake_answer(method, path, head.as_deref(), body)).map_err(|e| self.stop_record(e))
    }

    /// Stop the run: an `--http-record` could not be written (`msg`).
    fn stop_record(&mut self, msg: String) -> wasmtime::Error {
        self.record_failed = true;
        self.audit_msg = msg.clone();
        wasmtime::Error::msg(msg)
    }

    /// Stop the run for exceeding `--calls`.
    fn stop_calls(&mut self) -> wasmtime::Error {
        self.too_many_calls = true;
        wasmtime::Error::msg("too many host calls")
    }

    /// Count `n` bytes of I/O; the call past `io_limit` stops the run.
    fn spend_io(&mut self, n: usize) -> Result<()> {
        self.io = self.io.saturating_add(n as u64);
        if self.io > self.io_limit {
            self.too_much_io = true;
            return Err(wasmtime::Error::msg("too much I/O"));
        }
        Ok(())
    }

    /// A private handle to the directory behind a guest handle, for a worker thread; `None` for a
    /// handle that is not a live `Granted` (or cannot be cloned).
    fn dir(&mut self, h: &Resource<kio::caps::fs::Dir>) -> Option<RealDir> {
        let g = self.table.get(&Resource::<Granted>::new_borrow(h.rep())).ok()?;
        g.0.try_clone().ok()
    }

    /// Whether the directory behind a guest handle is granted `:ro`: `write`, `create`, `append`,
    /// `remove`, `create_dir` and `rename` are then `denied` (`read_range` and `stat` read).
    fn read_only(&self, h: &Resource<kio::caps::fs::Dir>) -> bool {
        let g = self.table.get(&Resource::<Granted>::new_borrow(h.rep()));
        g.is_ok_and(|g| g.1)
    }

    /// The request behind a guest handle.
    fn request(&self, h: &Resource<kio::caps::web::Incoming>) -> Result<&Request> {
        Ok(self.table.get(&Resource::<Request>::new_borrow(h.rep()))?)
    }

    /// `len` bytes of the request's body from `offset` (checked by the caller): a spooled body is
    /// read on a worker under the run's deadline, as `read_range_file` reads a file, so a stuck
    /// temp filesystem stops the run instead of holding its thread.
    fn body_bytes(&mut self, h: &Resource<kio::caps::web::Incoming>, offset: u64, len: u64) -> Result<Vec<u8>> {
        let req = self.request(h)?;
        let Some(spool) = req.spool.clone() else {
            return Ok(req.body_range(offset, len));
        };
        let read = self.within(move || spool.read_range(offset, len))?;
        read.map_err(|e| wasmtime::Error::msg(format!("the body: {e}")))
    }

    /// Run `work` on a detached thread and wait for it until the run's deadline; past it, stop the
    /// run. The thread finishes in the background and its result is dropped. Past `MAX_WORKERS`
    /// such threads alive in the process, the run stops as a timeout.
    fn within<T: Send + 'static>(&mut self, work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
        let Some(slots) = HOST_POOL.take(1) else {
            return Err(self.stop_timed_out());
        };
        let mut done = self.within_all(vec![Box::new(work)], slots)?;
        Ok(done.pop().expect("one worker, one result"))
    }

    /// The run stops: a host call reached the deadline.
    fn stop_timed_out(&mut self) -> wasmtime::Error {
        self.timed_out = true;
        wasmtime::Error::msg("host call timed out")
    }

    /// Run each of `works` on its own worker thread, holding one of `slots` (its place in a
    /// process-wide pool), and wait for all of them, in order, until the run's deadline; past it,
    /// the run stops as `within`'s does. A run has at most `BATCH_MAX` workers alive: past that
    /// this waits for its own to end, until the deadline.
    fn within_all<T: Send + 'static>(
        &mut self,
        works: Vec<Box<dyn FnOnce() -> T + Send>>,
        slots: Vec<Slot>,
    ) -> Result<Vec<T>> {
        let n = works.len();
        assert_eq!(slots.len(), n, "a pool slot per worker");
        let run = self.workers.clone();
        let mut live = run.live.lock().unwrap_or_else(PoisonError::into_inner);
        while *live + n > BATCH_MAX {
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                drop(live);
                return Err(self.stop_timed_out());
            }
            live = run
                .freed
                .wait_timeout(live, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *live += n;
        drop(live);
        let (tx, rx) = std::sync::mpsc::channel();
        for ((i, work), slot) in works.into_iter().enumerate().zip(slots) {
            let (tx, held) = (tx.clone(), RunSlot(run.clone()));
            std::thread::spawn(move || {
                let _slots = (slot, held);
                let _ = tx.send((i, work()));
            });
        }
        let mut done: Vec<Option<T>> = (0..n).map(|_| None).collect();
        for _ in 0..n {
            let (i, v) = rx
                .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
                .map_err(|e| match e {
                    RecvTimeoutError::Timeout => self.stop_timed_out(),
                    RecvTimeoutError::Disconnected => wasmtime::Error::msg("host call failed"),
                })?;
            done[i] = Some(v);
        }
        Ok(done.into_iter().map(|v| v.expect("every worker answered")).collect())
    }
}

impl kio::caps::fs::HostDir for State {
    fn read(&mut self, d: Resource<kio::caps::fs::Dir>, path: String) -> Result<Result<Vec<u8>, IoErr>> {
        let arg = path.clone();
        self.call(d.rep(), "read", &arg, |s| s.read_file(&d, path), outcome)
    }

    fn create(&mut self, d: Resource<kio::caps::fs::Dir>, path: String, data: Vec<u8>) -> Result<Result<(), IoErr>> {
        let arg = path.clone();
        let create = |s: &mut Self| match s.read_only(&d) {
            true => Ok(Err(IoErr::Denied)),
            false => s.create_file(&d, path, data),
        };
        self.call(d.rep(), "create", &arg, create, outcome)
    }

    fn list(&mut self, d: Resource<kio::caps::fs::Dir>, path: String) -> Result<Result<Vec<String>, IoErr>> {
        let arg = path.clone();
        self.call(d.rep(), "list", &arg, |s| s.list_dir(&d, path), outcome)
    }

    fn write(&mut self, d: Resource<kio::caps::fs::Dir>, path: String, data: Vec<u8>) -> Result<Result<(), IoErr>> {
        let arg = path.clone();
        let write = |s: &mut Self| match s.read_only(&d) {
            true => Ok(Err(IoErr::Denied)),
            false => s.write_file(&d, path, data),
        };
        self.call(d.rep(), "write", &arg, write, outcome)
    }

    fn remove(&mut self, d: Resource<kio::caps::fs::Dir>, path: String) -> Result<Result<(), IoErr>> {
        let arg = path.clone();
        let work = |dir: &RealDir, path: &str| match kind(dir, path)? {
            _ if path.ends_with('/') => Err(IoErr::Denied),
            None => Err(IoErr::NotFound),
            Some(t) if t.is_file() => dir.remove_file(path).map_err(|e| io_err(&e)),
            Some(_) => Err(IoErr::Denied),
        };
        let remove = |s: &mut Self| match s.read_only(&d) {
            true => Ok(Err(IoErr::Denied)),
            false => s.on_dir(&d, path, work),
        };
        self.call(d.rep(), "remove", &arg, remove, outcome)
    }

    fn exists(&mut self, d: Resource<kio::caps::fs::Dir>, path: String) -> Result<Result<bool, IoErr>> {
        let arg = path.clone();
        // Follows a symlink inside the root, as `read` does.
        let work = |dir: &RealDir, path: &str| match dir.metadata(path) {
            Ok(m) => Ok(m.is_file() || m.is_dir()),
            Err(e) => match io_err(&e) {
                IoErr::NotFound => Ok(false),
                e => Err(e),
            },
        };
        self.call(d.rep(), "exists", &arg, |s| s.on_dir(&d, path, work), outcome)
    }

    fn append(&mut self, d: Resource<kio::caps::fs::Dir>, path: String, data: Vec<u8>) -> Result<Result<(), IoErr>> {
        let arg = path.clone();
        let append = |s: &mut Self| match s.read_only(&d) {
            true => Ok(Err(IoErr::Denied)),
            false => s.append_file(&d, path, data),
        };
        self.call(d.rep(), "append", &arg, append, outcome)
    }

    fn create_dir(&mut self, d: Resource<kio::caps::fs::Dir>, path: String) -> Result<Result<(), IoErr>> {
        let arg = path.clone();
        // No check first: cap-std resolves the parent beneath the root and issues one `mkdirat`,
        // which never follows a symlink at the last name, so any existing name is `exists`.
        // `a/` is `denied`, as for `write`, so the kernel never reads a trailing slash.
        // After a timeout the worker may still make the directory, as `create` may the file.
        let work = |dir: &RealDir, path: &str| {
            if path.ends_with('/') {
                return Err(IoErr::Denied);
            }
            match dir.create_dir(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(IoErr::Exists),
                Err(e) => Err(io_err(&e)),
            }
        };
        let create_dir = |s: &mut Self| match s.read_only(&d) {
            true => Ok(Err(IoErr::Denied)),
            false => s.on_dir(&d, path, work),
        };
        self.call(d.rep(), "create_dir", &arg, create_dir, outcome)
    }

    fn read_range(
        &mut self,
        d: Resource<kio::caps::fs::Dir>,
        path: String,
        offset: i64,
        len: i64,
    ) -> Result<Result<Vec<u8>, IoErr>> {
        let arg = path.clone();
        let read = |s: &mut Self| s.read_range_file(&d, path, offset, len);
        self.call(d.rep(), "read_range", &arg, read, outcome)
    }

    fn stat(
        &mut self,
        d: Resource<kio::caps::fs::Dir>,
        path: String,
    ) -> Result<Result<kio::caps::fs::FileStat, IoErr>> {
        let arg = path.clone();
        // One `fstatat`, following a symlink inside the root as `exists` and `read` do.
        let work = |dir: &RealDir, path: &str| {
            use cap_std::fs::MetadataExt;
            let m = dir.metadata(path).map_err(|e| io_err(&e))?;
            if !m.is_file() {
                return Err(IoErr::Denied);
            }
            let size = i64::try_from(m.len()).unwrap_or(i64::MAX);
            Ok(kio::caps::fs::FileStat {
                size,
                inode: m.ino() as i64,
            })
        };
        self.call(d.rep(), "stat", &arg, |s| s.on_dir(&d, path, work), outcome)
    }

    fn rename(&mut self, d: Resource<kio::caps::fs::Dir>, from: String, to: String) -> Result<Result<(), IoErr>> {
        let arg = from.clone();
        // Set before the call, so a call the quota stops logs its `to` too.
        self.audit_extra = format!(r#","to":{}"#, json(&to.chars().take(256).collect::<String>()));
        #[cfg(feature = "test-hooks")]
        let native = !self.link_fallback;
        #[cfg(not(feature = "test-hooks"))]
        let native = true;
        // After a timeout the worker may still rename the file, as `create` may make one.
        let rename = |s: &mut Self| match (s.read_only(&d), check_path(&to)) {
            (true, _) => Ok(Err(IoErr::Denied)),
            (false, Err(e)) => Ok(Err(e)),
            (false, Ok(())) => s.on_dir(&d, from, move |dir, from| rename_file(dir, from, &to, native)),
        };
        self.call(d.rep(), "rename", &arg, rename, outcome)
    }

    fn drop(&mut self, d: Resource<kio::caps::fs::Dir>) -> Result<()> {
        let _ = self.table.delete(Resource::<Granted>::new_own(d.rep()));
        Ok(())
    }
}

impl State {
    fn read_file(&mut self, d: &Resource<kio::caps::fs::Dir>, path: String) -> Result<Result<Vec<u8>, IoErr>> {
        if let Err(e) = check_path(&path) {
            return Ok(Err(e));
        }
        let Some(dir) = self.dir(d) else {
            return Ok(Err(IoErr::Denied));
        };
        // The result and the bytes the host read, which `--io` is charged even when refused.
        let (read, moved) = self.within(move || {
            // Test only: stands in for a read that blocks, since a FIFO is now refused at once.
            #[cfg(feature = "test-hooks")]
            if path == "pipe" {
                std::thread::sleep(Duration::from_secs(10));
            }
            let file = match open_regular(&dir, &path, OpenOptions::new().read(true)) {
                Ok(f) => f,
                Err(e) => return (Err(io_err(&e)), 0),
            };
            // A file over the cap is refused before any of it is read, so nothing is charged.
            let len = match file.metadata() {
                Ok(m) if m.len() > READ_CAP => return (Err(IoErr::TooLarge), 0),
                Ok(m) => m.len(),
                Err(e) => return (Err(io_err(&e)), 0),
            };
            // Test only: the file grows past the cap between the size check and the read.
            #[cfg(feature = "test-hooks")]
            if path == "grows" {
                let grow = dir.open_with(&path, OpenOptions::new().append(true));
                let _ = grow.and_then(|mut f| f.write_all(&vec![b'x'; READ_CAP as usize + 1]));
            }
            // One buffer of the file's size, not a doubling series: macOS's allocator kept
            // the freed blocks of each series resident, 1.1 GB over 100 reads of 9.5 MB (H45).
            let mut data = Vec::new();
            data.reserve_exact(len as usize + 1);
            // One byte past the cap tells a file that grew past it from an exact fit.
            let read = file.take(READ_CAP + 1).read_to_end(&mut data);
            let moved = data.len();
            match read {
                Ok(_) if moved as u64 > READ_CAP => (Err(IoErr::TooLarge), moved),
                Ok(_) => (Ok(data), moved),
                Err(e) => (Err(io_err(&e)), moved),
            }
        })?;
        self.spend_io(moved)?;
        Ok(read)
    }

    /// `Dir.read_range`: at most `len` bytes from `offset` of one regular file, opened once and
    /// read with one seek, so the bytes come from one file whatever happens to the name meanwhile.
    /// The guest refuses a negative argument first (lang/src/eval.rs `cap_arg_error`); one here
    /// came from code that skipped its check, and stops the run. `--io` is charged the bytes read.
    fn read_range_file(
        &mut self,
        d: &Resource<kio::caps::fs::Dir>,
        path: String,
        offset: i64,
        len: i64,
    ) -> Result<Result<Vec<u8>, IoErr>> {
        self.audit_extra = format!(r#","offset":{offset},"len":{len}"#);
        if offset < 0 || len < 0 {
            wasmtime::bail!("Dir.read_range({offset}, {len}): offset and len must be 0 or more");
        }
        if let Err(e) = check_path(&path) {
            return Ok(Err(e));
        }
        // Refused before anything is opened, so nothing is charged.
        if len as u64 > READ_CAP {
            return Ok(Err(IoErr::TooLarge));
        }
        let Some(dir) = self.dir(d) else {
            return Ok(Err(IoErr::Denied));
        };
        let (offset, len) = (offset as u64, len as u64);
        let (read, moved) = self.within(move || {
            let mut file = match open_regular(&dir, &path, OpenOptions::new().read(true)) {
                Ok(f) => f,
                Err(e) => return (Err(io_err(&e)), 0),
            };
            // One buffer of what the file holds there now (H45); a file that grows meanwhile is
            // still read to at most `len`.
            let size = match file.metadata() {
                Ok(m) => m.len(),
                Err(e) => return (Err(io_err(&e)), 0),
            };
            // At or past the end reads nothing; no seek, since a seek that far can fail
            // (EINVAL on Linux past the file system's largest offset).
            if offset >= size {
                return (Ok(Vec::new()), 0);
            }
            let room = (size - offset).min(len);
            let mut data = Vec::new();
            data.reserve_exact(room as usize);
            if let Err(e) = file.seek(io::SeekFrom::Start(offset)) {
                return (Err(io_err(&e)), 0);
            }
            let read = file.take(len).read_to_end(&mut data);
            let moved = data.len();
            match read {
                Ok(_) => (Ok(data), moved),
                Err(e) => (Err(io_err(&e)), moved),
            }
        })?;
        self.spend_io(moved)?;
        Ok(read)
    }

    /// Validate `path`, then run `work` on the granted directory under the run's deadline.
    fn on_dir<T: Send + 'static>(
        &mut self,
        d: &Resource<kio::caps::fs::Dir>,
        path: String,
        work: impl FnOnce(&RealDir, &str) -> Result<T, IoErr> + Send + 'static,
    ) -> Result<Result<T, IoErr>> {
        if let Err(e) = check_path(&path) {
            return Ok(Err(e));
        }
        let Some(dir) = self.dir(d) else {
            return Ok(Err(IoErr::Denied));
        };
        self.within(move || work(&dir, &path))
    }

    fn list_dir(&mut self, d: &Resource<kio::caps::fs::Dir>, path: String) -> Result<Result<Vec<String>, IoErr>> {
        let path = if path.is_empty() { ".".into() } else { path };
        let names = self.on_dir(d, path, |dir, path| {
            let sub = match dir.open_dir(path) {
                Ok(s) => s,
                Err(e) if e.kind() == io::ErrorKind::NotADirectory && dir.metadata(path).is_ok() => {
                    return Err(IoErr::Denied)
                }
                Err(e) => return Err(io_err(&e)),
            };
            let mut names = Vec::new();
            // Every entry counts toward the cap, kept or not, so the host's work is bounded too.
            for (i, entry) in sub.entries().map_err(|e| io_err(&e))?.enumerate() {
                if i == LIST_CAP {
                    return Err(IoErr::TooLarge);
                }
                let entry = entry.map_err(|e| io_err(&e))?;
                let mut t = entry.file_type().map_err(|e| io_err(&e))?;
                // Some filesystems (XFS without ftype, NFS, FUSE) report an unknown type: ask.
                if !t.is_dir() && !t.is_file() && !t.is_symlink() {
                    t = entry.metadata().map_err(|e| io_err(&e))?.file_type();
                }
                // A name that is not UTF-8 cannot cross as a WIT string; it is left out, as is
                // the host's temporary file of a `write` or `create` in flight (or a crashed one).
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if is_temp_name(&name) {
                    continue;
                }
                if t.is_dir() {
                    names.push(name + "/");
                } else if t.is_file() {
                    names.push(name);
                }
            }
            names.sort();
            Ok(names)
        })?;
        match &names {
            Ok(names) => self.spend_io(names.iter().map(String::len).sum())?,
            // The host still read the entries: charge a byte each, so repeating it is bounded.
            Err(IoErr::TooLarge) => self.spend_io(LIST_CAP)?,
            Err(_) => {}
        }
        Ok(names)
    }

    /// Write a temp file beside `path`, then rename it over `path`, so a reader sees the old or
    /// the new file. The rename replaces whatever is at `path` then: if a directory took its place
    /// since the check, the rename fails; if a symlink did, the link itself is replaced. Either
    /// way nothing outside the root is touched.
    fn write_file(
        &mut self,
        d: &Resource<kio::caps::fs::Dir>,
        path: String,
        data: Vec<u8>,
    ) -> Result<Result<(), IoErr>> {
        self.spend_io(data.len())?;
        #[cfg(feature = "test-hooks")]
        let fail_write = self.fail_writes;
        self.on_dir(d, path, move |dir, path| {
            // `a/` can only name a directory; `kind` would report a symlink-to-directory as missing
            // (`ENOTDIR` on macOS) and the rename would then replace the symlink itself.
            if path.ends_with('/') || kind(dir, path)?.is_some_and(|t| !t.is_file()) {
                return Err(IoErr::Denied);
            }
            let temp = match path.rsplit_once('/') {
                Some((parent, _)) => format!("{parent}/{}", temp_name()),
                None => temp_name(),
            };
            let mut file =
                open_regular(dir, &temp, OpenOptions::new().write(true).create_new(true)).map_err(|e| io_err(&e))?;
            let written = file.write_all(&data);
            #[cfg(feature = "test-hooks")]
            let written = if fail_write {
                Err(io::Error::other("injected"))
            } else {
                written
            };
            drop(file);
            let done = written.and_then(|()| dir.rename(&temp, dir, path));
            if let Err(e) = done {
                let _ = dir.remove_file(&temp);
                return Err(io_err(&e));
            }
            Ok(())
        })
    }

    /// Append `data` to the regular file at `path`, created if missing, with one `write` under
    /// `O_APPEND`: the kernel places the bytes at the end atomically, so concurrent appends (the
    /// requests of a `--listen` server) never interleave within a call. A short write (the disk
    /// is full) is `denied` rather than retried, which could interleave.
    fn append_file(
        &mut self,
        d: &Resource<kio::caps::fs::Dir>,
        path: String,
        data: Vec<u8>,
    ) -> Result<Result<(), IoErr>> {
        self.spend_io(data.len())?;
        self.on_dir(d, path, move |dir, path| {
            // As `write`: `a/` and anything but a regular file (a symlink too) are `denied`.
            if path.ends_with('/') || kind(dir, path)?.is_some_and(|t| !t.is_file()) {
                return Err(IoErr::Denied);
            }
            let mut opts = OpenOptions::new();
            opts.append(true).create(true);
            // cap-std's resolver (4.0.3, macOS) reports `ENOENT` to a loser of a concurrent create
            // of the same name, where a plain `open(O_CREAT)` does not: the file then exists, so
            // one more try opens it. Bounded, in case a concurrent `remove` keeps winning (#289).
            let mut file = open_regular(dir, path, &mut opts);
            for _ in 0..3 {
                match &file {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => file = open_regular(dir, path, &mut opts),
                    _ => break,
                }
            }
            let mut file = file.map_err(|e| io_err(&e))?;
            // `write` replaces a file by rename, but `append` changes it in place: a hard link
            // would reach a file outside the grant (#207). Checked on the open file.
            if rustix::fs::fstat(&file).map_or(true, |st| st.st_nlink > 1) {
                return Err(IoErr::Denied);
            }
            match file.write(&data) {
                Ok(n) if n == data.len() => Ok(()),
                Ok(_) => Err(IoErr::Denied),
                Err(e) => Err(io_err(&e)),
            }
        })
    }

    /// Write `data` to a temporary file beside `path`, then give it the name `path` only if no
    /// entry has it (`link_new`), so `path` is absent or complete, never partial (H65). The temp
    /// file is created in the parent's handle, opened through cap-std (no escape), and removed
    /// on every failure. Any existing name (a symlink, even a dangling one) is `Exists`.
    fn create_file(
        &mut self,
        d: &Resource<kio::caps::fs::Dir>,
        path: String,
        data: Vec<u8>,
    ) -> Result<Result<(), IoErr>> {
        // Charged before the file exists, so a refused call leaves nothing behind.
        self.spend_io(data.len())?;
        #[cfg(feature = "test-hooks")]
        let (fail_write, rename) = (self.fail_writes, !self.link_fallback);
        #[cfg(not(feature = "test-hooks"))]
        let rename = true;
        // After a timeout the worker may still create the file, if it was only slow.
        self.on_dir(d, path, move |dir, path| {
            let (parent, name) = path.rsplit_once('/').unwrap_or((".", path));
            match name {
                // `a/` can only name a directory, as for `write`.
                "" => return Err(IoErr::Denied),
                // A directory, if anything: `Exists`, or the error reaching it gives.
                "." | ".." => return Err(kind(dir, path)?.map_or(IoErr::NotFound, |_| IoErr::Exists)),
                _ => {}
            }
            // `/x`: the parent is `/`, which cap-std refuses as an escape.
            let parent = dir
                .open_dir(if parent.is_empty() { "/" } else { parent })
                .map_err(|e| io_err(&e))?;
            // A cheap early answer, so a name already there costs no write; the exclusive link
            // below still decides.
            if parent.symlink_metadata(name).is_ok() {
                return Err(IoErr::Exists);
            }
            let temp = temp_name();
            let mut file = open_regular(&parent, &temp, OpenOptions::new().write(true).create_new(true))
                .map_err(|e| io_err(&e))?;
            let written = file.write_all(&data);
            #[cfg(feature = "test-hooks")]
            let written = if fail_write {
                Err(io::Error::other("injected"))
            } else {
                written
            };
            drop(file);
            match written.and_then(|()| link_new(&parent, &temp, name, rename)) {
                Ok(()) => Ok(()),
                Err(e) => {
                    let _ = parent.remove_file(&temp);
                    match e.kind() {
                        io::ErrorKind::AlreadyExists => Err(IoErr::Exists),
                        _ => Err(io_err(&e)),
                    }
                }
            }
        })
    }
}

impl kio::caps::net::HostHttp for State {
    fn get(
        &mut self,
        h: Resource<kio::caps::net::Http>,
        path: String,
    ) -> Result<Result<Vec<u8>, kio::caps::net::HttpErr>> {
        let arg = path.clone();
        self.call(h.rep(), "get", &arg, |s| s.get_url(&h, path), outcome)
    }

    fn send(
        &mut self,
        h: Resource<kio::caps::net::Http>,
        method: String,
        path: String,
        headers: Vec<String>,
        body: Vec<u8>,
        timeout_ms: i32,
    ) -> Result<Result<HttpResponse, kio::caps::net::HttpErr>> {
        let arg = path.clone();
        self.call(
            h.rep(),
            "send",
            &arg,
            |s| s.send_one(&h, &method, &path, &headers, body, timeout_ms),
            outcome,
        )
    }

    fn send_all(
        &mut self,
        h: Resource<kio::caps::net::Http>,
        reqs: Vec<HttpRequest>,
    ) -> Result<Vec<Result<HttpResponse, kio::caps::net::HttpErr>>> {
        let arg = reqs.len().to_string();
        let refused = |rs: &Vec<_>| if rs.len() > BATCH_MAX { "invalid" } else { "ok" }.to_string();
        self.call(h.rep(), "send_all", &arg, |s| s.send_batch(&h, reqs), refused)
    }

    fn drop(&mut self, h: Resource<kio::caps::net::Http>) -> Result<()> {
        let _ = self.table.delete(Resource::<Origin>::new_own(h.rep()));
        Ok(())
    }
}

use kio::caps::net::{HttpRequest, HttpResponse};

/// The audit fields a finished request adds: its status if it got one, and the body bytes read.
fn received(done: &Performed) -> String {
    match &done.result {
        _ if done.busy => BUSY.into(),
        Ok(r) => format!(r#","status":{},"received":{}"#, r.status, done.read),
        Err(_) => format!(r#","received":{}"#, done.read),
    }
}

/// The audit fields of the redirects a request sent, if any: how many, and the last URL sent.
fn redirects(done: &Performed) -> String {
    match done.hops {
        0 => String::new(),
        n => format!(
            r#","redirects":{n},"to":{}"#,
            json(&done.to.chars().take(256).collect::<String>())
        ),
    }
}

/// Leave a worker the deadline left behind no bytes to read and no calls for more hops.
fn drain(budget: &AtomicI64, calls: &AtomicI64) {
    budget.store(0, Relaxed);
    calls.store(0, Relaxed);
}

/// The audit field of a request not sent because the process had `MAX_HTTP_WORKERS` alive.
const BUSY: &str = r#","busy":true"#;

/// A request not sent: no HTTP worker was free.
fn busy() -> Performed {
    Performed {
        hops: 0,
        to: String::new(),
        over: false,
        read: 0,
        ms: 0.0,
        busy: true,
        cut: false,
        result: Err(kio::caps::net::HttpErr::Timeout),
    }
}

fn audit_failed(e: io::Error) -> wasmtime::Error {
    wasmtime::Error::msg(format!("audit: cannot write the log: {e}"))
}

impl State {
    /// The grant behind `h`.
    fn origin(&self, h: &Resource<kio::caps::net::Http>) -> Option<Origin> {
        self.table.get(&Resource::<Origin>::new_borrow(h.rep())).ok().cloned()
    }

    fn get_url(
        &mut self,
        h: &Resource<kio::caps::net::Http>,
        path: String,
    ) -> Result<Result<Vec<u8>, kio::caps::net::HttpErr>> {
        use kio::caps::net::HttpErr;
        let Some(origin) = self.origin(h) else {
            return Ok(Err(HttpErr::Denied));
        };
        let Some(url) = origin.url(&path) else {
            return Ok(Err(HttpErr::Denied));
        };
        let req = Outbound {
            url,
            method: "GET",
            headers: Vec::new(),
            body: Vec::new(),
            timeout: HTTP_TIMEOUT,
            as_get: true,
            fake: self.fake_lookup(&origin, "GET", &path, &[], &[])?,
        };
        let mut extra = origin.injected();
        let done = self.finish(&origin, req, &mut extra)?;
        if done.busy {
            extra += BUSY;
        }
        self.audit_extra = extra;
        Ok(done.result.map(|r| r.body))
    }

    /// Do `req` on an HTTP worker, then count its redirects and charge what it read; `busy` if
    /// the process has no HTTP worker free. `extra` gets the redirects sent; if the run stops
    /// here, it is the call's audit fields.
    fn finish(&mut self, origin: &Origin, req: Outbound, extra: &mut String) -> Result<Performed> {
        let Some(slots) = HTTP_POOL.take(1) else {
            return Ok(busy());
        };
        let (o, deadline) = (origin.clone(), self.deadline);
        let budget = Arc::new(AtomicI64::new(self.io_left()));
        let calls = Arc::new(AtomicI64::new(self.calls_left()));
        let (b, c) = (budget.clone(), calls.clone());
        let work: Box<dyn FnOnce() -> Performed + Send> = Box::new(move || perform(&o, &req, deadline, &b, &c));
        // A worker the deadline left behind stops reading at its next chunk and sends no more hops.
        let mut done = (self.within_all(vec![work], slots)).inspect_err(|_| drain(&budget, &calls))?;
        let done = done.pop().expect("one worker, one result");
        *extra += &redirects(&done);
        if let Err(e) = (self.at_deadline(std::slice::from_ref(&done))).and_then(|()| self.settle(&done)) {
            self.audit_extra = std::mem::take(extra);
            return Err(e);
        }
        Ok(done)
    }

    /// Calls the run may still make before `--calls` stops it: what a request's redirects reserve
    /// from (`perform`).
    fn calls_left(&self) -> i64 {
        i64::from(self.call_limit) - i64::from(self.calls)
    }

    /// A request still in flight at the run's deadline stops the run as a timeout (H24): its
    /// result, `timeout` or a late answer, is never the program's. A request's own shorter
    /// timeout is still `timeout` to the program.
    fn at_deadline(&mut self, done: &[Performed]) -> Result<()> {
        if Instant::now() >= self.deadline || done.iter().any(|d| d.cut) {
            return Err(self.stop_timed_out());
        }
        Ok(())
    }

    /// Bytes the run may still read or write before `--io` stops it: a response's `read_body`
    /// budget, so no worker holds what the run could never be charged for.
    fn io_left(&self) -> i64 {
        i64::try_from(self.io_limit.saturating_sub(self.io)).unwrap_or(i64::MAX)
    }

    /// Count each redirect a request sent as a call, and charge the body read, even when it was
    /// refused. A redirect not sent for want of a call stops the run as `--calls` does.
    fn settle(&mut self, done: &Performed) -> Result<()> {
        for _ in 0..done.hops {
            self.count_call()?;
        }
        if done.over {
            return Err(self.stop_calls());
        }
        self.spend_io(done.read)
    }

    /// Check one `send`: the method is one of `METHODS` (else `invalid`) that `origin` allows
    /// (else `denied`), the path as `get`'s, the headers (`parse_headers`), the body at most
    /// `BODY_CAP` (charged to `--io` here). `extra` gets the audit fields known so far: the method,
    /// the header names once they pass, never a value, and the body size.
    #[allow(clippy::too_many_arguments)]
    fn prepare(
        &mut self,
        origin: &Origin,
        method: &str,
        path: &str,
        headers: &[String],
        body: Vec<u8>,
        timeout: Duration,
        extra: &mut String,
    ) -> Result<Result<Outbound, kio::caps::net::HttpErr>> {
        use kio::caps::net::HttpErr;
        *extra += &format!(r#","http":{}"#, json(&method.chars().take(32).collect::<String>()));
        let Some(&method) = METHODS.iter().find(|m| **m == method) else {
            return Ok(Err(HttpErr::Invalid));
        };
        if !origin.allows(method) {
            return Ok(Err(HttpErr::Denied));
        }
        let Some(url) = origin.url(path) else {
            return Ok(Err(HttpErr::Denied));
        };
        let Some(headers) = parse_headers(headers) else {
            return Ok(Err(HttpErr::Invalid));
        };
        let names: Vec<String> = headers.iter().map(|(n, _)| json(n)).collect();
        *extra += &format!(r#","headers":[{}]"#, names.join(","));
        // The host sets this header; the program may not replace or repeat it.
        if headers.iter().any(|(n, _)| origin.injects(n)) {
            return Ok(Err(HttpErr::Invalid));
        }
        if body.len() > BODY_CAP {
            return Ok(Err(HttpErr::TooLarge));
        }
        *extra += &origin.injected();
        self.spend_io(body.len())?;
        *extra += &format!(r#","sent":{}"#, body.len());
        let fake = self.fake_lookup(origin, method, path, &headers, &body)?;
        Ok(Ok(Outbound {
            url,
            method,
            headers,
            body,
            timeout,
            as_get: false,
            fake,
        }))
    }

    fn send_one(
        &mut self,
        h: &Resource<kio::caps::net::Http>,
        method: &str,
        path: &str,
        headers: &[String],
        body: Vec<u8>,
        timeout_ms: i32,
    ) -> Result<Result<HttpResponse, kio::caps::net::HttpErr>> {
        let Some(origin) = self.origin(h) else {
            return Ok(Err(kio::caps::net::HttpErr::Denied));
        };
        let mut extra = format!(r#","timeout_ms":{timeout_ms}"#);
        let Some(timeout) = request_timeout(timeout_ms.into()) else {
            self.audit_extra = extra;
            return Ok(Err(kio::caps::net::HttpErr::Invalid));
        };
        let r = match self.prepare(&origin, method, path, headers, body, timeout, &mut extra)? {
            Ok(req) => {
                let done = self.finish(&origin, req, &mut extra)?;
                extra += &received(&done);
                done.result.map(response)
            }
            Err(e) => Err(e),
        };
        self.audit_extra = extra;
        Ok(r)
    }

    /// `send_all`: every request checked as a `send`, each counted as a call (the batch's own
    /// count is the first), issued together on workers and awaited until the run's deadline; the
    /// workers' redirects reserve from one count of the calls left. One audit line per request
    /// issued or refused, with the batch's id and the request's index, before the batch's own
    /// line, also when the batch stops the run.
    fn send_batch(
        &mut self,
        h: &Resource<kio::caps::net::Http>,
        reqs: Vec<HttpRequest>,
    ) -> Result<Vec<Result<HttpResponse, kio::caps::net::HttpErr>>> {
        use kio::caps::net::HttpErr;
        self.batches += 1;
        let batch = self.batches;
        self.audit_extra = format!(r#","batch":{batch}"#);
        let n = reqs.len();
        if n > BATCH_MAX {
            return Ok((0..n).map(|_| Err(HttpErr::Invalid)).collect());
        }
        let Some(origin) = self.origin(h) else {
            return Ok((0..n).map(|_| Err(HttpErr::Denied)).collect());
        };
        for _ in 1..n {
            self.count_call()?;
        }
        let mut works: Vec<Box<dyn FnOnce() -> Performed + Send>> = Vec::new();
        // One read budget for the batch's workers, set once every body is charged, and one count
        // of the calls their redirects may reserve.
        let budget = Arc::new(AtomicI64::new(0));
        let calls = Arc::new(AtomicI64::new(self.calls_left()));
        // Per request: its path, body bytes and audit fields, and the error that refused it, if
        // any (else its worker's result is the next of `done`).
        let mut checked = Vec::with_capacity(n);
        for (i, r) in reqs.into_iter().enumerate() {
            let mut extra = format!(r#","batch":{batch},"index":{i}"#);
            let timeout = request_timeout(r.timeout_ms.into()).expect("a u32 is not negative");
            let sent = r.body.len() as u64;
            let refused = match self.prepare(&origin, &r.method, &r.path, &r.headers, r.body, timeout, &mut extra)? {
                Err(e) => Some(e),
                Ok(req) => {
                    let (o, deadline) = (origin.clone(), self.deadline);
                    let (budget, calls) = (budget.clone(), calls.clone());
                    works.push(Box::new(move || perform(&o, &req, deadline, &budget, &calls)));
                    None
                }
            };
            checked.push((r.path, sent, extra, refused));
        }
        budget.store(self.io_left(), Relaxed);
        // The batch is sent whole or, with too few HTTP workers free in the process, not at all.
        let done = match HTTP_POOL.take(works.len()) {
            None => works.iter().map(|_| busy()).collect(),
            // Workers the deadline left behind stop reading at their next chunk and send no more hops.
            Some(slots) => {
                let done = (self.within_all(works, slots)).inspect_err(|_| drain(&budget, &calls))?;
                self.at_deadline(&done)?;
                done
            }
        };
        let mut done = done.into_iter();
        let mut results = Vec::with_capacity(n);
        // The first request whose redirects or body stop the run; each still gets its line.
        let mut stop = Ok(());
        for (path, sent, mut extra, refused) in checked {
            let (bytes, ms, result) = match refused {
                Some(e) => (0, 0.0, Err(e)),
                None => {
                    let d = done.next().expect("a worker per request issued");
                    stop = stop.and_then(|()| self.settle(&d));
                    extra += &redirects(&d);
                    extra += &received(&d);
                    (sent + d.read as u64, d.ms, d.result.map(response))
                }
            };
            let why = outcome(&result);
            self.audit_line(h.rep(), "send", &path, bytes, &why, &extra, ms)
                .map_err(audit_failed)?;
            results.push(result);
        }
        stop.map(|()| results)
    }
}

/// A request's `timeout_ms` as its limit: 0 is `HTTP_TIMEOUT`, a positive value is capped at it,
/// a negative one is `None` (`invalid`).
fn request_timeout(ms: i64) -> Option<Duration> {
    match ms {
        0 => Some(HTTP_TIMEOUT),
        1.. => Some(Duration::from_millis(ms as u64).min(HTTP_TIMEOUT)),
        _ => None,
    }
}

fn response(r: Inbound) -> HttpResponse {
    HttpResponse {
        status: r.status,
        headers: r.headers,
        body: r.body,
    }
}

/// One HTTP request as the host parsed it. `Kio::run_web` grants it as `req`.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    pub target: String,
    pub header_names: Vec<String>,
    pub header_values: Vec<String>,
    /// The body, when it fits `SPOOL_MEMORY`; empty when it is in `spool`.
    pub body: Vec<u8>,
    /// A body over `SPOOL_MEMORY` (H74), received before the run into a file the host owns.
    pub spool: Option<Spool>,
    /// The client's IP as `--listen` accepted the socket (H64); empty for a request with no
    /// socket (`Kio::run_web`, `kio test`).
    pub peer: String,
}

impl Request {
    /// The body's bytes, wherever they are.
    pub fn body_len(&self) -> u64 {
        self.spool.as_ref().map_or(self.body.len() as u64, Spool::len)
    }

    /// `len` bytes of an in-memory body from `offset`: fewer at the end, none at or past it. A
    /// spooled body is read by `Spool::read_range` under the run's deadline (`State::body_bytes`).
    fn body_range(&self, offset: u64, len: u64) -> Vec<u8> {
        let from = (offset.min(self.body.len() as u64)) as usize;
        let to = from + (len.min((self.body.len() - from) as u64)) as usize;
        self.body[from..to].to_vec()
    }
}

/// A request body a server keeps in memory; a larger one is spooled (H74).
pub const SPOOL_MEMORY: usize = 1 << 20;

/// Bytes in every live request-body `Spool` of the process: a server's spooled bodies together
/// stay within `Limits::spool` (H74 review M1), whatever `--body-mb` allows each request.
static SPOOLED: AtomicU64 = AtomicU64::new(0);

/// Bytes in every live response `Spool` (H75): a budget of their own, the same size, so a
/// response draining to a slow client never takes an upload's room (H75 review H1).
static SPOOLED_OUT: AtomicU64 = AtomicU64::new(0);

/// The bytes spooled right now, bodies and responses (tests).
#[doc(hidden)]
pub fn spooled_bytes() -> u64 {
    SPOOLED.load(Relaxed) + SPOOLED_OUT.load(Relaxed)
}

/// The bytes response spools hold right now (tests).
#[doc(hidden)]
pub fn spooled_response_bytes() -> u64 {
    SPOOLED_OUT.load(Relaxed)
}

/// A request body the host spooled before the run (H74): a file in the system temp directory,
/// created with mode 0600 and unlinked at once, so it has no name while the run holds it and is
/// gone when the last `Request` holding it is dropped. Never under a granted `--dir`.
#[derive(Clone, Debug)]
pub struct Spool {
    inner: Arc<SpoolFile>,
    len: u64,
}

/// The file and what it holds against its count (`SPOOLED` or `SPOOLED_OUT`), released when the
/// last `Spool` clone drops.
#[derive(Debug)]
struct SpoolFile {
    file: std::fs::File,
    charged: AtomicU64,
    budget: u64,
    count: &'static AtomicU64,
}

impl Drop for SpoolFile {
    fn drop(&mut self) {
        self.count.fetch_sub(self.charged.load(Relaxed), Relaxed);
    }
}

impl Spool {
    /// A new, empty spool for a request body in the system temp directory, allowed to hold what
    /// fits under `budget` bytes of bodies spooled process-wide (`Limits::spool`).
    pub fn new(budget: u64) -> io::Result<Spool> {
        Spool::made(budget, &SPOOLED)
    }

    /// `new` for a response written in pieces (H75), under the responses' own `budget`.
    fn for_response(budget: u64) -> io::Result<Spool> {
        Spool::made(budget, &SPOOLED_OUT)
    }

    fn made(budget: u64, count: &'static AtomicU64) -> io::Result<Spool> {
        let mut salt = [0u8; 8];
        getrandom::fill(&mut salt).map_err(|e| io::Error::other(format!("the OS gave no randomness: {e}")))?;
        let path = std::env::temp_dir().join(format!(
            ".kio-body-{}-{:016x}",
            std::process::id(),
            u64::from_le_bytes(salt)
        ));
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(&path)?;
        // Unlinked before anything is written: a crash leaves nothing, and no name can be opened.
        std::fs::remove_file(&path)?;
        Ok(Spool {
            inner: Arc::new(SpoolFile {
                file,
                charged: AtomicU64::new(0),
                budget,
                count,
            }),
            len: 0,
        })
    }

    /// Append `data` at the end. `QuotaExceeded` when the process's spools would pass the budget:
    /// nothing is written, and the request is refused.
    pub fn append(&mut self, data: &[u8]) -> io::Result<()> {
        let n = data.len() as u64;
        let count = self.inner.count;
        if count.fetch_add(n, Relaxed) + n > self.inner.budget {
            count.fetch_sub(n, Relaxed);
            let what = if std::ptr::eq(count, &SPOOLED_OUT) {
                "responses"
            } else {
                "request bodies"
            };
            return Err(io::Error::new(
                io::ErrorKind::QuotaExceeded,
                format!("spooled {what} would pass {} bytes", self.inner.budget),
            ));
        }
        self.inner.charged.fetch_add(n, Relaxed);
        (&self.inner.file).write_all(data)?;
        self.len += n;
        Ok(())
    }

    /// The bytes spooled.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether nothing was spooled.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// `len` bytes from `offset`: fewer at the end, none at or past it. Positioned reads, so
    /// clones of the handle share no cursor.
    pub(crate) fn read_range(&self, offset: u64, len: u64) -> io::Result<Vec<u8>> {
        use std::os::unix::fs::FileExt;
        let room = self.len.saturating_sub(offset).min(len) as usize;
        let mut data = vec![0; room];
        let mut done = 0;
        while done < room {
            match self.inner.file.read_at(&mut data[done..], offset + done as u64) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        data.truncate(done);
        Ok(data)
    }
}

/// Two spools are equal when they are the same file (clones of one handle).
impl PartialEq for Spool {
    fn eq(&self, other: &Spool) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner) && self.len == other.len
    }
}

impl Eq for Spool {}

/// A spool could not be made or written: the process's spools would pass their budget, or the
/// temp directory is full or unwritable. One line on stderr at most a minute, since a client can
/// bring either on; `what` is `body` (a request's, H74) or `response` (one written in pieces,
/// H75).
pub(crate) fn spool_refused(what: &str, e: &io::Error) {
    static LAST: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    match &mut *last {
        Some((at, held)) if at.elapsed() < Duration::from_secs(60) => *held += 1,
        state => {
            let held = state.map_or(0, |(_, n)| n);
            eprintln!("request refused: cannot spool the {what}: {e} ({held} more refused since the last line)");
            *state = Some((Instant::now(), 0));
        }
    }
}

/// The first response a run sent. `Kio::run_web` grants the sender as `res`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// The body, when it fits `SPOOL_MEMORY`; empty when it is in `spool`.
    pub body: Vec<u8>,
    /// A body written in pieces (H75) that outgrew `SPOOL_MEMORY`, in a file the host owns; the
    /// connection reads it as the client takes it.
    pub spool: Option<Spool>,
    /// A response to `HEAD` written in pieces (H77): the `content-length` its head carries. The
    /// pieces were counted and charged, never kept, so `body` is empty and `spool` `None`.
    pub head_len: Option<u64>,
}

impl Response {
    /// The body's bytes, wherever they are.
    pub fn body_len(&self) -> u64 {
        self.spool.as_ref().map_or(self.body.len() as u64, Spool::len)
    }

    /// The whole body, read from the spool when there is one (tests; the connection streams it).
    pub fn body_bytes(&self) -> io::Result<Vec<u8>> {
        match &self.spool {
            Some(s) => s.read_range(0, s.len()),
            None => Ok(self.body.clone()),
        }
    }

    /// The 503 the host answers when a response's spool is refused (its budget, the temp
    /// directory), `retry-after: 1` as every 503 a server answers carries.
    fn unavailable() -> Self {
        Response {
            status: 503,
            headers: vec![("retry-after".into(), "1".into())],
            body: vec![],
            spool: None,
            head_len: None,
        }
    }
}

/// A response begun and not yet ended (H75): its head, and the body so far, in memory to
/// `SPOOL_MEMORY` and past that in a spool the host owns (`body` is then empty). For a `HEAD`
/// request (H77) only the bytes written are counted, in `head`.
struct Pending {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    spool: Option<Spool>,
    head: Option<u64>,
}

impl Pending {
    fn total(&self) -> u64 {
        self.head
            .unwrap_or_else(|| self.spool.as_ref().map_or(self.body.len() as u64, Spool::len))
    }

    /// The audit fields of the sent response: its `"total"`, and `"head":true` for `HEAD`.
    fn audit(&self) -> String {
        let head = if self.head.is_some() { r#","head":true"# } else { "" };
        format!(r#","total":{}{head}"#, self.total())
    }

    fn into_response(self) -> Response {
        Response {
            status: self.status,
            headers: self.headers,
            body: self.body,
            spool: self.spool,
            head_len: self.head,
        }
    }
}

/// One request's response slot: the sender until the response is sent, then `None`; a response
/// `begin` opened and `end` has not sent waits in `pending`.
#[derive(Default)]
pub(crate) struct Outbox {
    deliver: Option<Deliver>,
    pending: Option<Pending>,
    /// The request is a `HEAD` (H77): a response in pieces keeps none of its body.
    head: bool,
    /// The host answered 503 itself: a response spool was refused (H75 review L4).
    pub(crate) refused: bool,
}

/// After the run (H75): a response begun and not ended is sent as `end` would have, if `main`
/// returned a value or `Ok` (`ok`), and dropped otherwise, with its spool: the client then gets
/// the 500 a run that never sent gets. Returns the sender if nothing was sent.
pub(crate) fn finish_response(slot: &Sent, ok: bool) -> Option<Deliver> {
    let mut s = slot.lock().unwrap_or_else(PoisonError::into_inner);
    match (s.pending.take(), ok) {
        (Some(p), true) => {
            if let Some(deliver) = s.deliver.take() {
                let _ = deliver.send(p.into_response());
            }
            None
        }
        _ => s.deliver.take(),
    }
}

/// The `Incoming` and `Outgoing` grants for one request, named `names`, and the slot holding
/// `deliver` until `Outgoing.send` sends the response down it.
fn web_grants(s: &mut State, request: Request, deliver: Deliver, names: (&str, &str)) -> Result<(Sent, Handles)> {
    let sent: Sent = Arc::new(Mutex::new(Outbox {
        deliver: Some(deliver),
        pending: None,
        head: request.method == "HEAD",
        refused: false,
    }));
    s.outbox = Some(sent.clone());
    let req = s.table.push(request)?;
    let res = s.table.push(sent.clone())?;
    let handles = Handles {
        incomings: vec![(names.0.to_string(), Resource::new_own(req.rep()))],
        outgoings: vec![(names.1.to_string(), Resource::new_own(res.rep()))],
        ..Handles::default()
    };
    Ok((sent, handles))
}

/// The `WsMessage` and `WsSend` grants for one event, named `names`, and the outbox the
/// sends fill. `closed` makes every send `closed`.
fn ws_grants(
    s: &mut State,
    event: ws::WsEvent,
    closed: bool,
    names: &(String, String),
) -> Result<(ws::Sends, Handles)> {
    let sends = ws::Sends::default();
    sends.lock().unwrap_or_else(PoisonError::into_inner).closed = closed;
    let msg = s.table.push(event)?;
    let conn = s.table.push(sends.clone())?;
    let handles = Handles {
        messages: vec![(names.0.clone(), Resource::new_own(msg.rep()))],
        senders: vec![(names.1.clone(), Resource::new_own(conn.rep()))],
        ..Handles::default()
    };
    Ok((sends, handles))
}

/// One request's or event's grants, already in the store's table, by `main` parameter name.
#[derive(Default)]
struct Handles {
    incomings: Vec<(String, Resource<kio::caps::web::Incoming>)>,
    outgoings: Vec<(String, Resource<kio::caps::web::Outgoing>)>,
    messages: Vec<(String, Resource<kio::caps::ws::WsMessage>)>,
    senders: Vec<(String, Resource<kio::caps::ws::WsSend>)>,
}

/// Where the first valid `outgoing.send` sends its response, at once (H18).
pub type Deliver = tokio::sync::oneshot::Sender<Response>;

/// The response slot, shared so the host can answer after the run when `main` never sent, or
/// send what it began (H75).
pub(crate) type Sent = Arc<Mutex<Outbox>>;

/// Whether `s` could split a header line.
fn has_crlf(s: &str) -> bool {
    s.contains(['\r', '\n'])
}

impl kio::caps::web::HostIncoming for State {
    fn method(&mut self, r: Resource<kio::caps::web::Incoming>) -> Result<String> {
        self.call(r.rep(), "method", "method", |s| Ok(s.request(&r)?.method.clone()), ok)
    }

    fn target(&mut self, r: Resource<kio::caps::web::Incoming>) -> Result<String> {
        self.call(r.rep(), "target", "target", |s| Ok(s.request(&r)?.target.clone()), ok)
    }

    fn header_names(&mut self, r: Resource<kio::caps::web::Incoming>) -> Result<Vec<String>> {
        self.call(
            r.rep(),
            "header_names",
            "header_names",
            |s| Ok(s.request(&r)?.header_names.clone()),
            ok,
        )
    }

    fn header_values(&mut self, r: Resource<kio::caps::web::Incoming>) -> Result<Vec<String>> {
        self.call(
            r.rep(),
            "header_values",
            "header_values",
            |s| Ok(s.request(&r)?.header_values.clone()),
            ok,
        )
    }

    /// The whole body, up to `READ_CAP`; a larger one stops the run (H74): it is read in ranges.
    fn body(&mut self, r: Resource<kio::caps::web::Incoming>) -> Result<Vec<u8>> {
        self.call(
            r.rep(),
            "body",
            "body",
            |s| {
                let len = s.request(&r)?.body_len();
                if len > READ_CAP {
                    wasmtime::bail!("the body is {len} bytes; read it with body_range");
                }
                let body = s.body_bytes(&r, 0, len)?;
                s.spend_io(body.len())?;
                Ok(body)
            },
            ok,
        )
    }

    fn peer(&mut self, r: Resource<kio::caps::web::Incoming>) -> Result<String> {
        self.call(r.rep(), "peer", "peer", |s| Ok(s.request(&r)?.peer.clone()), ok)
    }

    /// The body's bytes; no `--io`.
    fn body_len(&mut self, r: Resource<kio::caps::web::Incoming>) -> Result<i64> {
        self.call(
            r.rep(),
            "body_len",
            "body_len",
            |s| Ok(i64::try_from(s.request(&r)?.body_len()).unwrap_or(i64::MAX)),
            ok,
        )
    }

    /// `len` bytes of the body from `offset`, as `Dir.read_range` reads a file. The guest refuses
    /// a negative argument or `len` over 10 MB first (lang/src/eval.rs `body_range_error`); one
    /// here came from code that skipped its check, and stops the run. `--io` is charged the bytes
    /// returned.
    fn body_range(&mut self, r: Resource<kio::caps::web::Incoming>, offset: i64, len: i64) -> Result<Vec<u8>> {
        self.call(
            r.rep(),
            "body_range",
            "body_range",
            |s| {
                s.audit_extra = format!(r#","offset":{offset},"len":{len}"#);
                if let Some(msg) = lang::eval::body_range_error(offset, len) {
                    wasmtime::bail!("{msg}");
                }
                let data = s.body_bytes(&r, offset as u64, len as u64)?;
                s.spend_io(data.len())?;
                Ok(data)
            },
            ok,
        )
    }

    fn drop(&mut self, r: Resource<kio::caps::web::Incoming>) -> Result<()> {
        let _ = self.table.delete(Resource::<Request>::new_own(r.rep()));
        Ok(())
    }
}

impl kio::caps::web::HostOutgoing for State {
    fn send(
        &mut self,
        r: Resource<kio::caps::web::Outgoing>,
        status: u16,
        header_names: Vec<String>,
        header_values: Vec<String>,
        body: Vec<u8>,
    ) -> Result<Result<(), kio::caps::web::WebErr>> {
        self.call(
            r.rep(),
            "send",
            "send",
            |s| s.send_response(&r, status, header_names, header_values, body),
            outcome,
        )
    }

    /// H75: the head of a response whose body follows in `write` pieces, checked as `send`'s
    /// first three; a `content-length` or `transfer-encoding` header is `invalid` too (the host
    /// sets the length at `end`). `already-sent` after `send`, `begin` or `end`.
    fn begin(
        &mut self,
        r: Resource<kio::caps::web::Outgoing>,
        status: u16,
        header_names: Vec<String>,
        header_values: Vec<String>,
    ) -> Result<Result<(), kio::caps::web::WebErr>> {
        self.call(
            r.rep(),
            "begin",
            "begin",
            |s| s.begin_response(&r, status, header_names, header_values),
            outcome,
        )
    }

    /// H75: one piece of the body, spooled by the host (memory to `SPOOL_MEMORY`, then a file
    /// bounded by `--io`, which every byte is charged to, and the process's spool budget);
    /// nothing reaches the client before `end`. `invalid` before `begin`; `already-sent` after
    /// `end` or `send`.
    fn write(
        &mut self,
        r: Resource<kio::caps::web::Outgoing>,
        chunk: Vec<u8>,
    ) -> Result<Result<(), kio::caps::web::WebErr>> {
        self.call(r.rep(), "write", "write", |s| s.write_chunk(&r, chunk), outcome)
    }

    /// H75: sends the begun response with its `content-length` down the oneshot `send` uses;
    /// `main` may go on. `invalid` before `begin`; `already-sent` twice.
    fn end(&mut self, r: Resource<kio::caps::web::Outgoing>) -> Result<Result<(), kio::caps::web::WebErr>> {
        self.call(r.rep(), "end", "end", |s| s.end_response(&r), outcome)
    }

    fn drop(&mut self, r: Resource<kio::caps::web::Outgoing>) -> Result<()> {
        let _ = self.table.delete(Resource::<Sent>::new_own(r.rep()));
        Ok(())
    }
}

impl State {
    /// The response slot behind a guest handle.
    fn outbox(&self, r: &Resource<kio::caps::web::Outgoing>) -> Result<Sent> {
        Ok(self.table.get(&Resource::<Sent>::new_borrow(r.rep()))?.clone())
    }

    fn begin_response(
        &mut self,
        r: &Resource<kio::caps::web::Outgoing>,
        status: u16,
        header_names: Vec<String>,
        header_values: Vec<String>,
    ) -> Result<Result<(), kio::caps::web::WebErr>> {
        use kio::caps::web::WebErr;
        let sent = self.outbox(r)?;
        let mut slot = sent.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.deliver.is_none() || slot.pending.is_some() {
            return Ok(Err(WebErr::AlreadySent));
        }
        let framing = |n: &String| {
            ["content-length", "transfer-encoding"]
                .iter()
                .any(|f| n.eq_ignore_ascii_case(f))
        };
        let valid = (200..=599).contains(&status)
            && header_names.len() == header_values.len()
            && header_names.iter().chain(&header_values).all(|s| !has_crlf(s))
            && !header_names.iter().any(framing);
        if !valid {
            return Ok(Err(WebErr::Invalid));
        }
        slot.pending = Some(Pending {
            status,
            headers: header_names.into_iter().zip(header_values).collect(),
            body: Vec::new(),
            spool: None,
            head: slot.head.then_some(0),
        });
        Ok(Ok(()))
    }

    /// Append `chunk` to the begun response. `--io` is charged first, so the spool never holds
    /// more than `--io` allows; past `SPOOL_MEMORY` the body moves to a spool, written on a
    /// worker under the run's deadline as `body_bytes` reads one. A spool refused (the budget,
    /// the temp directory) answers the client 503 here and stops the run.
    fn write_chunk(
        &mut self,
        r: &Resource<kio::caps::web::Outgoing>,
        chunk: Vec<u8>,
    ) -> Result<Result<(), kio::caps::web::WebErr>> {
        use kio::caps::web::WebErr;
        self.spend_io(chunk.len())?;
        let sent = self.outbox(r)?;
        let mut slot = sent.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(pending) = slot.pending.as_mut() else {
            let e = if slot.deliver.is_none() {
                WebErr::AlreadySent
            } else {
                WebErr::Invalid
            };
            return Ok(Err(e));
        };
        // H77: a `HEAD` response's body is never sent, so it is counted (and charged to `--io`
        // above) but not kept: no memory, no spool, nothing against the spool budget.
        if let Some(n) = pending.head.as_mut() {
            *n += chunk.len() as u64;
            return Ok(Ok(()));
        }
        if pending.spool.is_none() && pending.body.len() + chunk.len() <= SPOOL_MEMORY {
            pending.body.extend_from_slice(&chunk);
            return Ok(Ok(()));
        }
        // The lock is not held while the disk is written; nothing else reaches the slot during
        // the run, and the run stops if this does not return.
        let (spool, held) = (pending.spool.take(), std::mem::take(&mut pending.body));
        drop(slot);
        let budget = self.spool_budget;
        let written = self.within(move || {
            let mut spool = match spool {
                Some(s) => s,
                None => Spool::for_response(budget)?,
            };
            if !held.is_empty() {
                spool.append(&held)?;
            }
            spool.append(&chunk)?;
            Ok::<Spool, io::Error>(spool)
        })?;
        let mut slot = sent.lock().unwrap_or_else(PoisonError::into_inner);
        match written {
            Ok(spool) => {
                if let Some(p) = slot.pending.as_mut() {
                    p.spool = Some(spool);
                }
                Ok(Ok(()))
            }
            Err(e) => {
                spool_refused("response", &e);
                slot.pending = None;
                slot.refused = true;
                if let Some(deliver) = slot.deliver.take() {
                    let _ = deliver.send(Response::unavailable());
                }
                wasmtime::bail!("cannot spool the response (the client got 503): {e}");
            }
        }
    }

    fn end_response(&mut self, r: &Resource<kio::caps::web::Outgoing>) -> Result<Result<(), kio::caps::web::WebErr>> {
        use kio::caps::web::WebErr;
        let sent = self.outbox(r)?;
        let mut slot = sent.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(pending) = slot.pending.take() else {
            let e = if slot.deliver.is_none() {
                WebErr::AlreadySent
            } else {
                WebErr::Invalid
            };
            return Ok(Err(e));
        };
        self.audit_extra = pending.audit();
        // The receiver may be gone (the client left); `main` runs on either way.
        if let Some(deliver) = slot.deliver.take() {
            let _ = deliver.send(pending.into_response());
        }
        self.sent_at = Some(self.calls);
        Ok(Ok(()))
    }

    fn send_response(
        &mut self,
        r: &Resource<kio::caps::web::Outgoing>,
        status: u16,
        header_names: Vec<String>,
        header_values: Vec<String>,
        body: Vec<u8>,
    ) -> Result<Result<(), kio::caps::web::WebErr>> {
        use kio::caps::web::WebErr;
        self.spend_io(body.len())?;
        let sent = self.outbox(r)?;
        let mut slot = sent.lock().unwrap_or_else(PoisonError::into_inner);
        // After `begin` (H75) the response is in pieces: `send` is `already-sent` as after `end`.
        if slot.deliver.is_none() || slot.pending.is_some() {
            return Ok(Err(WebErr::AlreadySent));
        }
        // An invalid response is not recorded, so the guest may send a valid one.
        let valid = (200..=599).contains(&status)
            && header_names.len() == header_values.len()
            && header_names.iter().chain(&header_values).all(|s| !has_crlf(s));
        if !valid {
            return Ok(Err(WebErr::Invalid));
        }
        let headers = header_names.into_iter().zip(header_values).collect();
        // The receiver may be gone (the client left); `main` runs on either way.
        if let Some(deliver) = slot.deliver.take() {
            let _ = deliver.send(Response {
                status,
                headers,
                body,
                spool: None,
                head_len: None,
            });
        }
        self.sent_at = Some(self.calls);
        Ok(Ok(()))
    }
}

/// Where an `Rng` grant's randomness comes from (`--rng name` or `--rng name=seed:N`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RngSpec {
    /// The operating system's (`getrandom`).
    Os,
    /// A ChaCha20 stream keyed by the seed: the same values every run. Under `--listen` each
    /// request's stream is keyed by the seed and the request number.
    Seed(u64),
}

impl RngSpec {
    /// Parse what follows `name=` in `--rng`, if anything: nothing is the OS, `seed:N` a seed.
    pub fn parse(spec: Option<&str>) -> std::result::Result<Self, String> {
        match spec {
            None => Ok(RngSpec::Os),
            Some(s) => match s.strip_prefix("seed:").and_then(|n| n.parse::<u64>().ok()) {
                Some(n) => Ok(RngSpec::Seed(n)),
                None => Err(format!(
                    "{s:?}: expected `seed:N` (N a non-negative integer), or no `=` for the OS's randomness"
                )),
            },
        }
    }

    /// For the audit header.
    fn label(&self) -> String {
        match self {
            RngSpec::Os => "os".into(),
            RngSpec::Seed(n) => format!("seed:{n}"),
        }
    }
}

/// What a `Clock` grant tells (`--clock name` or `--clock name=fixed:..`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockSpec {
    System,
    /// Always this many milliseconds since the Unix epoch.
    Fixed(i64),
}

impl ClockSpec {
    /// Parse what follows `name=` in `--clock`, if anything: nothing is the system clock,
    /// `fixed:<ms>` or `fixed:<RFC 3339 UTC time ending in Z>` one fixed time.
    pub fn parse(spec: Option<&str>) -> std::result::Result<Self, String> {
        let Some(s) = spec else { return Ok(ClockSpec::System) };
        let bad = || {
            format!(
                "{s:?}: expected `fixed:<ms>` or `fixed:YYYY-MM-DDTHH:MM:SS[.fff]Z`, or no `=` for the system clock"
            )
        };
        let t = s.strip_prefix("fixed:").ok_or_else(bad)?;
        if let Ok(ms) = t.parse::<i64>() {
            return Ok(ClockSpec::Fixed(ms));
        }
        rfc3339_ms(t).map(ClockSpec::Fixed).ok_or_else(bad)
    }

    fn label(&self) -> String {
        match self {
            ClockSpec::System => "system".into(),
            ClockSpec::Fixed(ms) => format!("fixed:{ms}"),
        }
    }
}

/// Milliseconds since the Unix epoch of `YYYY-MM-DDTHH:MM:SS[.fff]Z` (digits as written, UTC
/// only); `None` for anything else, including a day the month does not have.
fn rfc3339_ms(t: &str) -> Option<i64> {
    let t = t.strip_suffix('Z')?;
    let (date, time) = t.split_once('T')?;
    let num = |s: &str, digits: usize| {
        (s.len() == digits && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<i64>().ok())?
    };
    let [y, mo, d] = <[&str; 3]>::try_from(date.split('-').collect::<Vec<_>>()).ok()?;
    let (hms, frac) = time.split_once('.').map_or((time, "000"), |(a, b)| (a, b));
    let [h, mi, s] = <[&str; 3]>::try_from(hms.split(':').collect::<Vec<_>>()).ok()?;
    let (y, mo, d) = (num(y, 4)?, num(mo, 2)?, num(d, 2)?);
    let (h, mi, s) = (num(h, 2)?, num(mi, 2)?, num(s, 2)?);
    let ms = match frac.len() {
        1..=3 => num(frac, frac.len())? * 10i64.pow(3 - frac.len() as u32),
        _ => return None,
    };
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days_in_month = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=12).contains(&mo) || d < 1 || d > days_in_month[mo as usize - 1] || h > 23 || mi > 59 || s > 59 {
        return None;
    }
    // Days from 1970-01-01 (Howard Hinnant's `days_from_civil`).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + s * 1000 + ms)
}

/// Where a `Log` grant writes (`--log name=path`, appended, or `name=-`, stderr), shared by every
/// run of the process; each line is one write under the lock, so lines never interleave.
#[derive(Clone)]
pub struct LogSink {
    out: SharedLog,
    /// The path, or `-`, for the audit header (with `:json` when `json`).
    label: String,
    /// Granted `:json` (H52): lines are written by `json_line`, not `escape_line`.
    json: bool,
}

impl LogSink {
    pub fn stderr() -> Self {
        LogSink::new(Box::new(io::stderr()), "-")
    }

    /// `file`, opened to append by the caller (main.rs `open_append`), at `path`.
    pub fn file(file: std::fs::File, path: &str) -> Self {
        LogSink::new(Box::new(file), path)
    }

    pub fn new(out: Box<dyn Write + Send>, label: &str) -> Self {
        LogSink {
            out: Arc::new(Mutex::new(out)),
            label: label.into(),
            json: false,
        }
    }

    /// This sink granted `:json` (H52).
    pub fn json(self) -> Self {
        LogSink {
            label: format!("{}:json", self.label),
            json: true,
            ..self
        }
    }
}

/// The path of a `--log` spec (`-` for stderr) and whether it ends in `:json` (H52).
pub fn log_split(spec: &str) -> (&str, bool) {
    match spec.strip_suffix(":json") {
        Some(path) if !path.is_empty() => (path, true),
        _ => (spec, false),
    }
}

/// The `--rng`, `--clock`, `--log`, `--db`, `--hmac`, `--secret` and `--value` grants, by `main`
/// parameter name. Every run (every request under `--listen`) gets fresh handles to them; a
/// `Log`'s byte budget is per run; a `Db` outlives runs, so each run gets a handle to the same
/// one (db.rs); an `Hmac` key, a `Secret` value and a `Value` are read once, at start.
#[derive(Clone, Default)]
pub struct Sources {
    pub rngs: Vec<(String, RngSpec)>,
    pub clocks: Vec<(String, ClockSpec)>,
    pub logs: Vec<(String, LogSink)>,
    pub dbs: Vec<(String, Arc<db::Db>)>,
    pub hmacs: Vec<(String, HmacKey)>,
    pub secrets: Vec<(String, SecretValue)>,
    pub values: Vec<(String, ValueText)>,
    /// The `Dir` grants given `:ro` (H27), by name.
    pub read_only_dirs: Vec<String>,
}

impl Sources {
    /// Keeps the grants whose name `keep` accepts.
    fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.rngs.retain(|(n, _)| keep(n));
        self.clocks.retain(|(n, _)| keep(n));
        self.logs.retain(|(n, _)| keep(n));
        self.dbs.retain(|(n, _)| keep(n));
        self.hmacs.retain(|(n, _)| keep(n));
        self.secrets.retain(|(n, _)| keep(n));
        self.values.retain(|(n, _)| keep(n));
    }
}

/// An `--hmac` grant: the key, and whether `sign` is refused (`:verify`). Its `Debug` never
/// shows the key.
#[derive(Clone, Debug)]
pub struct HmacKey {
    key: KeyBytes,
    verify_only: bool,
}

/// An `HmacKey`'s bytes, which need not be UTF-8 (`--hmac k=hex:..`); shown as `Secret` is.
#[derive(Clone)]
struct KeyBytes(Arc<[u8]>);

impl std::fmt::Debug for KeyBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

impl HmacKey {
    /// A key of `value`'s bytes as given. Refused: empty, or over 8 KB (a file is read only that
    /// far, so a longer key would be cut short). `kio run` also refuses one of only whitespace.
    pub fn new(value: impl Into<Vec<u8>>, verify_only: bool) -> std::result::Result<Self, String> {
        let value: Vec<u8> = value.into();
        if value.is_empty() {
            return Err("the key is empty\n  hint: set it to the key".into());
        }
        if value.len() > HEADER_MAX {
            return Err(format!("the key is over {HEADER_MAX} bytes\n  hint: use a shorter key"));
        }
        Ok(HmacKey {
            key: KeyBytes(value.into()),
            verify_only,
        })
    }

    /// What the audit header shows: the methods the grant allows, never the key.
    pub(crate) fn label(&self) -> String {
        if self.verify_only { "verify" } else { "sign,verify" }.into()
    }

    /// Whether `sign` is refused (`:verify`).
    pub fn verify_only(&self) -> bool {
        self.verify_only
    }
}

/// A `--secret` grant (H33): a value the program can only compare. Its `Debug` never shows it.
#[derive(Clone, Debug)]
pub struct SecretValue(Secret);

impl SecretValue {
    /// A value of `value`'s bytes as given. Refused: empty, or over 8 KB (a file is read only
    /// that far, so a longer value would be cut short). `kio run` also refuses one of only
    /// whitespace.
    pub fn new(value: String) -> std::result::Result<Self, String> {
        if value.is_empty() {
            return Err("the value is empty\n  hint: set it to the secret".into());
        }
        if value.len() > HEADER_MAX {
            return Err(format!(
                "the value is over {HEADER_MAX} bytes\n  hint: use a shorter secret"
            ));
        }
        Ok(SecretValue(Secret(value.into())))
    }

    /// What the audit header shows: the one method the grant allows, never the value.
    pub(crate) fn label(&self) -> String {
        "matches".into()
    }
}

/// A `--value name=TEXT` grant (H35): a run-time value for `main`, read with `get`. Not a secret:
/// the audit header shows it (`label`).
/// The second field marks a property's case (`ValueText::case_input`).
#[derive(Clone, Debug)]
pub struct ValueText(Arc<str>, bool);

/// The most bytes a `--value` holds.
pub const VALUE_MAX: usize = 4 << 10;

/// The most bytes of a `kio mcp` tool call's arguments, as JSON (H59).
pub const ARGS_MAX: usize = 1 << 20;

impl ValueText {
    /// `text` as given, which may be empty. Refused: over `VALUE_MAX` bytes, or any control
    /// character (a value is one line of plain text; a file under a `--dir` holds more).
    pub fn new(text: String) -> std::result::Result<Self, String> {
        if text.len() > VALUE_MAX {
            return Err(format!(
                "the value is over {VALUE_MAX} bytes\n  hint: `--value` takes at most 4 KB; put a longer value in a file under a `--dir`"
            ));
        }
        if let Some(c) = text.chars().find(|c| c.is_control()) {
            return Err(format!(
                "the value holds a control character (U+{:04X})\n  hint: `--value` takes one line of plain text; put more in a file under a `--dir`",
                c as u32
            ));
        }
        Ok(ValueText(text.into(), false))
    }

    /// A property case's values, `lang::prop::encode`d, for the entry `lang::prop::data_entry`
    /// builds (LIB14): granted by the host alone, as `lang::prop::CASE_INPUT`, which no program
    /// can name. Reading it is part of the case as building its values was before: not a call,
    /// I/O or an audit line, and the audit header leaves it out.
    pub(crate) fn case_input(text: String) -> Self {
        ValueText(text.into(), true)
    }

    /// A `kio mcp` tool call's arguments, `text` their JSON (H59): granted by the host alone, to
    /// the parameter the operator's tools.json names. Read and audited as a `--value` is; at
    /// most `ARGS_MAX` bytes, no control character (JSON escapes them).
    pub fn arguments(text: String) -> std::result::Result<Self, String> {
        if text.len() > ARGS_MAX {
            return Err(format!(
                "the arguments are {} bytes as JSON; a tool takes at most {ARGS_MAX} (1 MB)\n  hint: send less, or ask the operator for a tool that reads the data from a granted directory",
                text.len()
            ));
        }
        if text.chars().any(char::is_control) {
            return Err("the arguments hold a control character".into());
        }
        Ok(ValueText(text.into(), false))
    }

    /// What the audit header shows: the value, ASCII only, `\` doubled and every other character
    /// escaped (as `kio review`'s grants line shows it), so no character passes for another. A
    /// tool call's arguments over `VALUE_MAX` show as their size and SHA-256.
    pub(crate) fn label(&self) -> String {
        if self.0.len() > VALUE_MAX {
            let sha = lang::digest::to_hex(&lang::digest::sha256(self.0.as_bytes()));
            return format!("sha256:{sha} ({} bytes)", self.0.len());
        }
        (self.0.chars())
            .map(|c| match c {
                '\\' => "\\\\".to_string(),
                ' '..='~' => c.to_string(),
                c => format!("\\u{{{:02x}}}", c as u32),
            })
            .collect()
    }
}

/// The first write (`write`, `create`, `append`, `remove`, `create_dir`, `rename`) an authority report's
/// `main` line shows on the `Dir` `name`: a `:ro` grant of `name` is then refused (H27).
pub fn dir_write_in_report(report: &str, name: &str) -> Option<&'static str> {
    let calls = entry_calls(report);
    ["write", "create", "append", "remove", "create_dir", "rename"]
        .into_iter()
        .find(|m| calls.contains(&(name.to_string(), m.to_string())))
}

/// Whether `main`'s report line has `name sign`: a `:verify` grant of `name` is then refused.
pub fn signs_in_report(report: &str, name: &str) -> bool {
    entry_calls(report).contains(&(name.to_string(), "sign".to_string()))
}

/// HMAC-SHA256 (RFC 2104) of `msg` under `key`, over lang's SHA-256.
fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    use lang::digest::sha256;
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&sha256(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + msg.len());
    inner.extend(k.iter().map(|b| b ^ 0x36));
    inner.extend_from_slice(msg);
    let mut outer = Vec::with_capacity(96);
    outer.extend(k.iter().map(|b| b ^ 0x5c));
    outer.extend_from_slice(&sha256(&inner));
    sha256(&outer)
}

/// A granted `Rng` in the resource table.
enum Randomness {
    Os,
    Seeded(Box<rand_chacha::ChaCha20Rng>),
}

impl Randomness {
    /// `spec`'s source for request `stream` (0 for a one-shot run): a seeded stream is the
    /// ChaCha20 stream of that number under a key holding the seed.
    fn new(spec: RngSpec, stream: u64) -> Self {
        use rand_chacha::rand_core::SeedableRng;
        match spec {
            RngSpec::Os => Randomness::Os,
            RngSpec::Seed(seed) => {
                let mut key = [0u8; 32];
                key[..8].copy_from_slice(&seed.to_le_bytes());
                let mut rng = rand_chacha::ChaCha20Rng::from_seed(key);
                rng.set_stream(stream);
                Randomness::Seeded(Box::new(rng))
            }
        }
    }

    fn fill(&mut self, out: &mut [u8]) -> Result<()> {
        use rand_chacha::rand_core::Rng;
        match self {
            Randomness::Os => {
                getrandom::fill(out).map_err(|e| wasmtime::Error::msg(format!("the OS gave no randomness: {e}")))
            }
            Randomness::Seeded(rng) => {
                rng.fill_bytes(out);
                Ok(())
            }
        }
    }

    fn next_u64(&mut self) -> Result<u64> {
        let mut b = [0u8; 8];
        self.fill(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }
}

/// The most bytes one `Rng.bytes` gives (`lang::eval::RNG_BYTES_MAX`).
const RNG_BYTES_MAX: u32 = 65_536;
/// The longest `Clock.sleep_ms` (`lang::eval::SLEEP_MS_MAX`).
const SLEEP_MS_MAX: i64 = 60_000;

impl kio::caps::rng::Host for State {}
impl kio::caps::clock::Host for State {}
impl kio::caps::log::Host for State {}
impl kio::caps::hmac::Host for State {}

impl kio::caps::hmac::HostHmac for State {
    /// `denied` under `:verify`. The message's bytes are charged to `--io`.
    fn sign(
        &mut self,
        h: Resource<kio::caps::hmac::Hmac>,
        msg: Vec<u8>,
    ) -> Result<Result<Vec<u8>, kio::caps::hmac::HmacErr>> {
        self.call(
            h.rep(),
            "sign",
            "sign",
            |s| {
                s.audit_extra = format!(r#","len":{}"#, msg.len());
                if s.table.get(&Resource::<HmacKey>::new_borrow(h.rep()))?.verify_only {
                    return Ok(Err(kio::caps::hmac::HmacErr::Denied));
                }
                s.spend_io(msg.len())?;
                let k = s.table.get(&Resource::<HmacKey>::new_borrow(h.rep()))?;
                Ok(Ok(hmac_sha256(&k.key.0, &msg).to_vec()))
            },
            outcome,
        )
    }

    /// Whether `mac` is `msg`'s HMAC, compared in constant time; `false` for a wrong length.
    fn verify(&mut self, h: Resource<kio::caps::hmac::Hmac>, msg: Vec<u8>, mac: Vec<u8>) -> Result<bool> {
        self.call(
            h.rep(),
            "verify",
            "verify",
            |s| {
                s.audit_extra = format!(r#","len":{}"#, msg.len());
                s.spend_io(msg.len() + mac.len())?;
                let k = s.table.get(&Resource::<HmacKey>::new_borrow(h.rep()))?;
                Ok(lang::digest::ct_eq(&hmac_sha256(&k.key.0, &msg), &mac))
            },
            |v| v.to_string(),
        )
    }

    fn drop(&mut self, h: Resource<kio::caps::hmac::Hmac>) -> Result<()> {
        let _ = self.table.delete(Resource::<HmacKey>::new_own(h.rep()));
        Ok(())
    }
}

impl kio::caps::secret::Host for State {}

impl kio::caps::secret::HostSecret for State {
    /// Whether `presented` is the value, compared in constant time; `false` at once for another
    /// length. The audit line has the result and the presented length (`bytes`, charged to
    /// `--io`), never either value.
    fn matches(&mut self, h: Resource<kio::caps::secret::Secret>, presented: String) -> Result<bool> {
        self.call(
            h.rep(),
            "matches",
            "matches",
            |s| {
                s.spend_io(presented.len())?;
                let v = s.table.get(&Resource::<SecretValue>::new_borrow(h.rep()))?;
                Ok(secret_eq(v.0 .0.as_bytes(), presented.as_bytes()))
            },
            |v| v.to_string(),
        )
    }

    fn drop(&mut self, h: Resource<kio::caps::secret::Secret>) -> Result<()> {
        let _ = self.table.delete(Resource::<SecretValue>::new_own(h.rep()));
        Ok(())
    }
}

impl kio::caps::value::Host for State {}

impl kio::caps::value::HostValue for State {
    /// The value as given; its bytes are charged to `--io`, as a `Dir` read's.
    fn get(&mut self, h: Resource<kio::caps::value::Value>) -> Result<String> {
        let v = self.table.get(&Resource::<ValueText>::new_borrow(h.rep()))?;
        if v.1 {
            return Ok(v.0.to_string());
        }
        self.call(
            h.rep(),
            "get",
            "get",
            |s| {
                let v = s.table.get(&Resource::<ValueText>::new_borrow(h.rep()))?.0.clone();
                s.spend_io(v.len())?;
                Ok(v.to_string())
            },
            ok,
        )
    }

    fn drop(&mut self, h: Resource<kio::caps::value::Value>) -> Result<()> {
        let _ = self.table.delete(Resource::<ValueText>::new_own(h.rep()));
        Ok(())
    }
}

impl kio::caps::rng::HostRng for State {
    fn bytes(&mut self, r: Resource<kio::caps::rng::Rng>, n: u32) -> Result<Vec<u8>> {
        self.call(r.rep(), "bytes", "bytes", |s| s.random_bytes(&r, n), ok)
    }

    fn int(&mut self, r: Resource<kio::caps::rng::Rng>, lo: i64, hi: i64) -> Result<i64> {
        self.call(r.rep(), "int", "int", |s| s.random_int(&r, lo, hi), ok)
    }

    fn drop(&mut self, r: Resource<kio::caps::rng::Rng>) -> Result<()> {
        let _ = self.table.delete(Resource::<Randomness>::new_own(r.rep()));
        Ok(())
    }
}

impl State {
    /// The guest checks `n` before calling (lang/src/eval.rs `cap_arg_error`); one past the cap
    /// here came from code that skipped its check, and stops the run. The bytes are charged
    /// to `--io`.
    fn random_bytes(&mut self, r: &Resource<kio::caps::rng::Rng>, n: u32) -> Result<Vec<u8>> {
        self.audit_extra = format!(r#","n":{n}"#);
        if n > RNG_BYTES_MAX {
            wasmtime::bail!("Rng.bytes({n}): the count must be 0 to {RNG_BYTES_MAX}");
        }
        self.spend_io(n as usize)?;
        let src = self.table.get_mut(&Resource::<Randomness>::new_borrow(r.rep()))?;
        let mut out = vec![0; n as usize];
        src.fill(&mut out)?;
        Ok(out)
    }

    /// Uniform in `lo..hi` by rejection: draw 64 bits masked to the width's bit length until
    /// the draw is below the width (at least every second draw is). The same source, so the
    /// same values, for the interpreter and compiled code.
    fn random_int(&mut self, r: &Resource<kio::caps::rng::Rng>, lo: i64, hi: i64) -> Result<i64> {
        self.audit_extra = format!(r#","lo":{lo},"hi":{hi}"#);
        if lo >= hi {
            wasmtime::bail!("Rng.int({lo}, {hi}): lo must be less than hi");
        }
        // 1 to u64::MAX: the whole `i64` range fits.
        let width = hi.wrapping_sub(lo) as u64;
        let mask = u64::MAX.checked_shr((width - 1).leading_zeros()).unwrap_or(0);
        let src = self.table.get_mut(&Resource::<Randomness>::new_borrow(r.rep()))?;
        loop {
            let draw = src.next_u64()? & mask;
            if draw < width {
                return Ok(lo.wrapping_add(draw as i64));
            }
        }
    }
}

impl kio::caps::clock::HostClock for State {
    fn now_ms(&mut self, c: Resource<kio::caps::clock::Clock>) -> Result<i64> {
        self.call(
            c.rep(),
            "now_ms",
            "now_ms",
            |s| {
                let now = match s.table.get(&Resource::<ClockSpec>::new_borrow(c.rep()))? {
                    ClockSpec::System => unix_ms(),
                    ClockSpec::Fixed(ms) => *ms,
                };
                s.audit_extra = format!(r#","now":{now}"#);
                Ok(now)
            },
            ok,
        )
    }

    fn sleep_ms(&mut self, c: Resource<kio::caps::clock::Clock>, ms: i64) -> Result<()> {
        self.call(c.rep(), "sleep_ms", "sleep_ms", |s| s.sleep(&c, ms), ok)
    }

    fn drop(&mut self, c: Resource<kio::caps::clock::Clock>) -> Result<()> {
        let _ = self.table.delete(Resource::<ClockSpec>::new_own(c.rep()));
        Ok(())
    }
}

impl State {
    /// The guest checks `ms` before calling (lang/src/eval.rs `cap_arg_error`); one outside the
    /// range here came from code that skipped its check, and stops the run. A fixed clock does
    /// not wait: its time (this run's handle's) moves forward by `ms`. A wait that would pass
    /// the run's deadline waits until the deadline and stops the run as a timeout, so no sleep
    /// outlives the run (under `--listen`, the request).
    fn sleep(&mut self, c: &Resource<kio::caps::clock::Clock>, ms: i64) -> Result<()> {
        self.audit_extra = format!(r#","sleep_ms":{ms}"#);
        if !(0..=SLEEP_MS_MAX).contains(&ms) {
            wasmtime::bail!("Clock.sleep_ms({ms}): the duration must be 0 to {SLEEP_MS_MAX}");
        }
        if let ClockSpec::Fixed(t) = self.table.get_mut(&Resource::<ClockSpec>::new_borrow(c.rep()))? {
            *t = t.saturating_add(ms);
            return Ok(());
        }
        let wait = Duration::from_millis(ms as u64);
        let left = self.deadline.saturating_duration_since(Instant::now());
        if wait >= left {
            std::thread::sleep(left);
            return Err(self.stop_timed_out());
        }
        std::thread::sleep(wait);
        Ok(())
    }
}

/// Milliseconds since the Unix epoch now; negative before it.
fn unix_ms() -> i64 {
    let ms = |d: Duration| i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => ms(d),
        Err(e) => -ms(e.duration()),
    }
}

/// One run's handle on a `Log` grant: the sink, the request number under `--listen` (each
/// line's `req 3: `, or `{"req":3,"line":..}` under `:json`) and the bytes this run has written.
struct LogHandle {
    sink: LogSink,
    req: Option<u64>,
    written: u64,
}

/// The most escaped bytes in one `Log.write` line, and in one run's lines together.
const LOG_LINE_MAX: usize = 64 << 10;
const LOG_RUN_MAX: u64 = 1 << 20;

/// A line as the log holds it: `\` as `\\`, LF, CR and tab as `\n`, `\r` and `\t`, any other
/// control character (C0, DEL, C1), the line and paragraph separators (U+2028, U+2029) and the
/// bidirectional controls (U+202A-E, U+2066-9) as `\u{XX}`. So a line is one line, holds no
/// terminal escape, and reads in the order it was written (no Trojan-source reordering can hide
/// its prefix). Never shorter than `s`.
pub fn escape_line(s: &str) -> String {
    escape(s, true)
}

/// `escape_line` with `\` kept as it is, for a diagnostic: its message quotes source text or a
/// value already written as a kio literal (`"x\"y"`), which doubling would garble. Still one
/// line with no terminal escape (H30), though a `\n` it shows may be the two characters.
pub fn escape_shown(s: &str) -> String {
    escape(s, false)
}

/// A message as lines, each `escape_shown`: a failed `assert_eq`, `sides` its two values (L47),
/// as `assert_eq failed`, `  left: ..` and ` right: ..`; any other message as one line, whatever
/// its text (an `expect` or `assert` message shaped like those three lines stays one).
pub fn message_lines(msg: &str, sides: Option<[&str; 2]>) -> Vec<String> {
    match sides {
        Some([l, r]) => vec![
            "assert_eq failed".to_string(),
            format!("  left: {}", escape_shown(l)),
            format!(" right: {}", escape_shown(r)),
        ],
        None => vec![escape_shown(msg)],
    }
}

/// Whether `escape_line` writes `c` other than as itself, `\` aside: a control character (C0,
/// DEL, C1), U+2028-202E (line and paragraph separators, bidirectional embeddings and overrides)
/// or U+2066-9 (bidirectional isolates).
fn hidden(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn escape(s: &str, backslash: bool) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' if backslash => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if hidden(c) => o.push_str(&format!("\\u{{{:02x}}}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

/// A line of a `:json` log (H52): `s` as it is when it is one JSON value (RFC 8259, as serde_json
/// reads it: not a number past f64, a lone surrogate escape or nesting past 128), except that
/// whitespace between tokens other than a space (tab, LF, CR) is written as a space, and a
/// character `hidden` holds inside a string (DEL, C1, U+2028-202E, U+2066-9, which JSON allows
/// raw) as `\uXXXX`, the same value. Anything else is written as a JSON string of `s`, escaped
/// the same way. So each line is one JSON value on one line with no `hidden` character, and a
/// one-line JSON value with none written byte for byte. Never shorter than `s`.
pub fn json_line(s: &str) -> String {
    let text = match serde_json::from_str::<serde_json::Value>(s) {
        Ok(_) => std::borrow::Cow::Borrowed(s),
        Err(_) => std::borrow::Cow::Owned(serde_json::Value::from(s).to_string()),
    };
    let mut o = String::with_capacity(text.len());
    let (mut in_str, mut esc) = (false, false);
    for c in text.chars() {
        match c {
            // After a `\` in a valid string: one of `"\/bfnrtu`.
            _ if esc => esc = false,
            '\\' if in_str => esc = true,
            '"' => in_str = !in_str,
            c if hidden(c) && in_str => {
                o.push_str(&format!("\\u{:04x}", c as u32));
                continue;
            }
            // Between tokens a valid value holds no control character but tab, LF and CR.
            c if hidden(c) => {
                o.push(' ');
                continue;
            }
            _ => {}
        }
        o.push(c);
    }
    o
}

impl kio::caps::log::HostLog for State {
    fn write(&mut self, l: Resource<kio::caps::log::Log>, line: String) -> Result<Result<(), kio::caps::log::LogErr>> {
        self.call(l.rep(), "write", "write", |s| s.log_line(&l, line), outcome)
    }

    fn drop(&mut self, l: Resource<kio::caps::log::Log>) -> Result<()> {
        let _ = self.table.delete(Resource::<LogHandle>::new_own(l.rep()));
        Ok(())
    }
}

impl State {
    /// Escape `line`, refuse it past the line or run cap (`too-large`, nothing written), charge
    /// its bytes to `--io`, and write it with the prefix and a newline in one locked write.
    fn log_line(
        &mut self,
        l: &Resource<kio::caps::log::Log>,
        line: String,
    ) -> Result<Result<(), kio::caps::log::LogErr>> {
        // Escaping never shrinks a line, so one over the cap is refused before it is escaped:
        // escaping a line of control characters takes six times its bytes.
        if line.len() > LOG_LINE_MAX {
            return Ok(Err(kio::caps::log::LogErr::TooLarge));
        }
        let h = self.table.get_mut(&Resource::<LogHandle>::new_borrow(l.rep()))?;
        let (escaped, prefix) = match (h.sink.json, h.req) {
            (false, req) => (escape_line(&line), req.map_or(String::new(), |n| format!("req {n}: "))),
            (true, None) => (json_line(&line), String::new()),
            (true, Some(n)) => (format!(r#"{{"req":{n},"line":{}}}"#, json_line(&line)), String::new()),
        };
        let total = h.written.saturating_add(escaped.len() as u64);
        if escaped.len() > LOG_LINE_MAX || total > LOG_RUN_MAX {
            return Ok(Err(kio::caps::log::LogErr::TooLarge));
        }
        h.written = total;
        let (out, text) = (h.sink.out.clone(), format!("{prefix}{escaped}"));
        self.spend_io(escaped.len())?;
        write_line(&out, &text).map_err(|e| wasmtime::Error::msg(format!("log: cannot write: {e}")))?;
        Ok(Ok(()))
    }
}

/// Per-run limits. `stack` is bytes of Wasm stack, 2 MB by default: about 43,000 calls of a small
/// function (87,000 of one whose only recursion is itself, inlined into itself once: C8c3). Fuel
/// is Wasm instructions: compiled code spends 10 to 60 times less than the interpreter did per
/// program, so the defaults are a tenth of the interpreter's (C5), which keeps at least the
/// headroom typical programs had.
#[derive(Clone, Copy)]
pub struct Limits {
    pub fuel: u64,
    pub timeout_secs: u64,
    pub stack: usize,
    /// Bytes of guest linear memory.
    pub memory: usize,
    /// Capability calls.
    pub calls: u32,
    /// Bytes read plus written.
    pub io: u64,
    /// Bytes of a request body a server receives (`--body-mb`, H74); over it, 413 before the run.
    pub body: usize,
    /// Bytes a server's spooled request bodies may hold at once (`ListenLimits::spool_budget`,
    /// H74 review M1), and, separately, its responses written in pieces (H75 review H1): two
    /// budgets of this size. A request that would pass the first is 503, and so is a response
    /// past the second. 0 outside `--listen`, where no body is spooled (a `Kio::run_web` test
    /// that writes a response past 1 MB sets it).
    pub spool: u64,
}

/// `--body-mb`'s largest value.
pub const BODY_MB_MAX: u64 = 1024;

impl Default for Limits {
    fn default() -> Self {
        Limits {
            fuel: 10_000_000_000,
            timeout_secs: 10,
            stack: 2 << 20,
            memory: 256 << 20,
            calls: 10_000,
            io: 100 << 20,
            body: SPOOL_MEMORY,
            spool: 0,
        }
    }
}

impl Limits {
    /// Per-request limits for serving (web decision 9): 10 million fuel, 64 MB, 5 s, and 1,000
    /// calls (#164: with 10,000 one request could make 10,000 outbound requests in 5 s).
    pub fn web() -> Self {
        Limits {
            fuel: 10_000_000,
            timeout_secs: 5,
            memory: 64 << 20,
            calls: 1_000,
            ..Limits::default()
        }
    }
}

/// `(name, path)` of each `Dir` grant, for the audit header.
pub type DirPaths = Vec<(String, String)>;

/// Starts the thread that advances `engine`'s epoch every 100 ms, until the returned flag is set.
/// Wasmtime checks epochs only in guest code: host calls are bounded separately, by `State::within`.
fn spawn_ticker(engine: &Engine) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let (e, s) = (engine.clone(), stop.clone());
    std::thread::spawn(move || {
        while !s.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
            e.increment_epoch();
        }
    });
    stop
}

/// The run's stack limit, at most `MAX_STACK`. Compiled code runs on the calling thread's stack,
/// which must be `RUN_STACK`.
fn set_stack(config: &mut wasmtime::Config, bytes: usize) {
    let bytes = bytes.min(config::MAX_STACK);
    config.max_wasm_stack(bytes);
    // Nothing runs async (the feature is off), but Wasmtime still refuses a `max_wasm_stack` above
    // `async_stack_size`, 2 MB by default; nothing is reserved for it.
    config.async_stack_size(bytes.max(2 << 20));
}

/// Run `work` on a thread with `RUN_STACK` of native stack, whatever the caller's.
fn on_run_stack<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        let t = std::thread::Builder::new().stack_size(config::RUN_STACK);
        match t.spawn_scoped(s, work).expect("cannot start a thread").join() {
            Ok(v) => v,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

/// This kio's version, as `kio --version` prints it and a `--kio` pin names it (REL6).
pub const KIO_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The running kio's executable, opened once: on Linux `/proc/self/exe`, the file the process
/// runs even when its path was replaced since; elsewhere `std::env::current_exe`'s path, opened
/// at process start (`open_own_exe`). Either is then checked to be the file whose code is
/// running (`is_running_image`); one that is not (a loader running kio, a file renamed over the
/// path before the open) is an error, so a hash pin refuses. Bytes written over the running
/// file in place keep its identity: they are what gets hashed.
static OWN_EXE: std::sync::OnceLock<std::result::Result<std::fs::File, String>> = std::sync::OnceLock::new();

/// Open the running kio's executable now, for `kio_sha256` to hash later. Call first in `main`.
pub fn open_own_exe() {
    OWN_EXE.get_or_init(|| {
        let path = match cfg!(target_os = "linux") {
            true => PathBuf::from("/proc/self/exe"),
            false => std::env::current_exe().map_err(|e| e.to_string())?,
        };
        let f = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        match is_running_image(&f) {
            Ok(true) => Ok(f),
            Ok(false) => Err(format!("{} is not the file this process runs", path.display())),
            Err(e) => Err(format!(
                "{}: cannot tell whether it is the file this process runs: {e}",
                path.display()
            )),
        }
    });
}

/// Whether `f` is the file holding this function's code, as mapped (L1 of REL6's review): the
/// mapping's device and inode (macOS: `proc_pidinfo`'s region path info) against `f`'s.
#[cfg(target_os = "macos")]
fn is_running_image(f: &std::fs::File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    // `struct proc_regionwithpathinfo`: `proc_regioninfo` (96 bytes; `pri_address` and
    // `pri_size` its 11th and 12th u64), then `vnode_info_path`.
    #[repr(C)]
    struct RegionWithPath {
        info: [u64; 12],
        vip: libc::vnode_info_path,
    }
    const PROC_PIDREGIONPATHINFO: libc::c_int = 8;
    let addr = is_running_image as *const () as usize as u64;
    let mut r: RegionWithPath = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<RegionWithPath>() as libc::c_int;
    // SAFETY: `r` is a writable buffer of `size` bytes laid out as the kernel's struct.
    let n = unsafe {
        let p = &mut r as *mut RegionWithPath as *mut libc::c_void;
        libc::proc_pidinfo(libc::getpid(), PROC_PIDREGIONPATHINFO, addr, p, size)
    };
    if n != size || !(r.info[10]..r.info[10] + r.info[11]).contains(&addr) {
        return Err(io::Error::last_os_error());
    }
    let m = f.metadata()?;
    let st = &r.vip.vip_vi.vi_stat;
    Ok(m.dev() as u32 == st.vst_dev && m.ino() == st.vst_ino)
}

/// Linux: the `/proc/self/maps` line holding this function's code names `f`'s inode or the
/// path `/proc/self/exe` links to; not so when a loader (`ld.so kio ..`) runs kio. Either
/// suffices, since overlay filesystems may show another device or path in one of them.
#[cfg(target_os = "linux")]
fn is_running_image(f: &std::fs::File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let addr = is_running_image as *const () as usize;
    let maps = std::fs::read_to_string("/proc/self/maps")?;
    let exe = std::fs::read_link("/proc/self/exe")?;
    let ino = f.metadata()?.ino();
    for line in maps.lines() {
        // `start-end perms offset dev inode path`
        let mut parts = line.split_whitespace();
        let (Some(range), Some(inode)) = (parts.next(), parts.nth(3)) else {
            continue;
        };
        let Some((lo, hi)) = range.split_once('-') else {
            continue;
        };
        let (Ok(lo), Ok(hi)) = (usize::from_str_radix(lo, 16), usize::from_str_radix(hi, 16)) else {
            continue;
        };
        if (lo..hi).contains(&addr) {
            let path = parts.collect::<Vec<_>>().join(" ");
            return Ok(inode.parse() == Ok(ino) || Path::new(&path) == exe);
        }
    }
    Ok(false)
}

/// Elsewhere the mapping cannot be read: the file opened at start is taken as the one running.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn is_running_image(_: &std::fs::File) -> io::Result<bool> {
    Ok(true)
}

/// The sha256 of the running kio's executable in hex (REL6), read and hashed once a process.
static HASH: std::sync::OnceLock<std::result::Result<String, String>> = std::sync::OnceLock::new();

/// The hash if `kio_sha256` already took it, never taking it now: a run's start line reads this,
/// so hashing never eats into the run's `--timeout` (the CLI hashes before anything runs).
fn kio_sha256_taken() -> Option<&'static str> {
    HASH.get().and_then(|h| h.as_deref().ok())
}

pub fn kio_sha256() -> std::result::Result<&'static str, String> {
    let hash = HASH.get_or_init(|| {
        use sha2::{Digest, Sha256};
        open_own_exe();
        let mut f = OWN_EXE.get().unwrap().as_ref().map_err(String::clone)?;
        let mut sha = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => sha.update(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(sha.finalize().iter().map(|b| format!("{b:02x}")).collect())
    });
    hash.as_deref().map_err(String::clone)
}

/// Where a run's grants came from (REL6), for the audit start line and `--json`'s `used`: the
/// sha256 of the grants file's bytes (`None`: no file), and each flag given on the command line
/// beside it, as `--flag value`, in order.
#[derive(Clone, Debug, Default)]
pub struct Given {
    pub grants_sha256: Option<String>,
    pub cli_grants: Vec<String>,
    /// Each grant name the command line gave over the grants file's (H104).
    pub overrode: Vec<String>,
}

impl Given {
    /// The start line's last keys: `"kio"`, `"kio_sha256"`, `"grants_sha256"`, `"cli_grants"`,
    /// and `"overrode"` when the command line replaced a grant of the file.
    fn fields(&self) -> String {
        let cli: Vec<String> = self.cli_grants.iter().map(|f| json(f)).collect();
        let over: Vec<String> = self.overrode.iter().map(|f| json(f)).collect();
        format!(
            r#""kio":"{KIO_VERSION}","kio_sha256":{},"grants_sha256":{},"cli_grants":[{}]{}"#,
            kio_sha256_taken().map_or("null".into(), json),
            self.grants_sha256.as_deref().map_or("null".into(), json),
            cli.join(","),
            match over.is_empty() {
                true => String::new(),
                false => format!(r#","overrode":[{}]"#, over.join(",")),
            }
        )
    }
}

/// SHA-256 of the program as 64 hex digits; lengths keep file boundaries in the hash.
pub fn program_hash(files: &[(String, String)]) -> String {
    use sha2::{Digest, Sha256};
    let mut sha = Sha256::new();
    for text in files.iter().flat_map(|(name, source)| [name, source]) {
        sha.update((text.len() as u64).to_le_bytes());
        sha.update(text);
    }
    sha.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A store holding `limits`' fuel, memory, call and I/O quotas and its deadline, counted from now.
fn new_store(engine: &Engine, limits: &Limits) -> Result<Store<State>> {
    let mut store = Store::new(engine, State::limited(limits));
    store.limiter(|s| s);
    store.set_fuel(limits.fuel)?;
    store.set_epoch_deadline(limits.timeout_secs.saturating_mul(10));
    store.epoch_deadline_trap();
    Ok(store)
}

/// The message for a Wasm trap that is one of `l`'s limits.
fn limit_trap(e: &wasmtime::Error, l: &Limits) -> Option<String> {
    Some(match e.downcast_ref::<wasmtime::Trap>()? {
        wasmtime::Trap::OutOfFuel => format!("out of fuel (limit {}; raise it with --fuel)", l.fuel),
        wasmtime::Trap::Interrupt => format!("timed out after {} s (raise it with --timeout)", l.timeout_secs),
        wasmtime::Trap::StackOverflow => {
            format!("stack overflow (limit {} KB; raise it with --stack)", l.stack >> 10)
        }
        _ => return None,
    })
}

/// The message for a run in `s` that hit one of `l`'s limits, or `None` for any other error.
fn limit_message(s: &State, l: &Limits, e: &wasmtime::Error) -> Option<String> {
    state_limit(s, l).or_else(|| limit_trap(e, l))
}

/// The message for a limit `s` recorded: memory, a quota, the report check or the deadline.
fn state_limit(s: &State, l: &Limits) -> Option<String> {
    // A refused memory grow makes the runtime's allocator trap, so the trap itself is generic.
    if s.out_of_memory {
        return Some(format!(
            "out of memory (limit {} MB; raise it with --memory)",
            l.memory >> 20
        ));
    }
    if s.unexpected || s.read_only_write || s.record_failed {
        return Some(s.audit_msg.clone());
    }
    if s.too_many_calls {
        return Some(format!(
            "too many host calls (limit {}; raise it with --calls)",
            l.calls
        ));
    }
    if s.too_much_io {
        return Some(format!("too much I/O (limit {} MB; raise it with --io)", l.io >> 20));
    }
    if s.timed_out {
        return Some(format!(
            "timed out after {} s (raise it with --timeout)",
            l.timeout_secs
        ));
    }
    None
}

/// Named `Kv` stores. A store outlives runs, so each run gets a handle to the same one.
pub type KvGrants = Vec<(String, Arc<kv::Store>)>;

impl Handles {
    /// `(name, kind, rep)` of each handle.
    fn each(&self) -> Vec<(String, &'static str, u32)> {
        let mut out = Vec::new();
        out.extend(self.incomings.iter().map(|(n, r)| (n.clone(), "Incoming", r.rep())));
        out.extend(self.outgoings.iter().map(|(n, r)| (n.clone(), "Outgoing", r.rep())));
        out.extend(self.messages.iter().map(|(n, r)| (n.clone(), "WsMessage", r.rep())));
        out.extend(self.senders.iter().map(|(n, r)| (n.clone(), "WsSend", r.rep())));
        out
    }
}

/// A grant in the store's table: the `main` parameter it is for, its kind (`Dir`), its handle,
/// and for the audit header what it reaches (a `Dir`'s path comes from `DirPaths`).
struct Bound {
    name: String,
    kind: &'static str,
    rep: u32,
    target: Option<String>,
}

/// `(name, kind)` of each grant, for `grants::bind`.
fn named(bound: &[Bound]) -> Vec<(String, &'static str)> {
    bound.iter().map(|b| (b.name.clone(), b.kind)).collect()
}

/// Put one run's grants in `store`'s table (`handles` are there already) and record which grant
/// each handle is, for the report check and the log. In the order the audit header lists them.
/// `req` is the request number under `--listen` (`None` for a one-shot run): a seeded `Rng`'s
/// stream and a `Log` line's prefix come from it.
fn push_grants(
    s: &mut State,
    dirs: Vec<(String, RealDir)>,
    https: Vec<(String, Origin)>,
    handles: Handles,
    kvs: KvGrants,
    sources: Sources,
    req: Option<u64>,
) -> Result<Vec<Bound>> {
    let mut bound = Vec::new();
    let mut add = |name: String, kind, rep, target| {
        bound.push(Bound {
            name,
            kind,
            rep,
            target,
        })
    };
    for (name, dir) in dirs {
        let ro = sources.read_only_dirs.contains(&name);
        add(name, "Dir", s.table.push(Granted(dir, ro))?.rep(), None);
    }
    for (name, origin) in https {
        let target = Some(origin.target());
        add(name, "Http", s.table.push(origin.for_run())?.rep(), target);
    }
    for (name, kind, rep) in handles.each() {
        add(name, kind, rep, None);
    }
    for (name, store) in kvs {
        let target = Some(store.label());
        add(name, "Kv", s.table.push(store)?.rep(), target);
    }
    for (name, spec) in sources.rngs {
        let rng = Randomness::new(spec, req.unwrap_or(0));
        add(name, "Rng", s.table.push(rng)?.rep(), Some(spec.label()));
    }
    for (name, spec) in sources.clocks {
        add(name, "Clock", s.table.push(spec)?.rep(), Some(spec.label()));
    }
    for (name, sink) in sources.logs {
        let target = Some(sink.label.clone());
        let handle = LogHandle { sink, req, written: 0 };
        add(name, "Log", s.table.push(handle)?.rep(), target);
    }
    for (name, db) in sources.dbs {
        let target = Some(db.label());
        add(name, "Db", s.table.push(db)?.rep(), target);
    }
    for (name, key) in sources.hmacs {
        let target = Some(key.label());
        add(name, "Hmac", s.table.push(key)?.rep(), target);
    }
    for (name, value) in sources.secrets {
        let target = Some(value.label());
        add(name, "Secret", s.table.push(value)?.rep(), target);
    }
    for (name, value) in sources.values {
        let target = Some(value.label());
        add(name, "Value", s.table.push(value)?.rep(), target);
    }
    for b in &bound {
        s.handles.insert(b.rep, (b.name.clone(), b.kind));
    }
    Ok(bound)
}

/// `init`'s part of an audit log (H58): the start line's `init` field, and `init`'s own lines
/// (`"req":0`), which follow the start line.
pub(crate) struct InitAudit {
    pub(crate) field: String,
    pub(crate) lines: Vec<u8>,
}

/// The most bytes `init`'s value takes encoded (`lang::prop::encode`): a `Kv` value's cap.
pub const INIT_VALUE_MAX: usize = lang::init::MAX_BYTES;

/// `init` (L36) failed: returned `Err`, stopped at a runtime error or a limit, or gave a value
/// over `INIT_VALUE_MAX`. `main` does not run and a server does not start.
#[derive(Debug)]
pub struct InitFailed(pub String);

impl std::fmt::Display for InitFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "init: {}", self.0)
    }
}

impl std::error::Error for InitFailed {}

/// A limit's message for `init`, whose limits are fixed: "raise it with --fuel" becomes what
/// they are.
pub(crate) fn init_limit(msg: &str) -> String {
    let Some(i) = msg.find("raise it with --") else {
        return msg.to_string();
    };
    let end = msg[i..].find(')').map_or(msg.len(), |j| i + j);
    format!(
        "{}init runs under kio run's default limits, which no flag raises{}",
        &msg[..i],
        &msg[end..]
    )
}

/// An audit log kept in memory: `init`'s lines until the start line is written.
#[derive(Clone, Default)]
pub(crate) struct Buffer(pub(crate) Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `value`, `init`'s, encoded for `main`'s entry (`lang::prop::encode`): at most
/// `INIT_VALUE_MAX` bytes.
pub(crate) fn encoded_value(value: &lang::Value) -> std::result::Result<String, String> {
    // Checked with a stack of its own: encoding recurses on the host's.
    if lang::init::too_deep(value) {
        return Err(too_deep());
    }
    let encoded = lang::prop::encode(std::slice::from_ref(value));
    if encoded.len() > INIT_VALUE_MAX {
        return Err(too_large(Some(encoded.len())));
    }
    Ok(encoded)
}

/// `init`'s value over `INIT_VALUE_MAX` encoded: `n` bytes, or more than the cap when it was not
/// read to the end.
pub(crate) fn too_large(n: Option<usize>) -> String {
    let size = n.map_or(format!("over {INIT_VALUE_MAX}"), |n| n.to_string());
    format!(
        "its value is {size} bytes encoded; at most {INIT_VALUE_MAX} (1 MB)\n  hint: keep large data in a file or a store, and read what a request needs"
    )
}

/// `init`'s value nesting past `lang::init::MAX_DEPTH`.
pub(crate) fn too_deep() -> String {
    format!(
        "its value nests more than {} deep\n  hint: each struct, enum, Option, Result, List and map is a level; keep a deep structure flat (a List with indexes)",
        lang::init::MAX_DEPTH
    )
}

/// Ends `init`'s run in `s`, started at `start`, that used `fuel` and gave `value` (encoded) with
/// `outcome`: its trailer, with the value's size and SHA-256, and its part of the audit log, the
/// lines `s` wrote to `lines` (H58).
pub(crate) fn init_trailer(
    s: &mut State,
    fuel: u64,
    start: std::time::Instant,
    value: std::result::Result<&String, &String>,
    outcome: &str,
    lines: &Buffer,
) -> Result<InitAudit> {
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    let (bytes, sha) = match value {
        Ok(t) => (
            t.len().to_string(),
            format!("\"{}\"", lang::digest::to_hex(&lang::digest::sha256(t.as_bytes()))),
        ),
        Err(_) => ("null".into(), "null".into()),
    };
    end_audit_with(
        s,
        fuel,
        outcome,
        &format!(r#","value_bytes":{bytes},"value_sha256":{sha}"#),
    )?;
    let field = format!(r#"{{"value_bytes":{bytes},"value_sha256":{sha},"ms":{ms:.1},"fuel":{fuel}}}"#);
    let lines = std::mem::take(&mut *lines.0.lock().unwrap_or_else(PoisonError::into_inner));
    Ok(InitAudit { field, lines })
}

/// Write the audit header (H8) for a run of `files` with `bound` grants to `out`, then `init`'s
/// lines if it ran, and arm the per-call log.
#[allow(clippy::too_many_arguments)]
fn start_audit(
    s: &mut State,
    out: Box<dyn Write + Send>,
    dir_paths: &DirPaths,
    l: &Limits,
    files: &[(String, String)],
    deps: &[Dep],
    bound: &[Bound],
    init: Option<&InitAudit>,
) -> Result<()> {
    let grants: Vec<_> = (bound.iter())
        .filter(|b| b.name != lang::prop::CASE_INPUT)
        .map(|b| {
            let target = match b.kind {
                "Dir" => {
                    let ro = s.table.get(&Resource::<Granted>::new_borrow(b.rep)).is_ok_and(|g| g.1);
                    let path = dir_paths.iter().find(|(n, _)| *n == b.name);
                    path.map(|(_, p)| if ro { format!("{p}:ro") } else { p.clone() })
                }
                _ => b.target.clone(),
            };
            (b.name.clone(), b.kind, target)
        })
        .collect();
    let out: SharedLog = Arc::new(Mutex::new(out));
    let mut header = audit_header(files, deps, l, &grants, init, s.contracts, &s.given);
    if let Some(tool) = &s.tool {
        header.insert_str(header.len() - 1, &format!(r#","tool":{}"#, json(tool)));
    }
    write_line(&out, &header)?;
    write_init_lines(&out, init)?;
    s.audit = Some(Audit {
        out,
        seq: 0,
        tag: String::new(),
    });
    Ok(())
}

/// The audit header: the program's hash, its dependencies, each `(name, kind, target)` grant,
/// the limits, and what fuel is counted under (H40).
pub(crate) fn audit_header(
    files: &[(String, String)],
    deps: &[Dep],
    l: &Limits,
    grants: &[(String, &str, Option<String>)],
    init: Option<&InitAudit>,
    contracts: bool,
    given: &Given,
) -> String {
    let grant_json: Vec<String> = grants
        .iter()
        .map(|(name, kind, target)| {
            let t = target.as_ref().map_or("null".into(), |t| json(t));
            format!(r#"{{"name":{},"kind":"{kind}","target":{t}}}"#, json(name))
        })
        .collect();
    let dep_json: Vec<String> = (deps.iter())
        .map(|d| {
            format!(
                r#"{{"name":{},"path":{},"sha256":"{}"}}"#,
                json(&d.name),
                json(&d.path),
                d.sha256
            )
        })
        .collect();
    let init_field = init.map_or(String::new(), |i| format!(r#","init":{}"#, i.field));
    let contracts = if contracts { "on" } else { "off" };
    format!(
        r#"{{"event":"start","program_hash":"{}","deps":[{}],"grants":[{}],"limits":{{"fuel":{},"timeout_secs":{},"stack":{},"memory":{},"calls":{},"io":{},"body":{},"spool":{},"spool_out":{}}},"fuel_model":{FUEL_MODEL},"wasmtime":{},"engine":"{}","contracts":"{contracts}"{init_field},{}}}"#,
        program_hash(files),
        dep_json.join(","),
        grant_json.join(","),
        l.fuel,
        l.timeout_secs,
        l.stack,
        l.memory,
        l.calls,
        l.io,
        l.body,
        l.spool,
        l.spool,
        json(WASMTIME_VERSION),
        engine_hash(),
        given.fields(),
    )
}

/// Write `init`'s lines (`InitAudit`) to `out`, after the start line.
fn write_init_lines(out: &SharedLog, init: Option<&InitAudit>) -> io::Result<()> {
    let Some(i) = init else { return Ok(()) };
    let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
    out.write_all(&i.lines)?;
    out.flush()
}

/// Write the audit trailer, even when the run stopped. `outcome` is `ok`, `failed` or `error`.
/// Once a response was sent, `after_send` counts the calls made after it: the last that many
/// `seq` numbers (H18).
fn end_audit(d: &mut State, fuel_used: u64, outcome: &str) -> Result<()> {
    end_audit_with(d, fuel_used, outcome, "")
}

/// `end_audit`, with `extra` (`,"key":value..`) added to the trailer.
fn end_audit_with(d: &mut State, fuel_used: u64, outcome: &str, extra: &str) -> Result<()> {
    let Some(a) = d.audit.as_mut() else { return Ok(()) };
    // H75 review L2: a response begun and not ended goes out at a successful return
    // (`finish_response`), as `end` would have sent it: its total, and no call after the send.
    let begun = d.outbox.as_ref().and_then(|o| {
        let o = o.lock().unwrap_or_else(PoisonError::into_inner);
        o.pending
            .as_ref()
            .filter(|_| outcome == "ok" && o.deliver.is_some())
            .map(Pending::audit)
    });
    let after = match (begun, d.sent_at) {
        (Some(sent), _) => format!(r#","after_send":0{sent}"#),
        (None, Some(n)) => format!(r#","after_send":{}"#, d.calls - n),
        (None, None) => String::new(),
    };
    let line = format!(
        r#"{{"event":"end","outcome":"{outcome}","calls":{},"io":{},"peak_memory":{},"fuel_used":{fuel_used}{after}{extra}}}"#,
        d.calls, d.io, d.peak_memory
    );
    a.line(&line)?;
    Ok(())
}

/// The longest `path` an `end` line carries, in bytes (H70).
const END_PATH_MAX: usize = 256;

/// A request's fields for its `end` line (H70): `,"method":..,"path":..`, the path being the
/// target without its query or fragment (a query may carry a token), as received, cut to
/// `END_PATH_MAX` bytes with `,"truncated":true`.
fn end_fields(method: &str, target: &str) -> String {
    let path = target.split(['?', '#']).next().unwrap_or("");
    let mut cut = path.len().min(END_PATH_MAX);
    while !path.is_char_boundary(cut) {
        cut -= 1;
    }
    let truncated = if cut < path.len() { r#","truncated":true"# } else { "" };
    format!(r#","method":{},"path":{}{truncated}"#, json(method), json(&path[..cut]))
}

/// A lone root file, for callers with one source.
fn single(source: &str) -> (String, String) {
    ("main".into(), source.into())
}

impl Response {
    fn internal_error() -> Self {
        Response {
            status: 500,
            headers: vec![],
            body: vec![],
            spool: None,
            head_len: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// H70: the query and fragment are left out; a long path is cut at a character boundary.
    #[test]
    fn end_fields_leave_out_the_query() {
        assert_eq!(
            end_fields("GET", "/a%20b?token=x#f"),
            r#","method":"GET","path":"/a%20b""#
        );
        assert_eq!(end_fields("POST", "/#x?y"), r#","method":"POST","path":"/""#);
        let long = format!("/{}", "\u{e9}".repeat(200));
        let f = end_fields("GET", &long);
        assert!(f.ends_with(r#"","truncated":true"#), "{f}");
        assert_eq!(f.len(), r#","method":"GET","path":"","truncated":true"#.len() + 255);
        let exact = format!("/{}", "a".repeat(255));
        assert_eq!(
            end_fields("GET", &exact),
            format!(r#","method":"GET","path":"{exact}""#)
        );
    }

    /// Every name `temp_name` gives is one `list` hides and `check_path` refuses (H65).
    #[test]
    fn temp_names_are_hidden_names() {
        for _ in 0..1000 {
            let t = temp_name();
            assert!(is_temp_name(&t), "{t}");
            assert!(matches!(check_path(&format!("a/{t}")), Err(IoErr::InvalidPath)));
        }
        assert!(check_path("a/.kio-x.tmp").is_ok());
    }

    /// Every code point in an audit string parses back to itself, and none `escape_line`
    /// escapes (C0, DEL, C1, U+2028-202E, U+2066-2069) is written raw (H54).
    #[test]
    fn audit_strings_hold_no_control_or_bidi_character_raw() {
        let named = [
            0x00, 0x1b, 0x1f, 0x7f, 0x80, 0x9b, 0x9f, 0x2028, 0x2029, 0x202a, 0x202e, 0x2066, 0x2069,
        ];
        for n in named {
            assert!(hidden(char::from_u32(n).unwrap()), "U+{n:04X}");
        }
        for c in (0..=0x10ffff).filter_map(char::from_u32) {
            let s = format!("a{c}b");
            let line = json(&s);
            assert_eq!(serde_json::from_str::<String>(&line).unwrap(), s, "U+{:04X}", c as u32);
            assert_eq!(line.contains(c), !hidden(c), "U+{:04X}: {line}", c as u32);
            assert!(!line.chars().any(hidden), "U+{:04X}: {line}", c as u32);
        }
        assert_eq!(json("\u{7f}\u{9b}\u{202e}\u{2066}"), "\"\\u007f\\u009b\\u202e\\u2066\"");
    }

    /// A run with `BATCH_MAX` workers alive waits for one of them to end before it starts
    /// another, and stops as a timeout if none ends before its deadline.
    #[test]
    fn a_run_past_its_worker_cap_waits() {
        let limits = Limits {
            timeout_secs: 1,
            ..Limits::default()
        };
        let mut s = State::limited(&limits);
        *s.workers.live.lock().unwrap() = BATCH_MAX;
        let held = RunSlot(s.workers.clone());
        let freed = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        let start = Instant::now();
        let one = |s: &mut State| s.within_all(vec![Box::new(|| 7)], HOST_POOL.take(1).unwrap());
        assert_eq!(one(&mut s).unwrap(), [7]);
        assert!(start.elapsed() >= Duration::from_millis(150), "{:?}", start.elapsed());
        freed.join().unwrap();
        // The worker that answered 7 gives its place back just after sending the answer: wait
        // for it (the count falls back to `held`'s BATCH_MAX - 1), or it would free a place
        // under the cap set below.
        while *s.workers.live.lock().unwrap() >= BATCH_MAX {
            assert!(start.elapsed() < Duration::from_secs(10), "the worker never ended");
            std::thread::sleep(Duration::from_millis(1));
        }
        *s.workers.live.lock().unwrap() = BATCH_MAX;
        assert!(one(&mut s).is_err());
        assert!(s.timed_out);
        assert!(start.elapsed() >= Duration::from_millis(900));
    }

    /// RFC 4231's seven HMAC-SHA-256 test cases (case 5 truncated to 128 bits).
    #[test]
    fn hmac_sha256_matches_rfc_4231() {
        let key4: Vec<u8> = (1..=25).collect();
        let long = b"This is a test using a larger than block-size key and a larger than block-size data. The key needs to be hashed before being used by the HMAC algorithm.";
        let cases: [(&[u8], &[u8], &str); 7] = [
            (
                &[0x0b; 20],
                b"Hi There",
                "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
            ),
            (
                b"Jefe",
                b"what do ya want for nothing?",
                "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            ),
            (
                &[0xaa; 20],
                &[0xdd; 50],
                "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
            ),
            (
                &key4,
                &[0xcd; 50],
                "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b",
            ),
            (&[0x0c; 20], b"Test With Truncation", "a3b6167473100ee06e0c796c2955552b"),
            (
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First",
                "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
            ),
            (
                &[0xaa; 131],
                long,
                "9b09ffa71b942fcb27635fbcd5b0e944bfdc63644f0713938a7f51535c3a35e2",
            ),
        ];
        for (i, (key, msg, want)) in cases.iter().enumerate() {
            let got = lang::digest::to_hex(&hmac_sha256(key, msg));
            assert!(got.starts_with(want), "case {}: {got}", i + 1);
        }
    }

    #[test]
    fn an_hmac_key_never_shows() {
        let k = HmacKey::new("whsec_never_shown", true).unwrap();
        assert_eq!(format!("{k:?}"), "HmacKey { key: <redacted>, verify_only: true }");
        assert!(HmacKey::new(String::new(), false).is_err());
        assert!(HmacKey::new("k".repeat(HEADER_MAX + 1), false).is_err());
        assert!(HmacKey::new("k".repeat(HEADER_MAX), false).is_ok());
    }

    /// H38 review: `denied` only for `Pinned`'s own payload; connect(2)'s EACCES is `unreachable`.
    #[test]
    fn connect_errors_map_by_payload_not_kind() {
        use kio::caps::net::HttpErr;
        let io = |e: io::Error| connect_error(ureq::Error::Io(e));
        let pinned = io::Error::new(io::ErrorKind::PermissionDenied, NoPublicAddress);
        assert!(matches!(io(pinned), HttpErr::Denied));
        let eacces = io::Error::new(io::ErrorKind::PermissionDenied, "connect: permission denied");
        assert!(matches!(io(eacces), HttpErr::Unreachable));
        assert!(matches!(io(io::Error::from(io::ErrorKind::TimedOut)), HttpErr::Timeout));
        assert!(matches!(
            io(io::Error::from(io::ErrorKind::ConnectionRefused)),
            HttpErr::Unreachable
        ));
        assert!(matches!(connect_error(ureq::Error::HostNotFound), HttpErr::Unreachable));
    }

    #[test]
    fn a_secret_value_never_shows() {
        let v = SecretValue::new("tok_never_shown".into()).unwrap();
        assert_eq!(format!("{v:?}"), "SecretValue(<redacted>)");
        assert!(SecretValue::new(String::new()).is_err());
        assert!(SecretValue::new("v".repeat(HEADER_MAX + 1)).is_err());
        assert!(SecretValue::new("v".repeat(HEADER_MAX)).is_ok());
    }

    /// H107: one address of every range that is not public, real public addresses, and the
    /// IPv4 inside `::ffff:`, `::` and `64:ff9b::` judged; 6to4 and Teredo are refused whole.
    #[test]
    fn special_purpose_addresses_are_not_public() {
        let public = |s: &str| is_public(s.parse().unwrap());
        for a in [
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "192.0.0.8",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.7",
            "203.0.113.9",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!public(a), "{a}");
        }
        for a in [
            "::",
            "::1",
            "::10.0.0.1",
            "::ffff:127.0.0.1",
            "64:ff9b::192.168.0.1",
            "64:ff9b:1::808:808",
            "100::1",
            "2001:2::1",
            "2001:10::1",
            "2001:1f::1",
            "2001:20::1",
            "2001:2f::1",
            "2001:db8::1",
            "fc00::1",
            "fd00::1",
            "fe80::1",
            "fec0::1",
            "feff::1",
            "ff02::1",
            "2002:808:808::1",                      // 6to4 of 8.8.8.8
            "2001:0:4136:e378:8000:63bf:f7f7:f7f7", // Teredo, client 8.8.8.8
            "3fff::1",
            "3fff:fff::1",
            "5f00::1",
            "100:0:0:1::1",
            "1::1",
            "400::1",
            "fe00::1",
            "::ffff:0:a00:1", // IPv4-translated, 10.0.0.1
            "64:ff9b:2::1",
        ] {
            assert!(!public(a), "{a}");
        }
        for a in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.215.14",
            "192.0.3.1",
            "198.20.0.1",
            "223.255.255.255",
            "::8.8.8.8",
            "::ffff:8.8.8.8",
            "64:ff9b::8.8.8.8",
            "2001:30::1",
            "2001:4860:4860::8888",
            "2003::1",
            "2606:4700:4700::1111",
            "2a00:1450:4001::1",
        ] {
            assert!(public(a), "{a}");
        }
    }

    /// H107 review: every range has a length the shift can take and a prefix masked to it.
    #[test]
    fn address_tables_are_masked() {
        for (p, len) in V4_NOT_PUBLIC {
            assert!(
                (1..=32).contains(&len) && p.to_bits().checked_shl(len).unwrap_or(0) == 0,
                "{p}/{len}"
            );
        }
        for (p, len) in V6_NOT_PUBLIC {
            assert!(
                (1..=128).contains(&len) && p.to_bits().checked_shl(len).unwrap_or(0) == 0,
                "{p}/{len}"
            );
        }
    }
}
