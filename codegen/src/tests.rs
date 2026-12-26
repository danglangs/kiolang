use super::*;

fn module(src: &str) -> Module {
    let caps = lang::CapTable::v0();
    let p = lang::check(src, &caps).unwrap();
    lang::lower::lower(&p, &caps)
}

#[test]
fn the_component_validates() {
    // `x + 2` would need no check (`x` is 40: P29); this one may overflow.
    let wasm = compile(&module("fn main() -> Int { let x = 40; x + 9223372036854775800 }")).unwrap();
    wasmparser::Validator::new().validate_all(&wasm.component).unwrap();
    assert_eq!(
        wasm.sites,
        [Site {
            span: Span {
                start: 31,
                end: 54,
                file: 0
            },
            template: "Int overflow"
        }]
    );
}

/// `-literal` and `literal op literal` are folded (C8c3): no check is left to fail. One that
/// would overflow or divide by 0 keeps its check, which reports it at run time.
#[test]
fn literals_are_folded_unless_they_fail() {
    let sites = |src: &str| compile(&module(src)).unwrap().sites;
    assert_eq!(sites("fn main() -> Int { -1 + 2 * -3 / 2 % 4 - (7 - 9) }"), []);
    let templates = |src: &str| sites(src).iter().map(|s| s.template).collect::<Vec<_>>();
    assert_eq!(templates("fn main() -> Int { 9223372036854775807 + 1 }"), [OVERFLOW]);
    assert_eq!(templates("fn main() -> Int { 1 / (2 - 2) }"), [DIV_ZERO, OVERFLOW]);
    assert_eq!(
        templates("fn main() -> Int { -9223372036854775807 - 2 * 1 }"),
        [OVERFLOW]
    );
}

/// A small function is inlined at each direct call (C8c3), and its error sites keep its own
/// span and message: here `b[i]`'s, once in `byte` itself and once per inlined call. A
/// function calling only itself is inlined into itself once; mutually recursive functions,
/// one with a loop and one creating a closure are called.
#[test]
fn an_inlined_callee_keeps_its_error_sites() {
    let src = r#"fn byte(b: Bytes, i: Int) -> Int { b[i] }
fn rec(n: Int) -> Int { if n == 0 { 0 } else { rec(n - 1) } }
fn ping(n: Int) -> Int { if n == 0 { 0 } else { pong(n - 1) } }
fn pong(n: Int) -> Int { ping(n) }
fn looped(n: Int) -> Int { let mut s = 0; while s < n { s += 1; } s }
fn closure(n: Int) -> Int { let f = |x: Int| x + n; f(1) }
fn main() -> Int {
    let b = "ab".to_bytes();
    byte(b, 0) + byte(b, 5) + rec(1) + ping(1) + looped(1) + closure(1)
}"#;
    let m = module(src);
    let name = |n: &str| m.funcs.iter().position(|f| f.name == n).unwrap();
    let inlined = inline::inlined(&m);
    let how = |n: &str| inlined[name(n)];
    assert!(matches!(how("byte"), inline::Inline::Yes(_)));
    assert!(matches!(how("rec"), inline::Inline::IntoItself(_)));
    for n in ["ping", "pong", "looped", "closure", "main"] {
        assert_eq!(how(n), inline::Inline::No, "{n}");
    }
    let wasm = compile(&m).unwrap();
    wasmparser::Validator::new().validate_all(&wasm.component).unwrap();
    let at = src.find("b[i]").unwrap();
    let index = Site {
        span: Span {
            start: at,
            end: at + 4,
            file: 0,
        },
        template: OUT_OF_BOUNDS,
    };
    assert_eq!(wasm.sites.iter().filter(|s| **s == index).count(), 3);

    // A function with very many calls inlines the first `BUDGET` nodes' worth, then calls.
    let calls = "s += byte(b, 0); ".repeat(1000);
    let src = format!(
        "{}\nfn main() -> Int {{ let b = \"a\".to_bytes(); let mut s = 0; {calls}s }}",
        &src[..src.find('\n').unwrap()]
    );
    let m = module(&src);
    let inline::Inline::Yes(size) = inline::inlined(&m)[0] else {
        panic!("byte is inlined")
    };
    let wasm = compile(&m).unwrap();
    let index = |s: &&Site| s.template == OUT_OF_BOUNDS;
    assert_eq!(wasm.sites.iter().filter(index).count(), 1 + inline::BUDGET / size);
}

/// C19: a closure literal or named function passed to a built-in is inlined into its loop (its
/// function keeps its own copy of each site); a closure in a local is called through its value.
#[test]
fn closure_arguments_are_inlined() {
    let src = r#"fn at(b: Bytes, i: Int) -> Int { b[i] }
fn main() -> Int {
    let b = "ab".to_bytes();
    let xs = [0, 1];
    let f = |i: Int| b[i + 0];
    xs.map(|i| b[i * 1]).len() + xs.filter(|i| at(b, i) > 0).len() + xs.map(f).len()
}"#;
    let wasm = compile(&module(src)).unwrap();
    wasmparser::Validator::new().validate_all(&wasm.component).unwrap();
    let count = |needle: &str| {
        let at = src.find(needle).unwrap();
        let span = Span {
            start: at,
            end: at + needle.len(),
            file: 0,
        };
        wasm.sites
            .iter()
            .filter(|s| s.span == span && s.template == OUT_OF_BOUNDS)
            .count()
    };
    assert_eq!(count("b[i * 1]"), 2);
    assert_eq!(count("b[i]"), 3);
    assert_eq!(count("b[i + 0]"), 1);
}

