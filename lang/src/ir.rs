//! The lowered program: what the checker proved, with every name resolved.
//!
//! Lowering (P3b) builds a `Module` from a checked `Program`; the interpreter (P3c) and the Wasm
//! code generator run it. Invariants, which lowering establishes and nothing re-checks:
//! - Every id is in range: a `FuncId` indexes `Module::funcs`, a `LocalId` the function's
//!   `locals`, a field or variant index its declaration.
//! - Every `Expr::ty` is the type the checker gave that expression.
//! - Nothing is looked up by name at run time. Names remain only for display and errors.
//!
//! `Ty` is its own type, not the checker's, so that structs and enums are ids here.

use crate::Span;
use std::rc::Rc;

macro_rules! id {
    ($($name:ident),*) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        pub struct $name(pub u32);
    )*};
}
id!(FuncId, StructId, EnumId, LocalId, CapId);

#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    pub funcs: Vec<Func>,
    pub structs: Vec<StructDef>,
    /// The capability error enums such as `IoErr` first, in `CapTable` order, so their ids are
    /// fixed for the host; then the program's enums.
    pub enums: Vec<EnumDef>,
    /// Capability types, in `CapTable` order; a method is its index in `CapDef::methods`.
    pub caps: Vec<CapDef>,
    pub main: FuncId,
}

