# Function values that take capabilities (PROP-FV)

Proposal, 2026-12-03, for the maintainer (a change to rule 1 and the report's grammar is a one-way door). Pinned as L53 in [lang-todo.md](../lang-todo.md); option (a) taken (open_questions 740) and landed as L53 (rows 758-765 record where the implementation departs from the tables below). Evidence: libs/FRICTION.md rows 15, 34, 36, 46, 85 (LIB13); roadmap "Order of work" item 2.

## The problem

A library cannot accept behaviour that uses a capability. Rule 1 refuses both shapes, and the hint of one points at the other (row 36):

```
retry(|| api.get("/x"))                    error: closure captures capability `api`
fn retry(op: fn(Http) -> R, api: Http)     error: function values cannot take or return capabilities
```

What libraries and apps do instead:

| Need | Today | Cost |
|---|---|---|
| retry a call (row 34) | `retry::failed` protocol: the caller writes the loop, retry answers `Retry`/`Stop` | ~15 lines per caller; retry's README leads with it |
| retry inside a library (row 85) | httpjson: `get_retrying`, `follow_links_retrying`, `follow_cursor_retrying`, one copy per verb | 3 copies; a caller wanting another verb retried rewrites the loop |
| middleware with authority (rows 15, 46) | router: `before`/`after` lists of capability-free functions; auth is a named call the app repeats in each protected branch | forgetting one branch leaves a route open; only a test notices (F1.3's last mutant) |
| route tables (kio-web) | `Route<Act>` with an action enum; `handle` matches `m.action` and calls named functions with `env.db`, `env.clock`, .. | fine; the enum is the dispatch, and each handler's line is its own |

The question: how can a library take "this call, with authority the caller already has" while the report stays exact (which function may call which method on which grant) and the checker's guarantees hold?

## What must survive

| Constraint | Today | Must still hold |
|---|---|---|
| A function's authority is read off its signature; the report is per leaf, per method | `twice : api send *` would be the most it could say | the library's line says what it adds on its own; the caller's line is exact |
| No ambient authority: a function gains nothing it was not passed | a `fn` value carries none | a library can invoke what it is handed, never choose a method it was not given |
| Entry lines are complete | the host fences every call against `main`'s (or a test's) line | the same, with nothing unresolved on an entry line |
| No capability escapes into storage | a capability is a parameter; `init`'s value holds no capability or function | the same, for anything that carries one |
| Lowering erases the construct | capability structs flatten; closures lift to functions | no new IR, runtime or host code |
| Review machinery follows a grant parameter to parameter (`users`, reach, mutants, `--base`) | | follows it through the new construct |

## Options

### (a) Capability-typed function types, parameters only

A `fn` type may name capability types among its parameters. A value of such a type is a named function, a closure written as the argument, or the enclosing function's own parameter of that type; it can be called or passed on, nothing else. The callee hands the capability in.

```
// libs/retry
pub fn attempt<T>(op: fn(Http) -> Result<T, HttpErr>, api: Http, p: Policy, clock: Clock, rng: Rng) -> Result<T, Str> {
  let mut st = start(clock);
  loop {
    let err = match op(api) { Ok(v) => return Ok(v), Err(e) => e };
    match failed(p, st, err, retryable_http, clock, rng) { Next::Retry(n) => st = n, Next::Stop(w, _) => return Err(..) }
  }
}
// an app
fn fetch(api: Http, clock: Clock, rng: Rng) -> Result<Str, Str> {
  retry::attempt(|a| a.get("/x"), api, retry::policy(), clock, rng)
}
```

Report (`via op`: what the function passed for `op` does with it):

```
retry::attempt : api via op, clock now_ms sleep_ms, rng int
fetch          : api get, clock now_ms sleep_ms, rng int
main           : api get, ..
```

A reviewer reads two things: retry adds no operation on `api` of its own, and `fetch`'s GET is the only thing retry can repeat. Both come from the checker, and the host fences `main`'s resolved line as today.

| Can go wrong | Answer |
|---|---|
| escape into storage | such a value is a parameter only: no local, field, payload, list, return, type argument or `init` value holds one (as a capability) |
| reach hidden behind a call through a value | the only expressions of the type are a function name, a closure literal in argument position, or a pass-through parameter, so every call `op(..)` resolves at the callers to a known body; no `*` |
| `init` | may use one (`retry::attempt(load, conf, ..)`); its value cannot hold one (existing rule) |
| `--listen` | nothing outlives a request; nothing changes |
| tests | a test's parameters are grants or generated data, so none takes one; a test body passes closures to library functions under the fake host as any caller does |
| mutants, `users`, `--base` | the report of the mutated program is recomputed as today; grant-follow gains one edge kind (`via`); entry and grant lines keep their format |
| codegen | a capability is an `i32` handle, passed to a lifted closure or through `call_indirect` like an `Int`; C9a left capabilities out ("C4"), so a compiled test is part of Done |

Cost: checker ~150 lines (type position, argument forms, closure capability parameters); report ~80 lines (function arguments on call edges, a `$op` token substituted per edge as P7c substitutes verbs); lowering 0-20 (a capability struct in a `fn` type flattens as in a signature); runtime 0; fuel: a function-value call (~10 ns). Migration: additive; no program that checks today changes meaning. Libraries adopt where it reads better (below).

Limit: a route table `List<Route<fn(Db, Request) -> Response>>` stays refused (storage). Handlers stay an enum, as kio-web does; guards become one call the router makes (`dispatch_as(routes, r, tokens, authorize)`), which closes row 46.

### (b) Closures capturing capabilities, the captured set in the type

`fn[api: Http](Str) -> R`, or an effect annotation `fn(Str) -> R uses api.get`. Two readings of the report:

- **b1, attributed to the definition site only.** `fetch : api get`; `retry::attempt : none`, though it performs the call. The library's line omits what it can invoke, and anything holding the closure (a struct, a list, a deeper helper) acts with authority the report shows nowhere. A reviewer asking "can `render` write the store?" reads no and is wrong.
- **b2, methods in the type.** `fn[Kv: get set](Request) -> Response` can be stored, and every holder's line shows `h.kv get set`. Exact and sound, and it allows a route table of handlers. It is an effect system: inference for closure literals, subtyping (fewer effects where more are allowed), unions over lists, annotations on every struct that holds one; `*` reappears wherever a type says `Kv` without methods. Checker cost in the thousands of lines; a second notation for authority beside signatures.

Escape: a closure holding a capability is a stored capability; b2 keeps the report true about it, b1 does not. `init`'s rule keeps it inside a request either way. Migration: b2 changes what a `fn` type means wherever one appears.

### (c) Generic capability parameters

`fn attempt<C: Cap>(op: fn(C) -> R, c: C, ..)`: retry over any capability. Breaks "a type parameter is never a capability" for one bound, monomorphizes per capability type (as generics do), and each instance's line has (a)'s shape (`attempt<Db> : c via op`). Adds nothing (a) needs for the frictions seen; a later extension of (a) if a library wants to be capability-agnostic.

### (d) Defunctionalized enums plus a capability struct, made ergonomic

The library cannot run user code, so the loop stays with the caller (retry's protocol) or the dispatch stays with the app (kio-web's `Act`). Making it shorter needs a macro or generators; kio has neither. Rows 34 and 85 stay open; row 46 is answered by kio-web's `protected` flag, with the app computing `authorized` itself.

### (e) Others

| Option | Verdict |
|---|---|
| attenuated capabilities: `api.only("GET", "/x")` returns a narrowed `Http` the library calls | a caps.wit change per capability kind; covers retry's HTTP case, not "behaviour" (parse the reply, decide retryable); exact for the host, invisible to the report's per-function lines |
| block arguments, `retry::with(p, clock, rng) { api.get("/x") }` | sugar over (a)'s closure argument; worth nothing until (a) exists |
| traits / interfaces | a large feature; row 133 is the only other demand |

### Comparison

| | report exact | library line honest | storage of handlers | checker cost | one-way door |
|---|---|---|---|---|---|
| (a) | yes, no `*` | `via op` | no | small | rule 1 relaxed for parameters; `via` in the grammar |
| (b1) | caller yes, holders no | no | yes | small | closures may hold authority |
| (b2) | yes | yes | yes | large | effect types |
| (c) | as (a) | as (a) | no | small + bound | type parameters may be capabilities |
| (d) | yes | yes | n/a | none | none; frictions stay |

## Recommendation: (a)

It keeps rule 1's shape (what carries authority is a parameter, received, passed whole or used, never stored), its explanation stays one sentence, and it resolves rows 15, 34, 36, 46 and 85 with an exact report. (b2) remains open behind it if an application needs a table of capability-taking handlers: (a)'s values would be the (b2) type's parameter-only special case.

### Rules

**Types.** A *capability-taking `fn` type* is `fn(P1, .., Pn) -> R` where some `Pi` is a capability type or a capability struct, no `Pi` is itself a `fn` type taking one, and `R` holds no capability and no `fn` type taking one. It may be only the whole type of a parameter of a named function (not `main`, not `init`, not a test) or of a closure (from the expected type). Anywhere else (a local's type, a field, a payload, `List`, `Option`, `Map`, `Result`, a return type, a type argument, `init`'s value) it is refused.

**Values.** An expression of such a type is exactly one of: the name of a function whose signature matches (a generic one with its types fixed); a closure literal written as the argument; the enclosing function's own parameter of that type, passed whole. Nothing else has the type (`if c { f } else { g }`, a `match`, a local). A closure's capability parameters are its own leaves; it still captures no capability and no capability-taking parameter.

**Operations.** Call it, `op(args)`, every capability argument a leaf of the caller as for any call; pass it whole as an argument of the same type. No `==`, no display, no `(e)(x)` on anything but the parameter name.

**Report.** The callee's own line: for each leaf `d` it passes to a capability-taking parameter `op` in a call `op(.., d, ..)`, `d via op`, after `d`'s methods. A caller's line at `g(.., h, ..)`: `h`'s methods on the parameter position `g` binds `d` to, charged to the caller's leaf bound through `g`'s map; `h` a closure: the lifted closure's uses; `h` a pass-through parameter `op2`: `via op2` on the caller's line, resolved at its callers in turn. Verbs follow P7c: `op(api, "POST", ..)` is `h`'s fixed `Str` parameter. Entry lines (`main`, `init`, a test) carry no `via`: their functions take none. `kio check --base`, `kio review`'s grant lines, `users` and reach follow `via` edges. `via` is no capability's method (capgen checks). Reach: a function named as an argument is reached, as today.

**Lowering.** The closure lifts as today, its capability parameters `i32` handles; a capability struct parameter in a `fn` type flattens to its fields in the lifted function and at each call; `op(..)` is a `CallValue`. No new IR.

### Diagnostics

| Case | Message (at the span) | Hint |
|---|---|---|
| closure captures a capability where the expected type takes one | ``closure captures capability `api` `` | ``take it as the closure's parameter: `\|api\| api.get(..)`, and pass `api` beside it`` (row 36's dead end fixed) |
| closure captures a capability, no expected type | today's message | today's hint |
| ``let f = get_x;``, ``let f = op;``, `[op]`, `Some(op)`, a field, a return | ``a function taking a capability is a value only as an argument`` | ``pass `op` where a `fn(Http, ..)` parameter is, or call it`` |
| `fn(fn(Http))`, `fn() -> fn(Http)` | ``a `fn` type taking a capability may be only a parameter's type`` | ``capabilities, and the functions that take them, are parameters only (rule 1)`` |
| `fn(..) -> Dir`, `fn() -> Option<Dir>` | ``function values cannot return capabilities`` | ``return data; the caller keeps the capability`` |
| `T = fn(Http) -> Str` (`apply(op, ..)`, `Route<fn(Db, ..)>`) | ``\`T\` cannot be `fn(Http) -> Str`: it takes a capability`` | ``take the function as a parameter of its own type`` |
| closure captures `op` | ``closure captures `op`, which takes a capability`` | ``give the closure a parameter of `op`'s type and pass `op` to it, or call `op` outside the closure`` |
| argument that is not a name, a closure or a pass-through | ``this argument must be a named function, a closure or the parameter `op` itself`` | ``the report resolves `via op` at each call; write the choice as two calls`` |
| a test, `main` or `init` parameter of the type | ``test `t` takes `op: fn(Http) -> Str`: a test's parameters are capabilities or data`` | ``call the function in the test's body`` |
| `op == op`, `op.to_str()` | ``functions have no equality`` (today) | |

### Interactions

| | |
|---|---|
| host | unchanged: binds grants, fences each call against the entry's resolved line, logs the handle's call |
| `init` | may call a library with one; its value holds none (rule 3 text unchanged) |
| `--listen` | per request as today; nothing carries across |
| tests, fake host | a test passes closures to libraries; `kio test`'s grants are per test parameter, unchanged |
| mutants | sites inside a closure literal are the enclosing function's text; a dropped `op(api)` in a library is a mutant a library test must kill |
| LIB10 library report | ``attempt : api via op, ..`` says the library adds nothing on `api` |
| upgrading.md | hints changed for the two refusals; no checked program changes |

### Libraries after (a)

| Library | Change | Line |
|---|---|---|
| retry | `attempt<T>(op, api, p, clock, rng)`; README leads with it, the `failed` protocol stays for callers that need the state | `attempt : api via op, clock now_ms sleep_ms, rng int` |
| httpjson | `retrying<T>(op: fn(Http, Client, Str) -> Result<T, Error>, api, c, path, p, clock, rng)`; the three `*_retrying` become one-line wrappers (kept for vendored callers) | `retrying : api via op, ..` |
| router | `dispatch_as<A>(routes, r, tokens: Kv, authorize: fn(Kv, Request) -> Result<(), Response>)`: the router calls the guard for marked routes, so no branch can forget it (row 46); "around" middleware as `around(r, tokens, next: fn(Kv, Request) -> Response)` (row 15) | `dispatch_as : tokens via authorize` |
| session, csrf | none needed; both take the `Kv`/`Hmac` directly and return data | |
| kio-web | board and shortlinks: `web::protected` keeps the marker; the guard moves from `handle` into `dispatch_as`'s argument | the apps' lines unchanged |

### Not in this proposal

(c)'s `Cap` bound (taken later: "Guards whose capabilities the caller chooses", below); (b2)'s stored handlers; attenuated capabilities (a caps.wit question); block-argument syntax.

## Guards whose capabilities the caller chooses (rows 221, 222; 2026-12-04)

Option (c) below taken on recommendation (open_questions 900); landed as L57 ([lang-todo.md](../lang-todo.md); rows 909-912 record where it departs from the tables below); LIB67 (router `dispatch_as`, `around`) and LIB68 (kio-web board's form-token check is the router's guard; [product-todo.md](../product-todo.md)) done.

### Where it stood (before L57)

`router::dispatch_as`'s guard is `fn(Kv, Request) -> Result<(), Response>`: L53 fixed one capability type (open_questions 765). kio-web's two guards need others:

| App | The guard needs | Today (LIB64, `dispatch_checked`) | Report today |
|---|---|---|---|
| shortlinks | `jwt::verify(key: Hmac, clock: Clock, ..)`, then role `admin` | `handle` calls `caller(key, clock, s, r)` on every request; `matched` passes a closure over the `Option<Caller>` | `site::caller : key verify, clock now_ms`; no line for the guard |
| board | the site's Origin and a live session (`session::load`: `Kv`, `Clock`), then the form token (`csrf::check`: `Hmac`, `Clock`) | the session is loaded before routing; the closure over `Loaded` checks Origin and liveness; the form token is `guard(env.csrf, env.clock, ..)`, called by hand in `serve` after the `/login` branch | `site::guard : key verify, clock now_ms`; no line for the guard |

LIB63's misreport (`dispatch_as : tokens via authorize` with the `Kv` unused) went with LIB64. What is left:

- the router's rule "a `protected` route is answered only if its guard passes" covers only checks that need no capability; board's form-token check, the one a new POST route most needs, is a hand call in `serve` (row 46's shape, once per app);
- the report shows that check's authority on a helper, not as the guard's.

Two findings bound what any option buys:

- Both apps need the computed data on routes that are not protected: shortlinks' caller picks the rate-limit bucket and the access log's client on every route; board's session renders every page and names the log's client. So `caller` and `session::load` run before routing in every option. Only board's form-token check (`Hmac`, `Clock`, protected POSTs only) is a guard whose capabilities the router cannot name today.
- `router::Matched` already carries `protected`, so an app can guard in its own code with no change anywhere (option g).

### Options

**(c) A generic capability parameter, `C: Cap`, monomorphized.** `Cap` joins `Eq` and `Ord` as a bound on a function's type parameter. A `C` is a capability in every respect of rule 1, and opaque: received as a parameter, passed whole (to a `C` parameter of a generic, or into a `fn(.., C, ..)` value's call), nothing else. The caller fixes it to a capability type or a capability struct.

```
// router, before
pub fn dispatch_as<A>(routes: List<Route<A>>, r: Request, tokens: Kv, authorize: fn(Kv, Request) -> Result<(), Response>) -> Result<Matched<A>, Response>
pub fn around(s: Stack, r: Request, tokens: Kv, next: fn(Kv, Request) -> Response) -> Response
// router, after
pub fn dispatch_as<A, C: Cap>(routes: List<Route<A>>, r: Request, caps: C, authorize: fn(C, Request) -> Result<(), Response>) -> Result<Matched<A>, Response>
pub fn around<C: Cap>(s: Stack, r: Request, caps: C, next: fn(C, Request) -> Response) -> Response