/// Every caps.wit method, called from a program: the runtime has a wrapper for each
/// (runtime/src/caps.rs), and the component validates, so each wrapper's signature is the one
/// codegen calls. The grant kinds `rt_grant` numbers are the `CapTable`'s order.
#[test]
fn every_capability_method_compiles() {
    let caps = lang::CapTable::v0();
    let names: Vec<&str> = caps.caps.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Dir",
            "Http",
            "Incoming",
            "Outgoing",
            "Kv",
            "WsMessage",
            "WsSend",
            "Rng",
            "Clock",
            "Log",
            "Db",
            "Hmac",
            "Secret",
            "Value"
        ],
        "runtime/src/entry.rs `run` numbers caps.wit's `grant` cases in this order"
    );
    let mut calls = 0;
    let mut body = String::new();
    for c in &caps.caps {
        for (method, params, _) in &c.methods {
            // A built-in struct's field type as written (`List<Str>`), as a literal.
            fn field(t: &lang::ast::Type) -> String {
                let lang::ast::TypeKind::Named(name, args) = &t.kind else {
                    panic!("a field of type {t:?}")
                };
                match name.as_str() {
                    "Str" => "\"a\"".into(),
                    "Bytes" => "\"a\".to_bytes()".into(),
                    "Int" => "1".into(),
                    "List" => format!("[{}]", field(&args[0])),
                    n => panic!("a field of type {n}"),
                }
            }
            fn arg(caps: &lang::CapTable, t: &lang::check::Ty) -> String {
                match t {
                    lang::check::Ty::Str => "\"a\"".into(),
                    lang::check::Ty::Bytes => "\"a\".to_bytes()".into(),
                    lang::check::Ty::Int => "1".into(),
                    lang::check::Ty::List(t) => format!("[{}]", arg(caps, t)),
                    lang::check::Ty::Option(t) => format!("Some({})", arg(caps, t)),
                    lang::check::Ty::Struct(name, _) => {
                        let s = caps
                            .structs
                            .iter()
                            .find(|s| s.name == *name)
                            .expect("a built-in struct");
                        let fields: Vec<String> = s
                            .fields
                            .iter()
                            .map(|f| format!("{}: {}", f.name, field(&f.ty)))
                            .collect();
                        format!("{name} {{ {} }}", fields.join(", "))
                    }
                    lang::check::Ty::Enum(n, _) if n == "SqlValue" => "SqlValue::Int(1)".into(),
                    t => panic!("a test argument of type {t:?}"),
                }
            }
            let args: Vec<String> = params.iter().map(|t| arg(&caps, t)).collect();
            body += &format!(
                "    let r{calls} = {}.{method}({});\n",
                c.name.to_lowercase(),
                args.join(", ")
            );
            calls += 1;
        }
    }
    let params: Vec<String> = names.iter().map(|n| format!("{}: {n}", n.to_lowercase())).collect();
    let src = format!("fn main({}) {{\n{body}}}", params.join(", "));
    let wasm = compile(&module(&src)).unwrap();
    wasmparser::Validator::new().validate_all(&wasm.component).unwrap();
    assert_eq!(calls, 55);
}

#[test]
fn a_site_formats_its_template() {
    let span = Span {
        start: 0,
        end: 1,
        file: 0,
    };
    let s = Site {
        span,
        template: "index {a} out of bounds for length {b}",
    };
    let none = [String::new(), String::new()];
    assert_eq!(s.message(-1, 3, 0, &none), "index -1 out of bounds for length 3");
    // One pass: a text's own `{a}` or `{s1}` is not filled in.
    let s = Site {
        span,
        template: "left `{s0}`, right `{s1}` {c} {x}",
    };
    let texts = ["{s1}".to_string(), "{a}".to_string()];
    assert_eq!(s.message(1, 2, 3, &texts), "left `{s1}`, right `{a}` 3 {x}");
}