impl Module {
    /// The built-in `Json` enum, which every module has, after the capability error enums.
    pub fn json(&self) -> EnumId {
        let i = self.enums.iter().position(|e| e.name == "Json");
        EnumId(i.expect("Json is always declared") as u32)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Func {
    /// The checker's key, such as `f` or `web::f`.
    pub name: String,
    /// Every local slot; parameters come first, in order.
    pub locals: Vec<Local>,
    pub params: u32,
    pub ret: Ty,
    pub body: Block,
    /// Its contract (L54), checked by the interpreter around every call: compiled code
    /// does not evaluate it yet.
    pub contract: Option<Box<Contract>>,
    pub span: Span,
}

/// A function's contract: `requires` clauses, checked over the parameters before the body;
/// `ensures` clauses, checked over the parameters and `result` when the body returns.
#[derive(Debug, Clone, PartialEq)]
pub struct Contract {
    pub requires: Vec<Clause>,
    pub ensures: Vec<Clause>,
    /// The slot `result` names in `ensures`, after the parameters.
    pub result: LocalId,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Clause {
    pub cond: Expr,
    /// The clause as written, for the violation's message.
    pub text: String,
    /// The whole attribute, which a violation reports.
    pub span: Span,
    /// What a violation shows: each parameter (or `result`) path the clause names, as written,
    /// its slot and the field indexes from it; for an invariant, each local path.
    pub shown: Vec<(String, LocalId, Vec<u32>)>,
}

/// A slot's name and declaration, for errors such as `main`'s "no grant for `out: Dir`", and
/// for reading lowered code.
#[derive(Debug, Clone, PartialEq)]
pub struct Local {
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructDef {
    /// The checker's key, such as `web::Point`.
    pub name: String,
    pub fields: Vec<(String, Ty)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDef {
    /// The checker's key, such as `web::Status`.
    pub name: String,
    pub variants: Vec<(String, Vec<Ty>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CapDef {
    pub name: String,
    /// Name, parameter types and return type of each method.
    pub methods: Vec<(String, Vec<Ty>, Ty)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    Int,
    Float,
    Bool,
    Str,
    Bytes,
    Unit,
    Struct(StructId),
    Enum(EnumId),
    Option(Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    List(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    /// Insertion-ordered; its methods are `Map`'s `Builtin`s and `Mut`s, and `MapNew` makes
    /// one when that is the expression's type.
    HashMap(Box<Ty>, Box<Ty>),
    Cap(CapId),
    /// A function value: parameter types and return type. Never mentions a capability.
    Fn(Vec<Ty>, Box<Ty>),
    /// An expression that never produces a value, such as `return`. Only ever an expression's
    /// own type: lowering never puts it inside another type.
    Never,
}

/// Which enum a variant belongs to; also the tag the interpreter keeps on an enum value.
/// `Option` and `Result` are built in, with the variant indexes `None` 0, `Some` 1, `Ok` 0,
/// `Err` 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnumRef {
    Option,
    Result,
    User(EnumId),
}

/// A block without a tail is `()`, or diverges where its context needs a value (the enclosing
/// `Expr::ty`, or `Func::ret`).
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    Let(LocalId, Expr),
    /// `=` when the operator is `None`; `+=` is `Add`, `FAdd` or `Concat`, `-=` is `Sub` or `FSub`. An overflow
    /// reports the statement's span.
    Assign(Place, Option<BinOp>, Expr),
    Return(Option<Expr>),
    /// `while cond { body }` and its invariants (L58), each checked at every loop head: on
    /// entry, after each iteration that ends normally or by `continue`, before the test.
    While(Expr, Block, Vec<Clause>),
    Loop(Block),
    /// `for x in xs`: iterates over `xs` as it was when the loop started.
    ForList(LocalId, Expr, Block),
    /// `for i in a..b` and its invariants, checked as `While`'s with `i` the value the next
    /// iteration would take (`a` on entry, `b` at the final head when `a <= b`). The
    /// `for b in bytes` that lowering builds carries none. After `contract::compile` each
    /// invariant's `cond` is its `ExprKind::Contract` check (C33); `contract::erase` empties both
    /// loops' lists.
    ForRange(LocalId, Expr, Expr, Block, Vec<Clause>),
    Break,
    Continue,
    Expr(Expr),
}

/// A local, or a part of one reached through fields and indexes.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub root: LocalId,
    /// From the root outward. Indexes are evaluated in this order, before the assigned value
    /// or the method's arguments.
    pub steps: Vec<PlaceStep>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlaceStep {
    Field(u32),
    /// An index into a `List`, and the span of the whole `xs[i]`, which a bounds error reports.
    Index(Expr, Span),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Rc<str>),
    Unit,
    Local(LocalId),
    Unary(UnOp, Box<Expr>),
    /// The span is the operator token's (L56); the expression's span covers both operands.
    Binary(BinOp, Box<Expr>, Box<Expr>, Span),
    If(Box<Expr>, Block, Option<Box<Expr>>),
    Block(Block),
    Call(FuncId, Vec<Expr>),
    /// A function named as a value.
    FnRef(FuncId),
    /// A call through a value of `fn` type: the callee is evaluated first, then the arguments.
    CallValue(Box<Expr>, Vec<Expr>),
    /// A closure: the function it was lifted to, whose leading parameters are its captures,
    /// and the locals copied into them when the closure is created. No capture is a capability.
    Closure(FuncId, Vec<LocalId>),
    /// A capability method: the capability is always a local, since capabilities are
    /// parameters only. `method` indexes `CapDef::methods`.
    CapCall(LocalId, u32, Vec<Expr>),
    /// A built-in method that does not change its receiver.
    Builtin(Builtin, Box<Expr>, Vec<Expr>),
    /// A built-in method that changes a local in place: `push`, `insert`, `remove`.
    Mutate(Place, Mut, Vec<Expr>),
    List(Vec<Expr>),
    /// `Map::new()` or `HashMap::new()`, by the expression's type.
    MapNew,
    /// Each field's declaration index and value, in source order, which is evaluation order.
    StructLit(StructId, Vec<(u32, Expr)>),
    Field(Box<Expr>, u32),
    Index(Box<Expr>, Box<Expr>),
    Variant(EnumRef, u32, Vec<Expr>),
    /// Also `if let`, as its pattern's arm and a `_` arm.
    Match(Box<Expr>, Vec<Arm>),
    /// `e?` on an `Option` or `Result`.
    Try(Box<Expr>),
    /// `assert(cond, msg)`: both evaluated, then the run stops with "assertion failed: <msg>"
    /// if `cond` is false.
    Assert(Box<Expr>, Box<Expr>),
    /// `assert_eq(a, b)`: both evaluated, then the run stops with "assert_eq failed\n  left:
    /// <a>\n right: <b>" (as `eval::debug` shows them) unless `a == b`, as `BinOp::Eq`.
    AssertEq(Box<Expr>, Box<Expr>),
    /// `assume(cond)`, only in a test: the run stops with `eval::DISCARDED` if `cond` is false,
    /// and `kio test` discards the case.
    Assume(Box<Expr>),
    /// A contract clause compiled (C30): only in the wrapper `contract::compile` builds for
    /// codegen, never from lowering. The interpreter checks `Func::contract` itself.
    Contract(Box<Check>),
}

/// A contract clause as compiled code checks it (`ExprKind::Contract`): `cond` false stops the
/// run with `header` and the value of each shown path; a `requires` adds the call site, and at a
/// call written in the property's own body discards the case instead.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub cond: Expr,
    pub requires: bool,
    /// `eval::violation_header`: the clause as written, of which function.
    pub header: Rc<str>,
    /// The clause's profile row (H73): `f{ensures 1}`, the function's key and the clause's kind
    /// and 1-based index among its kind, so a profiled run shows each clause's fuel per call.
    pub row: Rc<str>,
    /// Each parameter (or `result`) path the clause names, as written, and its value.
    pub shown: Vec<(Rc<str>, Expr)>,
    /// A loop invariant's (C33): the loop's hidden iteration count, which a violation's header
    /// ends with (`, on entry` at 0, else `, after iteration K`). `None` for a clause.
    pub iteration: Option<LocalId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    /// `-` on a `Float`.
    FNeg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    /// Order on two `Int`, or on two `Str` by bytes (Rust's `str` order).
    Lt,
    Le,
    Gt,
    Ge,
    /// Structural equality on any type without capabilities.
    Eq,
    Ne,
    And,
    Or,
    /// `+` on two `Str`.
    Concat,
    /// Arithmetic and order on two `Float`, as Rust's `f64`; `==` on floats is `Eq`.
    FAdd,
    FSub,
    FMul,
    FDiv,
    FRem,
    FLt,
    FLe,
    FGt,
    FGe,
}

/// Every built-in method that leaves its receiver unchanged, so evaluation never matches on a
/// method name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    IntToStr,
    StrLen,
    StrToBytes,
    StrSplit,
    StrLines,
    StrChars,
    StrTrim,
    StrContains,
    StrStartsWith,
    StrParseInt,
    StrEndsWith,
    StrStripPrefix,
    StrStripSuffix,
    StrFind,
    StrReplace,
    ListContains,
    BytesLen,
    BytesToStr,
    BytesTryToStr,
    StrRfind,
    BytesFind,
    BytesRfind,
    BytesSplit,
    BytesLines,
    BytesToStrLossy,
    ListLen,
    MapLen,
    MapKeys,
    MapGet,
    OptionUnwrapOr,
    OptionIsSome,
    OptionIsNone,
    ResultUnwrapOr,
    ResultIsOk,
    ResultIsErr,
    ResultOk,
    ResultErr,
    OptionOkOr,
    IntToFloat,
    StrParseFloat,
    FloatToStr,
    FloatToInt,
    FloatAbs,
    FloatFloor,
    FloatCeil,
    FloatRound,
    FloatSqrt,
    FloatLn,
    FloatExp,
    FloatIsNan,
    FloatIsFinite,
    FloatIsInfinite,
    StrSlice,
    BytesSlice,
    /// The methods that take a function value, their one argument; each calls it on the
    /// receiver's values in order (`any` and `all` stop at the first that decides).
    OptionMap,
    OptionAndThen,
    ResultMap,
    ResultMapErr,
    ResultAndThen,
    ListMap,
    ListFilter,
    ListAny,
    ListAll,
    BytesAny,
    BytesAll,
    /// Built-in JSON (lang/src/json.rs). The `Json` methods' receiver is a `Json` value.
    StrParseJson,
    JsonToJson,
    JsonGet,
    JsonAt,
    JsonAsStr,
    JsonAsInt,
    JsonAsFloat,
    JsonAsBool,
    JsonAsList,
    JsonAsMap,
    /// L11. `unwrap_or_else` takes a function value, as `OptionMap`.
    ListSlice,
    ListJoin,
    IntMin,
    IntMax,
    FloatMin,
    FloatMax,
    StrToLowercase,
    StrToUppercase,
    StrIsAlphanumeric,
    OptionUnwrapOrElse,
    ResultUnwrapOrElse,
    BytesSha256,
    StrSha256,
    BytesToHex,
    StrFromHex,
    BytesCtEq,
    StrCtEq,
    /// L29 (lang/src/conv.rs). `unwrap` and `expect` are checked to be in tests only.
    IntCheckedAdd,
    IntCheckedSub,
    IntCheckedMul,
    IntPow,
    IntAbs,
    IntBitAnd,
    IntBitOr,
    IntBitXor,
    IntShl,
    IntShr,
    StrUrlDecode,
    StrFormDecode,
    StrUrlEncode,
    IntIsoUtc,
    StrParseIsoUtc,
    OptionUnwrap,
    OptionExpect,
    ResultUnwrap,
    ResultExpect,
    /// L31a. `SqlValue`'s accessors; `Json::obj()` is a `Variant` of a `MapNew`.
    SqlAsInt,
    SqlAsFloat,
    SqlAsStr,
    SqlAsBytes,
    SqlIsNull,
    JsonWith,
    JsonGetStr,
    JsonGetInt,
    JsonGetFloat,
    JsonGetBool,
    JsonGetList,
    /// `to_str` on a capability error enum (lang/src/conv.rs's texts).
    IoErrToStr,
    HttpErrToStr,
    WebErrToStr,
    KvErrToStr,
    DbErrToStr,
    /// L31b (lang/src/conv.rs).
    StrPadStart,
    BytesToBase64,
    BytesToBase64Url,
    StrFromBase64,
    StrFromBase64Url,
    /// L35: `resp.header(name)` as this on `resp.headers` (`List<Str>` of `name: value`), with
    /// `name` the argument.
    HeadersGet,
    /// L35: `req.header(name)` as this on `name`, with the arguments `req.header_names()` and
    /// `req.header_values()`.
    IncomingHeader,
    /// L39 (lang/src/conv.rs). `unwrap_err` is checked to be in tests only, as `unwrap`.
    IntCheckedPow,
    IntCmp,
    StrCmp,
    StrRepeat,
    BytesFindAny,
    /// P21 (lang/src/conv.rs `find_from`).
    BytesFindFrom,
    ResultUnwrapErr,
    /// L46 (lang/src/conv.rs). `StrByteAt` is `b[i]` on the `Str`'s bytes.
    BytesUtf8ValidUpTo,
    IntToBeBytes,
    BytesBeInt,
    BytesReverse,
    StrByteAt,
    /// L63 (lang/src/conv.rs).
    IntToLeBytes,
    BytesLeInt,
    /// L66 (lang/src/conv.rs `crc32`).
    BytesCrc32,
    /// L48 (lang/src/conv.rs).
    IntWithin,
    StrIntoAlphabet,
    /// L64 (lang/src/conv.rs `list_repeat_len`).
    ListRepeat,
    /// L55 (lang/src/digest.rs `Sha256`). `Sha256::new()` is this on `()`; a `Sha256` value
    /// is a struct whose one field, a `Bytes`, is the state as `digest::Sha256::to_bytes` gives it.
    Sha256New,
    Sha256Update,
    Sha256Finish,
    /// P18: `text.decode_data(k)`, the value of the expression's type whose slot is slot `k` of
    /// `text`, in `prop::data_entry`'s layout (`prop::decode`; the runtime's `rt_decode`). Made
    /// only by `data_entry`: no method names it.
    StrDecodeData,
}

/// Every built-in method that changes its receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mut {
    ListPush,
    ListSort,
    ListPop,
    BytesPush,
    MapInsert,
    MapRemove,
    /// `sort_by` and `sort_by_key` take a function value, their one argument (lang/src/sort.rs).
    ListSortBy,
    ListSortByKey,
    ListReverse,
    BytesExtend,
    /// `b.extend_back(dist, n)`: `n` bytes appended, each the byte `dist` before it (L65).
    BytesExtendBack,
    /// `xs.extend(ys)`: `ys`'s elements appended in order (L42).
    ListExtend,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    pub pat: Pat,
    pub body: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pat {
    Wild,
    Bind(LocalId),
    Int(i64),
    Str(String),
    Bool(bool),
    /// A variant of the matched value's enum, with a pattern for each payload field.
    Variant(u32, Vec<Pat>),
    /// Alternatives tried left to right; each binds the same locals.
    Or(Vec<Pat>),
}