// board, after: the form-token check moves into the router's guard
pub struct Csrf { key: Hmac, clock: Clock }
fn post_guard(c: Csrf, st: Startup, loaded: session::Loaded, r: router::Request) -> Result<(), router::Response> {
  live_session(st, loaded, r)?;
  let session::Loaded::Live(x) = loaded else { return Err(fail(st, 403, "no session: load the form first")); };
  let f = if r.body.len() == 0 { [] } else { router::form(r)? };
  csrf::check(c.key, x.id, csrf::submitted(r, f).unwrap_or(""), c.clock.now_ms(), st.s.csrf_max_age_s * 1000).map_err(|e| refused(st, e))
}
pub fn matched(table: List<router::Route<Act>>, r: router::Request, st: Startup, loaded: session::Loaded, c: Csrf) -> Result<router::Matched<Act>, router::Response> {
  router::dispatch_as(table, r, c, |g: Csrf, q: router::Request| post_guard(g, st, loaded, q))
}
// handle: matched(routes(), r2, st, loaded, Csrf { key: env.csrf, clock: env.clock })
// serve:  `guard(env.csrf, env.clock, st, loaded, r)?` becomes `posted(loaded, r)?` (pure: session and fields)

// shortlinks: unchanged (`dispatch_checked`); its caller is needed on every route. Possible, not taken:
router::dispatch_as(table, r, Verifier { key: key, clock: clock }, |v: Verifier, q: router::Request| admin_only(v, s, q))
```

```
router::dispatch_as : caps via authorize          (router/authority.txt; was `tokens via authorize`)
router::around      : caps via next
site::matched       : c.key verify, c.clock now_ms (board; new: today no capability)
site::post_guard    : c.key verify, c.clock now_ms (board; `site::guard : key verify, clock now_ms` goes)
main, site::handle, site::serve: unchanged in both apps
site::admin_only    : v.key verify, v.clock now_ms (shortlinks, only if it moved)
```

Checker: the rules and diagnostics below. Door: rule 1's "a type parameter is never a capability" gains "unless declared `Cap`", which programs then rely on. Cost: checker ~150 lines (bound, positions, operations, instantiation, a capability struct literal as a `C` argument), report ~50 (a `C` parameter is one leaf; at a call edge the instance's type argument makes it a capability or a capability struct, then L53's maps apply), lowering 0-20 (an instance substitutes `C`, then flattens a struct as any signature), interpreter 0 (it runs the lowered IR), codegen and host 0. Existing `dispatch_as(routes, r, tokens, ..)` calls keep checking (`C` = `Kv`).

**(B) A capability bundle as a type argument, no bound.** A capability struct may fix any type parameter: `dispatch_as<A, G>(.., caps: G, authorize: fn(G, Request) -> ..)`. The generic body sees `G` as a plain type, so rule 1 must be checked another way:

- B1, per instance: each instance's body is checked again under rule 1 (C++ templates). A library with `let keep = caps;` checks clean alone; the error appears when an app instantiates it, at the library's span. A new checking pass over instances; messages point into code the caller did not write.
- B2, eligibility inferred: `G` may be a capability struct when the body only passes `G` values whole. A library edit that stores `caps` silently makes `G` ineligible and breaks every caller; the signature no longer says what a caller may pass.

Both restrict `G` to structs, so a single capability is wrapped (`Tokens { kv: tokens }`) and today's `dispatch_as(routes, r, tokens, ..)` breaks. Report lines as (c). Door: any type parameter may be a capability struct, undeclared. Cost: (c)'s plus a per-instance pass (B1) or an inference over bodies (B2).

**(keep) Today's workaround, the docs fixed.** Router unchanged. README "Which guard" and the apps' comments say: a guard whose capability work every route needs is computed first and captured as data; read the pre-computation's line (`site::caller`), and the guard is pure. Report lines as today (above). Checker, door: none. Cost: docs. Board's form-token check stays a hand call in `serve`.

**(f) Fixed arities in the router.** `dispatch_as2<A>(routes, r, a: Hmac, b: Clock, authorize: fn(Hmac, Clock, Request) -> Result<(), Response>)`; board `router::dispatch_as2(table, r, env.csrf, env.clock, |k: Hmac, c: Clock, q: router::Request| post_guard(k, c, st, loaded, q))`. Report `router::dispatch_as2 : a via authorize, b via authorize`, `site::post_guard : key verify, clock now_ms`. Checker, door: none. Cost: one router function per combination (13 capability types); each new app's combination is a router release.

**(g) The app guards over `Matched.protected`.** No change anywhere:

```
pub fn matched(key: Hmac, clock: Clock, table: List<router::Route<Act>>, r: router::Request, st: Startup, loaded: session::Loaded) -> Result<router::Matched<Act>, router::Response> {
  let m = router::route(table, r)?;
  if m.protected { post_guard(key, clock, st, loaded, r)?; }
  Ok(m)
}
```

Report `site::matched : key verify, clock now_ms`, `site::post_guard : key verify, clock now_ms`. Checker, door: none. Cost: two lines per app; the rule "protected means guarded" lives in each app's `matched`, and each app's tests must kill the mutant that drops the `if` (both apps have that test since LIB63).

Not options: attenuated capabilities (a caps.wit change per kind, "Not in this proposal"); a guard result type (row 222's second idea, `Result<S, Response>` out of `dispatch_as`): orthogonal, it changes `dispatch_as`'s return for every caller, and board's `posted` re-parses a form of at most 32 KB, pure.

| | report exact | "protected means guarded" enforced by | board's form token | checker | interp / codegen | one-way door |
|---|---|---|---|---|---|---|
| (c) | yes, `caps via authorize` | router (its tests, mutants) | in the router's guard | ~150 + report ~50 | 0 / 0 (instances exist) | `T: Cap` |
| (B1) | yes | router | in the router's guard | (c) + per-instance pass | 0 / 0 | struct type arguments, undeclared |
| (B2) | yes | router | in the router's guard | (c) + inference | 0 / 0 | the same, inferred |
| (keep) | yes; the guard shows nothing | router, for capability-free checks only | hand call in `serve` | 0 | 0 / 0 | none |
| (f) | yes | router, for named arities | in the router's guard | 0 | 0 / 0 | none (an API per arity) |
| (g) | yes | each app's `matched` | in the app's `matched` | 0 | 0 / 0 | none |

### Recommendation: (c)

L53 put "a protected route is answered only if its guard passes" in the router so no app can forget it (row 46), then fixed the guard's capability to `Kv`, and both real guards fell out of that guarantee (rows 221, 222; open_questions 765 named this undo). (c) puts them back with nothing new in the report's grammar or the lowered program: `caps via authorize` is L53's `via`, the instance is a generic copy lowering already makes, and the checker's work is rule 1 applied to one more kind of parameter. The bound is declared, so the library's signature says what a caller may pass and the library's own check catches a body that would store it (B1 and B2 do neither). The same change makes `around` and, when a library asks, retry's `attempt` capability-agnostic, where (f) and (g) answer the router only. The gain for today's apps is narrow, and said plainly: board's form-token check moves into the router's guard; shortlinks stays on `dispatch_checked`, since its caller is needed on every route. (g) is available now, with no change, to any app that prefers it; it is the fallback if (c) is reversed.

### Rules for (c)

**Declaring.** `C: Cap` on a function's type parameter only, never with another bound; not on `main`, `init` or a test (none is generic). `Cap` holds for a capability type and a capability struct, nothing else.

**Inside the body.** A parameter `c: C` is a capability parameter: called with no method, read for no field, bound to no local, captured by no closure, compared and displayed never. It is passed whole: to a parameter of type `C` (or of a generic's `D: Cap`, fixed to `C`), or as an argument of a call `op(.., c, ..)` of a `fn(.., C, ..)` parameter. `C` may be the whole type of a parameter, and a parameter type of a capability-taking `fn` type (L53's rules apply to it); anywhere else (a local, field, payload, `List<C>`, `Option<C>`, a return, a type argument of an unbounded or `Eq`/`Ord` parameter) it is refused.

**At a call.** `C` is inferred from its argument, or written (`::<Kv>`). The argument is a capability parameter, a capability struct's field (`env.csrf`), a capability struct parameter passed whole, or a capability struct literal written as the argument (`Csrf { key: env.csrf, clock: env.clock }`): rule 1's literal rule, with `C` as the parameter's type. Each distinct `C` is one instance (at most 64, as for any generic).

**Report.** A `C` parameter is one leaf; a generic's line is the same for every instance (`dispatch_as : caps via authorize`). At a call edge the instance's `C` makes the argument a leaf or a struct of leaves, mapped to the caller's leaves as for a concrete parameter; `via` resolves as L53. Contracts: a function with a `C` parameter is not pure.

**Lowering.** Each instance substitutes `C`; a capability struct `C` flattens to its fields in the instance's signature and its `fn` types (L53's `Ids::flat`). No new IR, runtime or host code.

| Case | Message (at the span) | Hint |
|---|---|---|
| `struct Box<C: Cap>`, `enum E<C: Cap>` | ``` `Cap` bounds only a function's type parameter ``` | ``a struct of capabilities is a capability struct: `struct Guard { key: Hmac }`, built as the argument`` |
| `C: Cap + Eq` | ``a `Cap` type parameter takes no other bound`` | `capabilities have no equality or order` |
| `T: Clone` (parse) | ``only `Eq`, `Ord` and `Cap` bounds exist`` | today's |
| `caps.get(k)`, `caps.key` | ``` `caps` has type `C`, a capability `dispatch_as` does not know: no methods or fields ``` | ``pass `caps` to a function that takes `C`, such as `authorize`; the caller's function chooses the calls`` |
| `let x = caps;`, `[caps]`, `Some(caps)`, a closure capturing `caps`, `caps == caps` | rule 1's messages for a capability (``capability `caps` bound to local `x` ``, ..) | rule 1's hints |
| `List<C>`, a field, a local's type, `-> C`, `Option<C>` | ``` `C` is a capability (`C: Cap`): it may be only a parameter's type ``` | `capabilities are parameters only (rule 1)` |
| `id(caps)` with `id<T>` unbounded | ``` `T` cannot be `C`: capabilities are parameters only ``` | ``declare `T: Cap` on `id` if it only passes `T` on`` |
| `dispatch_as(t, r, 5, ..)` | ``` `Int` is not `Cap`: `router::dispatch_as` needs `C: Cap` ``` | ``pass a granted capability, or a capability struct written as the argument: `Guard { key: key, clock: clock }` `` |
| `keep(d)` with `keep<T>` unbounded, `d: Dir` | today's ``` `T` cannot be `Dir`: capabilities are parameters only ``` | today's, plus ``; or declare `T: Cap` on `keep` if it only passes `T` on`` |
| `#[requires(..)]` on `f<C: Cap>(c: C, ..)` | ``a contract goes on a pure function: `f` takes `c: C` `` | today's |