#[test]
fn the_runtime_exports_every_operation() {
    let rt = Runtime::scan(RUNTIME).unwrap();
    let ops = [
        "rt_list_new",
        "rt_map_new",
        "rt_eq",
        "rt_concat",
        "rt_str_eq",
        "rt_str_cmp",
        "rt_int_to_str",
        "rt_str_len",
        "rt_str_to_bytes",
        "rt_str_to_bytes_owned",
        "rt_str_split",
        "rt_str_lines",
        "rt_str_chars",
        "rt_str_char",
        "rt_str_ascii",
        "rt_str_trim",
        "rt_str_contains",
        "rt_str_starts_with",
        "rt_str_parse_int",
        "rt_bytes_len",
        "rt_bytes_to_str",
        "rt_bytes_to_str_owned",
        "rt_bytes_get",
        "rt_list_len",
        "rt_list_get",
        "rt_map_len",
        "rt_map_keys",
        "rt_map_get",
        "rt_option_unwrap_or",
        "rt_option_is_some",
        "rt_option_is_none",
        "rt_result_unwrap_or",
        "rt_result_is_ok",
        "rt_result_is_err",
        "rt_list_set",
        "rt_list_push",
        "rt_list_extend",
        "rt_bytes_push",
        "rt_map_insert",
        "rt_map_remove",
        "rt_live",
        "rt_json_parse",
        "rt_json_encode",
        "rt_json_get",
        "rt_json_at",
        "rt_json_as_str",
        "rt_json_as_int",
        "rt_json_as_float",
        "rt_json_as_bool",
        "rt_json_as_list",
        "rt_json_as_map",
        "rt_scratch",
        "rt_map_get_u",
        "rt_list_pop_u",
        "rt_str_parse_int_u",
        "rt_str_parse_float_u",
        "rt_str_strip_prefix_u",
        "rt_str_strip_suffix_u",
        "rt_str_find_u",
        "rt_str_from_hex_u",
        "rt_bytes_try_to_str_u",
        "rt_str_rfind_u",
        "rt_bytes_find_u",
        "rt_bytes_rfind_u",
        "rt_bytes_split",
        "rt_bytes_lines",
        "rt_bytes_to_str_lossy",
        "rt_str_url_decode_u",
        "rt_str_form_decode_u",
        "rt_str_url_encode",
        "rt_str_parse_iso_utc_u",
        "rt_int_iso_utc",
        "rt_int_pow",
        "rt_int_checked_add_u",
        "rt_int_checked_sub_u",
        "rt_int_checked_mul_u",
        "rt_int_checked_pow_u",
        "rt_str_repeat",
        "rt_list_repeat",
        "rt_bytes_extend_back",
        "rt_bytes_find_any_u",
        "rt_bytes_find_from_u",
        "rt_bytes_utf8_valid_up_to",
        "rt_int_to_be_bytes",
        "rt_bytes_be_int",
        "rt_bytes_reverse",
        "rt_int_to_le_bytes",
        "rt_bytes_le_int",
        "rt_bytes_crc32",
        "rt_int_within",
        "rt_str_into_alphabet",
        "rt_sha256_new",
        "rt_sha256_update",
        "rt_sha256_finish",
        "rt_unwrap_err",
        "rt_json_with",
        "rt_json_get_str_u",
        "rt_json_get_int_u",
        "rt_json_get_float_u",
        "rt_json_get_bool_u",
        "rt_json_get_list_u",
        "rt_err_to_str",
        "rt_str_pad_start",
        "rt_bytes_to_base64",
        "rt_bytes_to_base64url",
        "rt_str_from_base64_u",
        "rt_str_from_base64url_u",
        "rt_headers_get_u",
        "rt_incoming_header_u",
        "rt_float_to_int_u",
        "rt_json_get_u",
        "rt_json_at_u",
        "rt_json_as_str_u",
        "rt_json_as_int_u",
        "rt_json_as_float_u",
        "rt_json_as_bool_u",
        "rt_json_as_list_u",
        "rt_json_as_map_u",
    ];
    let missing: Vec<_> = ops.iter().filter(|op| !rt.exports.contains_key(**op)).collect();
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn the_descriptor_table_reads_back_through_the_runtime() {
    use lang::ir::{EnumId, FuncId, StructId};
    use runtime::desc::{Desc, RawTable};
    use runtime::display::display;
    use runtime::obj::{self, to_slot, Header, PINNED};

    let m = module(
        r#"
struct Tree { name: Str, kids: List<Tree> }
enum Shape { Dot, Line(Int, Tree) }
fn id(x: Int) -> Int { x }
fn main() -> Int {
    let k = "a";
    let f = |x: Int| k;
    let t = Tree { name: "a", kids: [] };
    let s = Shape::Line(1, t);
    let o: Option<Int> = Some(5);
    let r: Result<Map<Str, Int>, Bytes> = Ok(Map::new());
    let h: HashMap<Int, Str> = HashMap::new();
    match "b" { "a" => 1, _ => 0 }
}"#,
    );
    // Not page-aligned, so an address relative to the data would show.
    const BASE: u32 = 24;
    const TABLE: u32 = 46;
    let mut s = Statics::new(&m, BASE, TABLE);
    // The capability structs (`KvEntry`) come first.
    let tree_id = StructId(m.structs.iter().position(|s| s.name == "Tree").unwrap() as u32);
    let tree = s.desc(&Ty::Struct(tree_id));
    let shape = s.desc(&Ty::Enum(EnumId(m.enums.len() as u32 - 1)));
    let list_tree = s.desc(&Ty::List(Box::new(Ty::Struct(tree_id))));
    let opt = s.desc(&Ty::Option(Box::new(Ty::Int)));
    let map_ty = Ty::Map(Box::new(Ty::Str), Box::new(Ty::Int));
    let res = s.desc(&Ty::Result(Box::new(map_ty.clone()), Box::new(Ty::Bytes)));
    let map = s.desc(&map_ty);
    let hash = s.desc(&Ty::HashMap(Box::new(Ty::Int), Box::new(Ty::Str)));
    let a = s.str("a");
    assert_eq!(
        (a, s.str("b")),
        (BASE, BASE + 24),
        "literals are interned and 8-aligned"
    );
    let none = s.pinned(&Ty::Option(Box::new(Ty::Int)), 0);
    assert_eq!(
        (none, s.pinned(&Ty::Option(Box::new(Ty::Int)), 0)),
        (BASE + 48, BASE + 48)
    );
    let dot = s.pinned(&Ty::Enum(EnumId(m.enums.len() as u32 - 1)), 0);
    let func = |name: &str| FuncId(m.funcs.iter().position(|f| f.name.contains(name)).unwrap() as u32);
    let fn_ty = s.desc(&Ty::Fn(vec![Ty::Int], Box::new(Ty::Str)));
    let item = s.pinned_fn(func("id"), None);
    assert_eq!(s.pinned_fn(func("id"), None), item, "one pinned object per function");
    let (closure, elem) = s.func(func("closure"), Some(1));
    assert_eq!(s.elems(), [(func("id"), 0), (func("closure"), 1)]);
    assert_eq!(elem, TABLE + 1);
    let (data, table) = s.finish();

    // Memory as Wasm sees it: address `x` is byte `x` of `buf`, which is 8-aligned.
    let mut buf = vec![0u64; (BASE as usize + data.len()).div_ceil(8)];
    // SAFETY: `buf` has room for `data` after BASE bytes.
    unsafe {
        let p = buf.as_mut_ptr().cast::<u8>().add(BASE as usize);
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
    }
    let base = buf.as_ptr().expose_provenance();
    let at = |addr: u32| std::ptr::with_exposed_provenance_mut::<Header>(base + addr as usize);
    // SAFETY: `finish` laid out a `RawTable` and its arrays at `table`; `buf` outlives `t`.
    let t = unsafe { RawTable::read(base, table) };

    assert_eq!(
        t.descs[..6],
        [Desc::Unit, Desc::Int, Desc::Bool, Desc::Str, Desc::Bytes, Desc::Float]
    );
    // The program's eight other types, all added from the module: the lookups above added
    // none. Then the two functions used as values.
    assert_eq!(t.descs.len(), 16);
    let Desc::Record { name, slots } = t.desc(tree) else {
        panic!("{:?}", t.desc(tree))
    };
    assert_eq!(t.name(name), b"Tree");
    assert_eq!(t.slots(slots), [3, list_tree]);
    assert_eq!(t.field_name(slots, 0), b"name");
    assert_eq!(t.field_name(slots, 1), b"kids");
    assert_eq!(t.desc(list_tree), Desc::List { elem: tree });
    assert_eq!(t.desc(map), Desc::Map { key: 3, value: 1 });
    assert_eq!(t.desc(hash), Desc::HashMap { key: 1, value: 3 });

    // SAFETY: the literal is a pinned `Str` in `buf`.
    unsafe {
        assert_eq!(((*at(a)).rc, (*at(a)).desc), (PINNED, 3));
        assert_eq!(obj::bytes(at(a)), b"a");
    }

    // Values built on the table display as the interpreter shows them, and free completely.
    let before = obj::live();
    let show = |d: u32, p: *mut Header| {
        // SAFETY: `p` is a live object of `d`, owned here.
        unsafe {
            let s = display(&t, d, to_slot(p));
            let text = String::from_utf8(obj::bytes(s).to_vec()).unwrap();
            obj::dec(&t, s);
            obj::dec(&t, p);
            text
        }
    };
    let tr = obj::alloc(&t, tree, 0);
    let sh = obj::alloc(&t, shape, 1);
    // SAFETY: fresh objects with the slots their descriptors give.
    unsafe {
        *obj::slot(&t, tr, 0) = to_slot(at(a));
        *obj::slot(&t, tr, 1) = to_slot(obj::new_list(list_tree, Vec::new()));
        *obj::slot(&t, sh, 0) = 1;
        *obj::slot(&t, sh, 1) = to_slot(tr);
    }
    assert_eq!(show(shape, sh), r#"Shape::Line(1, Tree { name: "a", kids: [] })"#);
    let o = obj::alloc(&t, opt, 1);
    // SAFETY: `Some` has one `Int` slot.
    unsafe { *obj::slot(&t, o, 0) = 5 };
    assert_eq!(show(opt, o), "Some(5)");
    let r = obj::alloc(&t, res, 0);
    // SAFETY: `Ok` has one `Map` slot.
    unsafe { *obj::slot(&t, r, 0) = to_slot(obj::new_map(map, Default::default())) };
    assert_eq!(show(res, r), "Ok({})");
    // A pinned variant: displayed, copied and dropped, never counted or freed.
    // SAFETY: `none` and `dot` are pinned enum objects in `buf`.
    unsafe {
        assert_eq!(
            ((*at(none)).rc, (*at(none)).desc, *obj::field::<u32>(at(none), 8)),
            (PINNED, opt, 0)
        );
        for _ in 0..3 {
            obj::inc(at(none));
            obj::dec(&t, at(none));
            obj::dec(&t, at(dot));
        }
        let s = display(&t, opt, to_slot(at(none)));
        assert_eq!(obj::bytes(s), b"None");
        obj::dec(&t, s);
        let s = display(&t, shape, to_slot(at(dot)));
        assert_eq!(obj::bytes(s), b"Shape::Dot");
        obj::dec(&t, s);
        assert_eq!(((*at(none)).rc, (*at(dot)).rc), (PINNED, PINNED));
    }
    // Function values: a pinned item and a closure owning its capture, each displayed through
    // a `fn` type's descriptor, which names neither.
    let Desc::Fn { name, slots } = t.desc(fn_ty) else {
        panic!("{:?}", t.desc(fn_ty))
    };
    assert_eq!((name.len, slots.len), (0, 0));
    let Desc::Fn { name, slots } = t.desc(closure) else {
        panic!("{:?}", t.desc(closure))
    };
    assert_eq!(
        (t.name(name), t.slots(slots)),
        (b"<closure>".as_slice(), [3].as_slice())
    );
    let c = obj::alloc(&t, closure, elem);
    // SAFETY: `item` is a pinned function object in `buf`; `c` a fresh closure with one `Str` slot.
    unsafe {
        let d = (*at(item)).desc;
        assert_eq!(((*at(item)).rc, *obj::field::<u32>(at(item), 8)), (PINNED, TABLE));
        assert!(matches!(t.desc(d), Desc::Fn { name, .. } if t.name(name) == b"<fn id>"));
        let s = display(&t, fn_ty, to_slot(at(item)));
        assert_eq!(obj::bytes(s), b"<fn id>");
        obj::dec(&t, s);
        assert_eq!(*obj::field::<u32>(c, 8), elem);
        *obj::slot(&t, c, 0) = to_slot(obj::new_bytes(3, b"k"));
    }
    assert_eq!(show(fn_ty, c), "<closure>");
    assert_eq!(obj::live(), before);
    // SAFETY: a pinned static is never freed.
    assert_eq!(unsafe { (*at(a)).rc }, PINNED);
}

/// C8b4: a pointer parameter read only in place is borrowed; one read where a reference is
/// taken (stored, returned, moved, captured, an owned argument) is owned, also through calls
/// (`a` passes `s` to `b`, which passes it back and to `keep`, which stores it) and recursion.
#[test]
fn parameters_read_in_place_are_borrowed() {
    let m = module(
        r#"
enum T { Leaf(Str), Node(List<T>) }
struct P { name: Str }
fn read(s: Str, xs: List<Int>, n: Int, p: P, f: fn(Int) -> Int, o: Option<Str>) -> Int {
    let k = o.unwrap_or("");
    let mut m = n;
    for x in xs { m += x; }
    s.len() + xs[0] + m + p.name.len() + f(1) + k.len() + if s == "a" { 1 } else { 0 }
}
fn opt(o: Option<Str>) -> Option<Str> { let x = o?; Some(x) }
fn stored(s: Str) -> List<Str> { [s] }
fn returned(s: Str) -> Str { s }
fn moved(xs: List<Int>) -> List<Int> { let mut ys = xs; ys.push(1); ys }
fn captured(s: Str) -> Int { let f = |x: Int| s.len() + x; f(1) }
fn owned_arg(s: Str) -> Str { returned(s) }
fn lent_arg(s: Str) -> Int { read(s, [1], 2, P { name: s + "" }, |x: Int| x, None) }
fn size(t: T) -> Int { match t { T::Leaf(s) => s.len(), T::Node(ks) => { let mut n = 0; for k in ks { n += size(k); } n } } }
fn a(s: Str, n: Int) -> Int { if n == 0 { keep(s) } else { b(s, n - 1) } }
fn b(s: Str, n: Int) -> Int { a(s, n) }
fn keep(s: Str) -> Int { stored(s).len() }
fn loops(xs: List<Str>, ys: List<Str>) -> Int {
    let mut n = 0;
    let mut out: List<Str> = [];
    let mut zs = ys;
    for p in xs { n += p.len(); }
    for q in xs { out.push(q); }
    for r in xs { let f = |d: Int| r.len() + d; n += f(1); }
    for u in zs { zs.push(u + "!"); n += u.len(); }
    for v in xs { for w in v.split(",") { n += w.len() + v.len(); } }
    n + out.len()
}
fn bindings(o: Option<Str>, t: T) -> Int {
    let mut o2 = o;
    let a = match o2 { Some(s1) => s1.len(), None => 0 };
    let b = match o2 { Some(s2) => { o2 = None; s2.len() }, None => 0 };
    let c = match t { T::Leaf(s3) => s3.len(), T::Node(ks) => ks.len() };
    let d = match returned(o.unwrap_or("")) { s4 => s4.len() };
    let e = match o2 { Some(s5) => stored(s5).len(), None => 0 };
    a + b + c + d + e
}
fn main() -> Int { 0 }
"#,
    );
    let sh = Shapes::new(&m);
    let lent = moves::borrowed(&m, &sh);
    let func = |name: &str| &m.funcs[m.funcs.iter().position(|f| f.name == name).unwrap()];
    let of = |name: &str| {
        let f = func(name);
        lent[m.funcs.iter().position(|g| g.name == name).unwrap()][..f.params as usize].to_vec()
    };
    assert_eq!(of("read"), [true, true, false, true, true, true]);
    assert_eq!(of("opt"), [true]);
    for owned in ["stored", "returned", "moved", "captured", "owned_arg", "a", "b", "keep"] {
        assert!(!of(owned)[0], "{owned}");
    }
    assert_eq!(of("lent_arg"), [true]);
    assert_eq!(of("size"), [true]);
    // The closure in `captured` reads its capture in place.
    assert_eq!(of("captured::{closure#0}"), [true, false]);
    // C8c8: `for` variables and `match` bindings, by name. A variable read only in place is
    // borrowed, also while its list is pushed to (`u`) and as an inner loop's base (`v`); one
    // pushed, captured or `let`-bound is owned. A binding is borrowed when its scrutinee is a
    // borrowed local (`t`) or a local no arm mentions (`o2` for `s1`); not when an arm assigns
    // the scrutinee (`s2`), when the scrutinee is a temporary (`s4`), or when the binding is
    // stored (`s5`).
    let local = |name: &str, var: &str| {
        let f = func(name);
        let i = f
            .locals
            .iter()
            .position(|l| l.name == var)
            .unwrap_or_else(|| panic!("{name}: {var}"));
        lent[m.funcs.iter().position(|g| g.name == name).unwrap()][i]
    };
    for (var, want) in [
        ("p", true),
        ("q", false),
        ("r", false),
        ("u", true),
        ("v", true),
        ("w", true),
    ] {
        assert_eq!(local("loops", var), want, "{var}");
    }
    for (var, want) in [
        ("s1", true),
        ("s2", false),
        ("s3", true),
        ("ks", true),
        ("s4", false),
        ("s5", false),
    ] {
        assert_eq!(local("bindings", var), want, "{var}");
    }
    assert!(local("size", "s") && local("size", "ks") && local("size", "k"));
}

/// P17: a struct or enum parameter is owned for a part taken from it only when that part can
/// be unique: a pointer field (an `Option` field is copied either way), with some call that may
/// pass a value the caller does not keep (a temporary, a last use, a call through a value).
#[test]
fn a_parameter_is_owned_for_a_part_only_where_it_can_be_unique() {
    let m = module(
        r#"
struct P { name: Str, n: Int }
struct U { o: Option<Str>, n: Int }
struct W { name: Str, o: Option<Str>, a: Int, b: Int, c: Int }
enum E { A(List<Str>), B }
fn kept(p: P) -> Str { p.name }
fn passed(p: P) -> Str { p.name }
fn last(p: P) -> Str { p.name }
fn valued(p: P) -> Str { p.name }
fn wkept(w: W) -> Str { w.name }
fn wpassed(w: W) -> Str { w.name }
fn uopt(u: U) -> Option<Str> { u.o }
fn wopt(w: W) -> Option<Str> { w.o }
fn ekept(e: E) -> List<Str> { match e { E::A(xs) => xs, E::B => [] } }
fn elast(e: E) -> List<Str> { match e { E::A(xs) => xs, E::B => [] } }
fn main() -> Int {
    let p = P { name: "a" + "", n: 1 };
    let w = W { name: "w" + "", o: None, a: 1, b: 2, c: 3 };
    let e = E::A([]);
    let f = valued;
    let mut n = kept(p).len() + passed(P { name: "b", n: 2 }).len() + wkept(w).len() + f(p).len();
    n += wpassed(W { name: "v", o: None, a: 0, b: 0, c: 0 }).len() + ekept(e).len();
    n += uopt(U { o: None, n: 0 }).unwrap_or("").len() + wopt(W { name: "", o: None, a: 0, b: 0, c: 0 }).unwrap_or("").len();
    n + elast(e).len() + p.n + w.a + last(p).len()
}
"#,
    );
    let sh = Shapes::new(&m);
    let lent = moves::borrowed(&m, &sh);
    let of = |name: &str| lent[m.funcs.iter().position(|f| f.name == name).unwrap()][0];
    for (name, want) in [
        ("kept", true),
        ("passed", false),
        ("last", false),
        ("valued", false),
        ("wkept", true),
        ("wpassed", false),
        ("uopt", true),
        ("wopt", true),
        ("ekept", true),
        ("elast", false),
    ] {
        assert_eq!(of(name), want, "{name}");
    }
}

/// A program that names no `Json` type itself still has its descriptors: `parse_json`'s result
/// type brings `Json`, `List<Json>` and `Map<Str, Json>` (a `HashMap`, L45) into the table, where the runtime
/// finds them through it. Each JSON method's call validates against its runtime export.
#[test]
fn json_methods_compile() {
    let m = module(
        r#"fn main() -> Bool {
    let j = "[1]".parse_json().ok().unwrap_or(Json::Null);
    j.to_json().len() > 0 && j.get("a").is_none() && j.at(0).is_some() && j.as_str().is_none()
        && j.as_int().is_none() && j.as_float().is_none() && j.as_bool().is_none()
        && j.as_list().is_some() && j.as_map().is_none()
}"#,
    );
    let wasm = compile(&m).unwrap();
    wasmparser::Validator::new().validate_all(&wasm.component).unwrap();
    let json = Ty::Enum(m.json());
    let mut s = Statics::new(&m, 0, 0);
    s.desc(&Ty::Result(Box::new(json.clone()), Box::new(Ty::Str)));
    let fresh = s.desc(&Ty::List(Box::new(Ty::Bytes)));
    for t in [
        json.clone(),
        Ty::List(Box::new(json.clone())),
        Ty::HashMap(Box::new(Ty::Str), Box::new(json)),
    ] {
        assert!(s.desc(&t) < fresh, "{t:?} came with the result type");
    }
}

/// The runtime's table has no maximum (`--growable-table`, codegen/build.rs), so Wasmtime bounds a
/// `call_indirect` against the table's size at run time, and a runtime function compiles to the
/// same native code whatever the program appends to the table: host/build.rs compiles the
/// runtime alone and the host reuses that code (host/src/runtime_cache.rs). `Append` keeps the
/// maximum absent.
#[test]
fn the_runtime_table_is_growable() {
    let runtime_table = |wasm: &[u8]| {
        for payload in Parser::new(0).parse_all(wasm) {
            if let Payload::TableSection(s) = payload.unwrap() {
                return s.into_iter().next().unwrap().unwrap().ty;
            }
        }
        panic!("no table");
    };
    assert_eq!(runtime_table(RUNTIME).maximum, None);
    let wasm = compile(&module("fn main() -> Int { let f = |x: Int| x + 1; f(1) }")).unwrap();
    // The component holds the one module with a memory (ours) and wit-component's shim modules.
    let mut modules = 0;
    for payload in Parser::new(0).parse_all(&wasm.component) {
        if let Payload::ModuleSection { unchecked_range, .. } = payload.unwrap() {
            let bytes = &wasm.component[unchecked_range.start as usize..unchecked_range.end as usize];
            let has_memory = Parser::new(0)
                .parse_all(bytes)
                .any(|p| matches!(p, Ok(Payload::MemorySection(_))));
            if !has_memory {
                continue;
            }
            let ty = runtime_table(bytes);
            assert_eq!(ty.maximum, None);
            assert!(
                ty.initial > runtime_table(RUNTIME).initial,
                "the program's entries were added"
            );
            modules += 1;
        }
    }
    assert_eq!(modules, 1);
}

/// `b[i]` on `Bytes` has no bounds check where `0 <= i < b.len()` is known (C25), and keeps
/// it in every near miss: `i` or `b` written before the read, `<=`, a start that may be
/// negative, `-=`, another index or another `Bytes`, the `else` branch, a nested loop writing
/// `i`, `||`, an inlined helper given an argument that may be negative (its own body keeps one).
#[test]
fn byte_reads_known_in_bounds_have_no_check() {
    // `main` reaches `f` and `at` as values, so neither is inlined there (only reached
    // functions are compiled, P11).
    let count = |body: &str| {
        let src = format!(
            r#"fn at(b: Bytes, i: Int) -> Int {{ if i < b.len() {{ b[i] }} else {{ -1 }} }}
fn f(k: Int) -> Int {{ let mut b = "abc".to_bytes(); let c = b; let mut n = 0; {body} n }}
fn main() -> Int {{ let g = f; let h = at; g(0) + h("".to_bytes(), 0) }}"#
        );
        let sites = compile(&module(&src)).unwrap().sites;
        sites.iter().filter(|s| s.template == OUT_OF_BOUNDS).count()
    };
    // `at`'s own body keeps its check: its parameter may be negative.
    let base = count("");
    let checks = |body: &str| count(body) - base;
    for body in [
        "let mut i = 0; while i < b.len() { n += b[i]; i += 1; }",
        "let mut i = 0; while b.len() > i { n += b[i]; i += 1; }",
        "let mut i = 0; while i < b.len() && b[i] != 32 { i += 1; }",
        "let mut i = 1; if i < b.len() && n == 0 { n = b[i]; }",
        "for i in 0..b.len() { n += b[i]; }",
        "for i in 1..b.len() { let mut j = i; while j < b.len() { n += b[j] + b[i]; j += 2; } }",
        "let mut i = 0; while i < b.len() { let mut q = 0; while q < 2 { n += b[i]; q += 1; } i += 1; }",
        "let mut i = 0; while at(b, i) != -1 { n += at(b, i); i += 1; }",
        "let i = c.len(); if i < b.len() { n = b[i]; }",
    ] {
        assert_eq!(checks(body), 0, "{body}");
    }
    for body in [
        "let mut i = 0; while i < b.len() { i += 1; n += b[i]; }",
        r#"let mut i = 0; while i < b.len() { b = "x".to_bytes(); n += b[i]; i += 1; }"#,
        "let mut i = 0; while i < b.len() { b.push(1); n += b[i]; i += 1; }",
        "let mut i = 0; while i <= b.len() { n += b[i]; i += 1; }",
        "let mut i = -1; while i < b.len() { n += b[i]; i += 1; }",
        "let mut i = k; while i < b.len() { n += b[i]; i += 1; }",
        "let mut i = 2; while i < b.len() { n += b[i]; i -= 1; }",
        "let mut i = 0; while i < b.len() { n += b[i + 1]; i += 1; }",
        "let mut i = 0; while i < c.len() { n += b[i]; i += 1; }",
        "let mut i = 0; if i < b.len() { n = 1; } else { n = b[i]; }",
        "let mut i = 0; while i < b.len() { let mut q = 0; while q < 2 { n += b[i]; i += 1; q += 1; } }",
        "for i in 0..b.len() { n += b[i]; b.push(1); }",
        "let mut i = 0; while at(b, i - 1) != -1 { i += 1; }",
        "let mut i = 0; while i < b.len() || n > 0 { n += b[i]; i += 1; }",
        // The condition, or the rest of the `&&` chain, writes `i` or `b` after the test.
        r#"let mut i = 0; while i < b.len() && (if n == 0 { b = "".to_bytes(); true } else { true }) { n += b[i]; i = 9; }"#,
        "let mut i = 0; while i < b.len() && (if n == 0 { i = 40; true } else { true }) { n += b[i]; i = 9; }",
        "let mut i = 0; while i < b.len() && (match n { 0 => { i = 40; true } _ => true }) { n += b[i]; i = 9; }",
        "let mut i = 0; while i < b.len() && { i = 40; true } { n += b[i]; i = 9; }",
        "let mut i = 0; if i < b.len() && (if n == 0 { i = 40; true } else { true }) && b[i] == 97 { n = 1; }",
        r#"let mut i = 0; if i < b.len() && (if n == 0 { b = "".to_bytes(); true } else { true }) { n = b[i]; }"#,
        "let mut i = 0; if i < b.len() && (if n == 0 { i = 40; 0 } else { 0 }) + b[i] > 0 { n = 1; }",
    ] {
        assert_eq!(checks(body), 1, "{body}");
    }
}

/// The profiling hooks (P10) in `component`: `i32.const PROFILE`, `i64.const row`,
/// `i64.const 0 or 1`, `call`.
fn hooks(component: &[u8]) -> usize {
    let at = |i: usize| component.get(i).copied();
    (0..component.len())
        .filter(|&i| at(i) == Some(0x41) && at(i + 1) == Some(0x7b) && at(i + 2) == Some(0x42))
        .filter(|&i| {
            let mut j = i + 3;
            while at(j).is_some_and(|b| b & 0x80 != 0) {
                j += 1;
            }
            at(j + 1) == Some(0x42) && matches!(at(j + 2), Some(0 | 1)) && at(j + 3) == Some(0x10)
        })
        .count()
}

/// `compile` has no hook; `compile_profiled` one at each end of every call to a function
/// (inlined or not, through a value, `main` from the entry) and to a profiled built-in, and
/// names the rows.
#[test]
fn hooks_only_when_profiling() {
    let src = r#"
fn small(x: Int) -> Int { x + 1 }
fn words(s: Str) -> Int { s.split(" ").len() }
fn main() -> Int {
    let f = small;
    small(1) + f(2) + words("a b c") + "x".len()
}
"#;
    let m = module(src);
    let plain = compile(&m).unwrap();
    assert_eq!(hooks(&plain.component), 0);
    assert!(plain.profile.is_empty());
    assert_eq!(compile(&m).unwrap().component, plain.component, "deterministic");
    let profiled = compile_profiled(&m).unwrap();
    wasmparser::Validator::new().validate_all(&profiled.component).unwrap();
    assert_eq!(profiled.profile, ["small", "words", "Str.split", "main"]);
    // small (inlined in main, and in its wrapper), words (inlined), Str.split (in words and in
    // its copy inlined in main), main; `len` is inline.
    assert_eq!(hooks(&profiled.component), 2 * 6);
}

/// Programs for `compile_is_unchanged_by_profiling`.
const PINNED: [&str; 4] = [
    "fn main() -> Int { let x = 40; x + 2 }",
    r#"
fn small(x: Int) -> Int { x + 1 }
fn words(s: Str) -> Int { s.split(" ").len() }
fn main() -> Int {
    let f = small;
    small(1) + f(2) + words("a b c") + "x".len()
}
"#,
    r#"
fn fib(n: Int) -> Int { if n < 2 { return n; } fib(n - 1) + fib(n - 2) }
fn main() -> Int {
    let xs = [3, 1, 2].map(|x: Int| fib(x)).filter(|x: Int| x > 0);
    let mut n = 0;
    for c in "abc".chars() { n += c.len(); }
    xs.len() + n + "{\"k\": 1}".parse_json().ok().map(|j: Json| 1).unwrap_or(0)
}
"#,
    r#"
struct P { name: Str, n: Int }
fn parse(s: Str) -> Result<Int, Str> { Ok(s.trim().parse_int().ok_or("no")?) }
fn main() -> Int {
    let mut ps = [P { name: "b", n: 2 }, P { name: "a", n: 1 }];
    ps.sort_by(|a: P, b: P| a.name < b.name);
    ps[0].n + parse(" 4").unwrap_or(0)
}
"#,
];

/// P10: profiling is a separate mode: `compile` is deterministic and differs from
/// `compile_profiled` (`hooks_only_when_profiling` checks it has no hook). Byte identity with the
/// pre-P10 compiler was checked by hand on 42 programs (#381); a hash pin here would break on
/// every codegen or toolchain change.
#[test]
fn compile_is_unchanged_by_profiling() {
    for src in PINNED {
        let c = compile(&module(src)).unwrap().component;
        assert_eq!(compile(&module(src)).unwrap().component, c, "{src}");
        assert_ne!(compile_profiled(&module(src)).unwrap().component, c, "{src}");
    }
}

/// C8c2c: checked counts are chosen by the runtime alone. On a release runtime `compile` is the
/// inline path's code and differs from the checked path's; on a test-heap one it is the checked
/// path's. Byte identity of `compile` with the pre-C8c2c compiler was checked by hand on PINNED.
#[test]
fn counts_are_checked_only_on_a_test_heap_runtime() {
    let test_heap = Runtime::scan(RUNTIME).unwrap().checked;
    for src in PINNED {
        let m = module(src);
        let c = compile(&m).unwrap().component;
        let inline = compile_counting(&m, None, Some(false)).unwrap().component;
        let checked = compile_counting(&m, None, Some(true)).unwrap().component;
        // The first program changes no count.
        assert_eq!(inline == checked, src == PINNED[0], "{src}");
        assert_eq!(c, if test_heap { checked } else { inline }, "{src}");
    }
}

/// P29: an `Int` `+` or `-` whose operands' ranges show it cannot overflow has no check, and a
/// shift by a count known to be 0 to 63 none either; each check still there where the range
/// does not show it.
#[test]
fn range_facts_skip_checks() {
    let sites = |body: &str| {
        let src = format!("fn main(v: Value) -> Int {{ let a = v.get().len(); let src = v.get().to_bytes(); let x = v.get().parse_int().unwrap_or(0); {body} }}");
        compile(&module(&src))
            .unwrap()
            .sites
            .iter()
            .map(|s| s.template)
            .filter(|t| *t != OUT_OF_BOUNDS)
            .collect::<Vec<_>>()
    };
    let none: [&str; 0] = [];
    // A length plus a constant; a local of known range; a byte; `bit_and`, `shr` by a constant.
    assert_eq!(sites("a + 1"), none);
    assert_eq!(sites("let l = x.bit_and(15); l - 15"), none);
    assert_eq!(sites("src[0] + src[1].shl(8) - 255"), none);
    assert_eq!(sites("x.shr(24) + x.bit_and(65535)"), none);
    assert_eq!(sites("x.shr(4) + x.shl(3).bit_and(255)"), none);
    // Conditions: `while c <= 48`, `if c < 32`, `p < src.len()`, `p <= lim` with `lim` from a
    // length, and the `else` of an `if` in the body.
    assert_eq!(
        sites("let mut c = x; let mut p = x; while c <= 48 && p < src.len() { p += 1; c += 8; } c + p"),
        [OVERFLOW]
    );
    assert_eq!(
        sites("let lim = src.len() - 4; let mut c = x; let mut p = x; if c < 32 { if p <= lim { p += 4; c += 32; } else { c += 8; } } c"),
        none
    );
    // `for i in 0..10`: `i + MAX - 9` fits; `0..11` does not.
    assert_eq!(
        sites("let mut r = 0; for i in 0..10 { r = i + 9223372036854775798; } r"),
        none
    );
    assert_eq!(
        sites("let mut r = 0; for i in 0..11 { r = i + 9223372036854775798; } r"),
        [OVERFLOW]
    );
    // Not known: kept.
    assert_eq!(sites("x + 1"), [OVERFLOW]);
    assert_eq!(sites("x.shl(a)"), [SHL_COUNT]);
    assert_eq!(sites("let mut c = x; if c < 32 { c = x; c += 32; } c"), [OVERFLOW]);
    assert_eq!(sites("let mut c = x; while c <= 48 { c += 8; c += 8; } c"), [OVERFLOW]);
    assert_eq!(sites("let mut c = x; if c <= 48 { } c + 8"), [OVERFLOW]);
    assert_eq!(sites("let mut c = x; if c > 48 { 0 } else { c + 8 }"), [OVERFLOW]);
}

/// P30: a list or `Bytes` index has no bounds check where a length fact and the index's range
/// show it in bounds (reads and writes, `&&`, `!`, a guard that leaves), and keeps it wherever
/// the fact does not hold: a `pop` or reassignment between guard and access, the guard's
/// `else`, an index whose range reaches `k`, a loop's second pass, a guard inside a block that
/// has ended, a bound that may be smaller, a condition that changes the length.
#[test]
fn len_facts_skip_index_checks() {
    let checks = |body: &str| {
        let src = format!(
            "fn main(v: Value) -> Int {{ let x = v.get().parse_int().unwrap_or(0); let mut xs: List<Int> = []; xs.push(x); let mut bs = v.get().to_bytes(); let mut ls = [xs]; let mut r = 0; {body} }}"
        );
        let sites = compile(&module(&src)).unwrap().sites;
        sites.iter().filter(|s| s.template == OUT_OF_BOUNDS).count()
    };
    for body in [
        "if xs.len() >= 4 { xs[3] + xs[x.bit_and(3)] } else { 0 }",
        "if xs.len() > 3 && bs.len() == 2 { xs[3] + bs[x.bit_and(1)] } else { 0 }",
        "if 4 <= xs.len() { xs[0] } else { 0 }",
        "if !(xs.len() < 4) { xs[3] } else { 0 }",
        "if xs.len() < 256 { return 0; } xs[x.bit_and(255)]",
        "if xs.len() < 4 || bs.len() < 4 { return 0; } xs[3] + bs[3]",
        "if xs.len() <= 3 { return 0; } xs[3] = 7; xs[x.bit_and(3)] += 1; xs[3]",
        "if bs.len() < 4 { return 0; } bs[3] = 7; bs[x.bit_and(3)] += 1; bs[3]",
        "if ls.len() < 2 { return 0; } ls[1].push(x); r",
        "let k = 4; if xs.len() < k { return 0; } for i in 0..k { r += xs[i]; } r",
        "let mut k = 4; if xs.len() < k { return 0; } k = 9; xs[3] + k",
        "while xs.len() > 3 { r += xs[3]; xs.pop(); } r",
        "let mut j = 0; while j < 3 { if xs.len() < 4 { break; } r += xs[3]; j += 1; } r",
        "if x >= 0 && x < 4 && xs.len() >= 4 { xs[x] } else { 0 }",
    ] {
        assert_eq!(checks(body), 0, "{body}");
    }
    for body in [
        "if xs.len() < 4 { return 0; } xs.pop(); xs[3]",
        "if xs.len() < 4 { return 0; } xs = [x]; xs[3]",
        "if xs.len() >= 4 { 0 } else { xs[3] }",
        "if xs.len() < 4 { xs[3] } else { 0 }",
        "if xs.len() < 4 { return 0; } xs[x.bit_and(4)]",
        "if xs.len() < 4 { return 0; } xs[0 - x.bit_and(3)]",
        "if xs.len() < 4 { return 0; } xs[x]",
        "if xs.len() < 4 { return 0; } let mut j = 0; while j < 2 { r += xs[3]; xs.pop(); j += 1; } r",
        "if x > 0 { if xs.len() < 4 { return 0; } } xs[3]",
        "let mut k = 4; if x > 9 { k = 2; } if xs.len() < k { return 0; } xs[3]",
        "if xs.len() < 4 || { xs.pop(); false } { return 0; } xs[3]",
        "if xs.len() >= 4 && { xs.pop(); true } { xs[3] } else { 0 }",
        "if xs.len() < 4 { r = 1; } xs[3]",
        "if xs.len() < 4 { return 0; } bs[3]",
        "if xs.len() < 4 { return 0; } xs[3] = { xs.pop(); 1 }; r",
        "if xs.len() != 4 { return 0; } xs[4]",
    ] {
        assert_eq!(checks(body), 1, "{body}");
    }
}
