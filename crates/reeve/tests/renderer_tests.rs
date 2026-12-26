//! Every renderer has a hostile test that calls it (GRA-882, widened by GRA-1002).
//!
//! **What a renderer is here.** A function under `src` that is not `async`, not in a `#[cfg(test)]` item and returns
//! text: `String`, `Option<String>`, `Vec<String>`, `Result<String, _>` (`anyhow::Result<String>` too), a tuple
//! holding a `String` (`(String, String)`) or a `Cow<str>`, each by its standard path too (`std::string::String`).
//! Any visibility, private included, as a free function or a method in an `impl` block. Every module outside `OUT_OF_REACH` counts, the command modules (`commands/*.rs`)
//! included. Each is known by its module-qualified name (`render::story_row`, `commands::auth::connection_line`,
//! `commands::decision::server_error`), so two functions with one name are two renderers. It checks every such
//! function, not only those that take a protocol DTO: telling server text from the CLI's own by tokens would be a
//! guess. One that prints no server text is on `EXEMPT` with the reason.
//!
//! **What counts as its test.** A renderer is tested only when the render argument (the last one) of a call to
//! `hostile::assert_one_line` or `hostile::assert_no_stored_text`, which make every string of the input hostile, is
//! the renderer itself (`assert_one_line(&s, &paths, story)`) or is a closure that calls it with one of the closure's
//! parameters among the call's arguments (`|s| story_row(s, now)`; not `|v| { harmless("x"); shown(v) }` for
//! `harmless`). Naming it anywhere else in the test, or in the closure without such a call, counts for nothing; so
//! does a method call (`x.render()`), which the tokens cannot resolve. The helper's call itself counts only when it
//! resolves to `crate::hostile`'s check (by path, import or alias), never a method or another module's function of
//! that name. A call resolves as the compiler would for the usual shapes: a path from `crate`, `self`, `super` or
//! `Self` (the `impl` block's type); else a name a `use` in the calling function brings in, then one defined in the
//! calling module, then one the module's explicit `use` brings in (by name or alias), then one a glob brings in
//! (`use super::*` reaches the parent's own imports); explicit before glob in each scope, and a function's `use` is
//! in scope in that function only. A one-segment name bound in the same body (a `let`, a closure's or the function's
//! parameter, a pattern's binding in an `if let`, a `match` arm or a `for`) is a variable, not a function, wherever in
//! that body it is bound, whether called or handed over whole. Nothing is credited by a name alone, so `shared` in
//! two modules is two renderers, each needing a call of its own. A tested renderer's own calls are followed
//! (`self.f(…)` too, and a function handed on, `.map(story_row)`): a private helper it calls is tested through it.
//! Hostile calls are read from every function body under `src`, an `#[ignore]`d or platform-gated test included.
//!
//! **Credit follows calls, not data.** The check proves that a hostile test reaches a renderer, not that the renderer
//! saw the hostile values: a renderer called (directly or through a tested one) with other input, or on a branch the
//! fixture never takes, counts as tested. Whether the fixture drives every branch is the test's job, and a review's.
//!
//! **Out of reach, stated.** `OUT_OF_REACH` names the files not read for renderers, each with its reason: the TUI
//! (`src/tui/`, whose ratatui cells drop control characters; lore/knowledge/general/architecture.md says what that
//! leaves), `jira/` (it builds the items an import sends; its warnings reach the terminal only through
//! `render::import_report`, which prints each through `line`), the hostile helper and `main.rs`. `async` functions
//! are commands, not renderers: what one prints goes through `terminal::out`'s guard. Nor are these, by this
//! definition: text built inline in a function that returns something else (a command's `Outcome`), a function
//! returning borrowed text (`&str`), a tuple without a `String`, `Display` impls, a trait's default methods and a
//! `fn` item nested in another function's body. A command's text belongs in a function of its own.
#[path = "rust_source/mod.rs"]
mod rust_source;
use rust_source::{Tok, rust_files, tokens};
use std::collections::BTreeSet;
use std::path::Path;

/// The hostile helper's two checks.
const HOSTILE: [&str; 2] = ["assert_one_line", "assert_no_stored_text"];

/// Renderers that need no hostile test, by qualified name, each with the reason.
const EXEMPT: &[(&str, &str)] = &[
    ("urgency::marks", "formats a number only"),
    (
        "relations::not_a_blocker",
        "formats enums and keys only (a key is grammar the client checked); it is given no stored text",
    ),
    (
        "render::import_report",
        "its Report is the CLI's own type, not a DTO the hostile helper can deserialise; \
         its test `a_jira_value_cannot_start_a_row_of_its_own` in commands/import.rs is hand-rolled",
    ),
    (
        "browser::argv",
        "the command line that opens a URL in the browser: it is run, not printed",
    ),
    (
        "cli_version::current",
        "the CLI's own version, from its build (or a debug override checked by `is_cli_version`)",
    ),
    (
        "cli_version::notice",
        "two CLI versions, each accepted only if `is_cli_version` passes it, in the CLI's own words",
    ),
    (
        "cli_version::setting",
        "reads an environment variable; prints nothing",
    ),
    (
        "cli_version::offered_in",
        "reads the offered version from a header, dropped unless `is_cli_version` passes it; prints nothing",
    ),
    (
        "cli_version::offered",
        "the version `offered_in` accepted: `is_cli_version` admits only 40 lowercase hex digits",
    ),
    (
        "cli_version::Offered::get",
        "the version `offered_in` accepted: `is_cli_version` admits only 40 lowercase hex digits",
    ),
    (
        "client::header",
        "a response header's value (Retry-After, Content-Type); the Content-Type is printed in commands/attachment.rs \
         with `{:?}`, which escapes, and `to_str` admits only visible ASCII",
    ),
    (
        "config::env_nonempty",
        "reads an environment variable; prints nothing",
    ),
    (
        "git::normal_path",
        "normalises a record path `valid_record_path` already found clean",
    ),
    (
        "herdr::pane_from",
        "reads the local herdr pane from the environment; prints nothing",
    ),
    (
        "herdr::sendable_session",
        "checks a local session name before it is sent; prints nothing",
    ),
    (
        "commands::comment::base",
        "a request path from a parsed key or a number",
    ),
    (
        "commands::import::Failure::code_word",
        "an error code's wire word or a fixed word",
    ),
    ("commands::import::wire", "a protocol enum's wire word"),
    ("commands::story::wire", "a protocol enum's wire word"),
    (
        "commands::story::edit_labels",
        "the label list a PATCH sends; prints nothing",
    ),
    (
        "commands::update::expected_sum",
        "a checksum, accepted only as 64 hex digits; its errors name the CLI's own file name and a count",
    ),
    (
        "commands::update::install_line",
        "the install command for the configured server URL, the person's own setting",
    ),
    (
        "commands::update::permission_advice",
        "names the local binary's path and the configured server URL",
    ),
    ("commands::war_room::done_line", "counts in fixed words"),
    ("commands::war_room::empty_text", "counts in fixed words"),
    ("commands::war_room::note", "counts in fixed words"),
    (
        "commands::war_room::rehearsal_line",
        "counts in fixed words",
    ),
];

/// Files and directories under `src` not read for renderers, each with the reason; their hostile calls are read.
const OUT_OF_REACH: &[(&str, &str)] = &[
    (
        "tui",
        "draws ratatui widgets, which drop any grapheme with a control character as they write a cell; its tests \
         are its own",
    ),
    (
        "jira",
        "turns Jira's answer into the items an import creates, which are sent to the server; its warnings reach the \
         terminal only through `render::import_report`, which prints each through `line`",
    ),
    ("hostile.rs", "the hostile helper itself"),
    (
        "main.rs",
        "the binary's entry point, which calls lib.rs and renders nothing",
    ),
];

/// The tokens of `src` as identifiers and punctuation, lines dropped.
fn toks(src: &str) -> Vec<Tok> {
    tokens(src).into_iter().map(|(_, t)| t).collect()
}

fn ident(t: Option<&Tok>, w: &str) -> bool {
    matches!(t, Some(Tok::Ident(x)) if x == w)
}

fn punct(t: Option<&Tok>, c: char) -> bool {
    t == Some(&Tok::Punct(c))
}

fn word(t: Option<&Tok>) -> Option<&str> {
    match t {
        Some(Tok::Ident(w)) => Some(w),
        _ => None,
    }
}

/// The index just past the group that opens at `i` (`(`, `[`, `{` or `<`), counting only its own kind of bracket.
/// For `<`, a `->` inside is not a closing `>`.
fn past_group(t: &[Tok], i: usize) -> usize {
    let (open, close) = match &t[i] {
        Tok::Punct('(') => ('(', ')'),
        Tok::Punct('[') => ('[', ']'),
        Tok::Punct('{') => ('{', '}'),
        _ => ('<', '>'),
    };
    let mut depth = 0;
    let mut j = i;
    while j < t.len() {
        if t[j] == Tok::Punct(open) {
            depth += 1;
        } else if t[j] == Tok::Punct(close) && !(close == '>' && j > 0 && punct(t.get(j - 1), '-'))
        {
            depth -= 1;
            if depth == 0 {
                return j + 1;
            }
        }
        j += 1;
    }
    j
}

/// A function defined in the crate.
#[derive(Debug, Clone, PartialEq)]
struct Def {
    /// Module-qualified: `commands::link::web_links_text`; a method with its type: `<module>::<Type>::<method>`.
    path: String,
    /// Its return type spelled from its tokens (`Option<String>`; a lifetime leaves no token).
    ret: String,
    /// `async`, in a `#[cfg(test)]` item, or in a file not read for renderers.
    excluded: bool,
    /// The module it is defined in and the type of its `impl` block, to resolve the calls in its body.
    module: String,
    owner: Option<String>,
    /// Its body's scope, unique in the crate (its path and where it starts): the `use`s in its body are in it.
    scope: String,
    /// The paths its body calls or hands on as a function (`xs.iter().map(story_row)`); `self.f(…)` is `Self::f`.
    calls: Vec<Vec<String>>,
}

impl Def {
    fn is_renderer(&self) -> bool {
        !self.excluded && returns_text(&self.ret)
    }
}

/// Whether a return type, as `Def::ret` spells it, is text: owned (`String`, `Option<String>`, `Vec<String>`,
/// `Result<String, _>`), a tuple holding a `String` (`(String, String)`), or a `Cow<str>` (`Cow<'_, str>` is spelled
/// `Cow<,str>`: a lifetime leaves no token).
fn returns_text(ret: &str) -> bool {
    let ret = std_names(ret);
    let ret = ret.as_str();
    matches!(
        ret,
        "String" | "Option<String>" | "Vec<String>" | "anyhow::Result<String>"
    ) || ret.starts_with("Result<String,")
        || ret.starts_with("Result<String>")
        || (ret.starts_with('(') && ret[1..ret.len() - 1].split(',').any(|x| x == "String"))
        || (ret.contains("Cow<") && ret.ends_with("str>"))
}

/// `ret` with the standard library's paths to its text types dropped: `std::string::String` is `String`,
/// `::std::result::Result<String,E>` is `Result<String,E>` (`alloc` and `core` alike).
fn std_names(ret: &str) -> String {
    let mut out = ret.to_string();
    for krate in [
        "::std::",
        "::alloc::",
        "::core::",
        "std::",
        "alloc::",
        "core::",
    ] {
        for module in ["string::", "option::", "vec::", "result::", "borrow::"] {
            out = out.replace(&format!("{krate}{module}"), "");
        }
    }
    out
}

/// A call that may be the hostile helper's: the path it calls (it counts only when that resolves to one of `HOSTILE`
/// in `hostile`), where it is made (module, `impl` type, function scope) and its render argument's tokens.
#[derive(Debug)]
struct HostileCall {
    helper: Vec<String>,
    module: String,
    owner: Option<String>,
    scope: String,
    render: Vec<Tok>,
    /// The names bound in the test's body (`let`, closures, parameters): not functions.
    bound: BTreeSet<String>,
}

/// A name a `use` brings into a module, or into one function (`scope`, as `Def::scope` names it): `alias` stands for
/// `path` (absolute from the crate root when it starts there), or `alias` is `*` and every name under `path` is in scope.
#[derive(Debug)]
struct Use {
    module: String,
    scope: Option<String>,
    alias: String,
    path: Vec<String>,
}

#[derive(Debug, Default)]
struct Scan {
    defs: Vec<Def>,
    calls: Vec<HostileCall>,
    uses: Vec<Use>,
}

fn join(module: &str, name: &str) -> String {
    if module.is_empty() {
        name.to_string()
    } else {
        format!("{module}::{name}")
    }
}

/// The module a file under `src` is: `commands/story.rs` is `commands::story`, `commands/mod.rs` is `commands`,
/// `lib.rs` is the crate root (empty).
fn file_module(rel: &Path) -> String {
    let mut parts: Vec<String> = rel
        .iter()
        .map(|p| p.to_string_lossy().trim_end_matches(".rs").to_string())
        .collect();
    if matches!(parts.last().map(String::as_str), Some("mod" | "lib")) {
        parts.pop();
    }
    parts.join("::")
}

/// Whether the attribute group `t[i..end]` (from `[` to past `]`) is `#[cfg(test)]`.
fn is_cfg_test(t: &[Tok], i: usize, end: usize) -> bool {
    let inner = &t[i + 1..end - 1];
    inner.len() == 4
        && ident(inner.first(), "cfg")
        && punct(inner.get(1), '(')
        && ident(inner.get(2), "test")
        && punct(inner.get(3), ')')
}

/// The type an `impl` block's methods belong to: after `for` when it implements a trait, else after `impl` and its
/// generics; the last path segment before its own generics.
fn impl_owner(head: &[Tok]) -> String {
    let mut k = head
        .iter()
        .position(|x| ident(Some(x), "for"))
        .map_or(1, |p| p + 1);
    if punct(head.get(k), '<') {
        k = past_group(head, k);
    }
    let mut owner = String::new();
    while let Some(w) = word(head.get(k)) {
        owner = w.to_string();
        if punct(head.get(k + 1), ':') && punct(head.get(k + 2), ':') {
            k += 3;
        } else {
            break;
        }
    }
    owner
}

/// The index of the `{` or `;` that ends an item's head starting at `i`, stepping over `(…)` and `<…>` groups.
fn head_end(t: &[Tok], mut i: usize, end: usize) -> usize {
    while i < end && !punct(t.get(i), '{') && !punct(t.get(i), ';') {
        i = if punct(t.get(i), '<') || punct(t.get(i), '(') {
            past_group(t, i)
        } else {
            i + 1
        };
    }
    i
}

/// Walks the items of `t[i..end]` in `module` (methods qualified by `owner`), recording every function and every
/// hostile call in their bodies. `test`: the items are under `#[cfg(test)]`.
fn walk(
    t: &[Tok],
    mut i: usize,
    end: usize,
    module: &str,
    owner: Option<&str>,
    test: bool,
    out: &mut Scan,
) {
    let mut cfg_test = false;
    while i < end {
        match &t[i] {
            Tok::Punct('#') => {
                let mut j = i + 1;
                if punct(t.get(j), '!') {
                    j += 1;
                }
                if punct(t.get(j), '[') {
                    let g = past_group(t, j);
                    cfg_test |= is_cfg_test(t, j, g);
                    i = g;
                } else {
                    i += 1;
                }
            }
            Tok::Ident(w) if w == "mod" && punct(t.get(i + 2), '{') => {
                let name = word(t.get(i + 1)).unwrap_or_default();
                let g = past_group(t, i + 2);
                walk(
                    t,
                    i + 3,
                    g - 1,
                    &join(module, name),
                    None,
                    test || cfg_test,
                    out,
                );
                cfg_test = false;
                i = g;
            }
            Tok::Ident(w) if w == "impl" => {
                let b = head_end(t, i + 1, end);
                if punct(t.get(b), '{') {
                    let g = past_group(t, b);
                    let o = impl_owner(&t[i..b]);
                    walk(t, b + 1, g - 1, module, Some(&o), test || cfg_test, out);
                    i = g;
                } else {
                    i = b + 1;
                }
                cfg_test = false;
            }
            Tok::Ident(w) if matches!(w.as_str(), "trait" | "struct" | "enum" | "union") => {
                // Their bodies hold no function this check reads (a trait's default methods are out of reach).
                let b = head_end(t, i + 1, end);
                i = if punct(t.get(b), '{') {
                    past_group(t, b)
                } else {
                    b + 1
                };
                cfg_test = false;
            }
            Tok::Ident(w) if w == "fn" && word(t.get(i + 1)).is_some() => {
                let name = word(t.get(i + 1)).unwrap_or_default().to_string();
                let is_async = (i.saturating_sub(3)..i).any(|k| ident(t.get(k), "async"));
                let mut k = i + 2;
                if punct(t.get(k), '<') {
                    k = past_group(t, k);
                }
                let params = k;
                if punct(t.get(k), '(') {
                    k = past_group(t, k);
                }
                let params = params..k;
                let mut ret = String::new();
                if punct(t.get(k), '-') && punct(t.get(k + 1), '>') {
                    k += 2;
                    while k < end
                        && !punct(t.get(k), '{')
                        && !punct(t.get(k), ';')
                        && !ident(t.get(k), "where")
                    {
                        match &t[k] {
                            Tok::Ident(w) => ret.push_str(w),
                            Tok::Punct(c) => ret.push(*c),
                        }
                        k += 1;
                    }
                }
                while k < end && !punct(t.get(k), '{') && !punct(t.get(k), ';') {
                    k += 1;
                }
                let local = owner.map_or(name.clone(), |o| format!("{o}::{name}"));
                let mut bound = param_names(&t[params.clone()]);
                let body = if punct(t.get(k), '{') {
                    k..past_group(t, k)
                } else {
                    k..k + 1
                };
                bound.extend(bound_names(&t[body.clone()]));
                let scope = format!("{}@{i}", join(module, &local));
                out.defs.push(Def {
                    path: join(module, &local),
                    ret,
                    excluded: is_async || test || cfg_test,
                    module: module.to_string(),
                    owner: owner.map(str::to_string),
                    scope: scope.clone(),
                    calls: body_calls(&t[body.clone()], &bound),
                });
                cfg_test = false;
                let at = Site {
                    module,
                    owner,
                    scope: &scope,
                };
                hostile_calls(&t[body.clone()], &at, &bound, out);
                uses(&t[body.clone()], module, Some(&scope), out);
                i = body.end;
            }
            Tok::Ident(w) if w == "use" => {
                let e = head_end(t, i + 1, end);
                let e = if punct(t.get(e), '{') {
                    head_end(t, past_group(t, e), end)
                } else {
                    e
                };
                uses(&t[i..e], module, None, out);
                cfg_test = false;
                i = e + 1;
            }
            Tok::Punct(';') => {
                cfg_test = false;
                i += 1;
            }
            _ => i += 1,
        }
    }
}

fn copy(t: &Tok) -> Tok {
    match t {
        Tok::Ident(w) => Tok::Ident(w.clone()),
        Tok::Punct(c) => Tok::Punct(*c),
    }
}

/// Where a function body is: its module, its `impl` block's type and its scope (`Def::scope`).
struct Site<'a> {
    module: &'a str,
    owner: Option<&'a str>,
    scope: &'a str,
}

/// Every call in a function body that may be the hostile helper's, with its render argument (the last top-level
/// argument): a path ending in one of `HOSTILE`, or one name not bound in the body (an alias, resolved later). A
/// method call (`x.assert_one_line(…)`) is not one.
fn hostile_calls(body: &[Tok], at: &Site, bound: &BTreeSet<String>, out: &mut Scan) {
    for j in 0..body.len() {
        if word(body.get(j)).is_none()
            || punct(body.get(j.wrapping_sub(1)), '.')
            || punct(body.get(j.wrapping_sub(1)), ':')
        {
            continue;
        }
        let (helper, next) = path_at(body, j);
        let last = helper.last().map_or("", String::as_str);
        let one_name = helper.len() == 1;
        if (one_name && bound.contains(last))
            || !(one_name || HOSTILE.contains(&last))
            || !punct(body.get(next), '(')
        {
            continue;
        }
        let j = next - 1;
        let end = past_group(body, j + 1) - 1;
        let mut args: Vec<Vec<Tok>> = vec![vec![]];
        let mut depth = 0i32;
        for x in &body[j + 2..end] {
            match x {
                Tok::Punct('(' | '[' | '{') => depth += 1,
                Tok::Punct(')' | ']' | '}') => depth -= 1,
                Tok::Punct(',') if depth == 0 => {
                    args.push(vec![]);
                    continue;
                }
                _ => {}
            }
            args.last_mut().unwrap().push(copy(x));
        }
        args.retain(|a| !a.is_empty());
        if let Some(render) = args.pop() {
            out.calls.push(HostileCall {
                helper,
                module: at.module.to_string(),
                owner: at.owner.map(str::to_string),
                scope: at.scope.to_string(),
                render,
                bound: bound.clone(),
            });
        }
    }
}

/// `segs` made absolute from `module`: `crate::a` is `a`, `self::a` is `module::a`, each `super` drops one module.
/// Any other path is left as written (a crate root module, or another crate).
fn absolute(segs: &[String], module: &str) -> Vec<String> {
    let mut m: Vec<String> = module
        .split("::")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    match segs.first().map(String::as_str) {
        Some("crate") => segs[1..].to_vec(),
        Some("self") => {
            m.extend(segs[1..].iter().cloned());
            m
        }
        Some("super") => {
            let mut k = 0;
            while segs.get(k).map(String::as_str) == Some("super") {
                m.pop();
                k += 1;
            }
            m.extend(segs[k..].iter().cloned());
            m
        }
        _ => segs.to_vec(),
    }
}

/// Every `use` in `t` (an item, or a function body holding some), its names recorded for `module`, in `scope` when
/// they are a function body's.
fn uses(t: &[Tok], module: &str, scope: Option<&str>, out: &mut Scan) {
    for j in 0..t.len() {
        if ident(t.get(j), "use") {
            use_tree(t, j + 1, &[], (module, scope), out);
        }
    }
}

/// The use tree at `j` under `prefix`: `a::b`, `a::b as c`, `a::*`, `a::{b, c::d, self}`. Returns the index past it.
/// A tree it cannot read (a macro's `$name`) ends where it stops; within braces, the next token is tried.
fn use_tree(
    t: &[Tok],
    mut j: usize,
    prefix: &[String],
    (module, scope): (&str, Option<&str>),
    out: &mut Scan,
) -> usize {
    let mut path = prefix.to_vec();
    loop {
        if punct(t.get(j), '*') {
            out.uses.push(Use {
                module: module.to_string(),
                scope: scope.map(str::to_string),
                alias: "*".into(),
                path: absolute(&path, module),
            });
            return j + 1;
        }
        if punct(t.get(j), '{') {
            let end = past_group(t, j) - 1;
            j += 1;
            while j < end {
                let next = use_tree(t, j, &path, (module, scope), out);
                j = if next == j { j + 1 } else { next };
                if punct(t.get(j), ',') {
                    j += 1;
                }
            }
            return end + 1;
        }
        let Some(w) = word(t.get(j)) else { return j };
        if w == "self" && !path.is_empty() {
            j += 1;
        } else {
            path.push(w.to_string());
            j += 1;
            if punct(t.get(j), ':') && punct(t.get(j + 1), ':') {
                j += 2;
                continue;
            }
        }
        let mut alias = path.last().cloned().unwrap_or_default();
        if ident(t.get(j), "as") {
            alias = word(t.get(j + 1)).unwrap_or("_").to_string();
            j += 2;
        }
        out.uses.push(Use {
            module: module.to_string(),
            scope: scope.map(str::to_string),
            alias,
            path: absolute(&path, module),
        });
        return j;
    }
}

/// The path starting at `j` (`a::b::f`) and the index past it.
fn path_at(t: &[Tok], mut j: usize) -> (Vec<String>, usize) {
    let mut segs = vec![];
    while let Some(w) = word(t.get(j)) {
        segs.push(w.to_string());
        if punct(t.get(j + 1), ':') && punct(t.get(j + 2), ':') {
            j += 3;
        } else {
            return (segs, j + 1);
        }
    }
    (segs, j)
}

/// The names a parameter list binds, `(a: A, mut b: B, (c, d): (C, D))` or a closure's `a, b: B` between its pipes:
/// each identifier before a parameter's top-level `:`, but `self`, `mut`, `ref` and capitalised names (types, variants).
fn param_names(t: &[Tok]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let (mut depth, mut typed) = (0i32, false);
    for x in t {
        match x {
            Tok::Punct('(' | '[' | '{' | '<') => depth += 1,
            Tok::Punct(')' | ']' | '}' | '>') => depth -= 1,
            Tok::Punct(',') if depth <= 1 => typed = false,
            Tok::Punct(':') if depth <= 1 => typed = true,
            Tok::Ident(w)
                if !typed
                    && !matches!(w.as_str(), "self" | "mut" | "ref")
                    && !w.starts_with(char::is_uppercase) =>
            {
                names.insert(w.clone());
            }
            _ => {}
        }
    }
    names
}

/// Whether the `|` at `j` opens a closure's parameters: it starts an expression.
fn opens_closure(t: &[Tok], j: usize) -> bool {
    punct(t.get(j), '|')
        && (j == 0
            || matches!(
                t.get(j - 1),
                Some(Tok::Punct('(' | ',' | '=' | '{' | ';' | '>'))
            )
            || ident(t.get(j - 1), "move")
            || ident(t.get(j - 1), "return"))
}

/// The closure parameters opening at the `|` at `j` and the index past the closing `|`.
fn closure_params(t: &[Tok], j: usize) -> (BTreeSet<String>, usize) {
    let mut e = j + 1;
    while e < t.len() && !punct(t.get(e), '|') {
        e += 1;
    }
    (param_names(&t[j + 1..e]), e + 1)
}

/// Every name a body binds, wherever in it: a `let`'s pattern up to its `=`, `:` or `;` (`if let` and `while let`
/// too), a `for`'s up to `in`, each `match` arm's, and every closure's parameters.
/// Scope is not tracked: a name bound anywhere in the body is not a function anywhere in it.
fn bound_names(body: &[Tok]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for j in 0..body.len() {
        if ident(body.get(j), "let") {
            let mut e = j + 1;
            let mut depth = 0i32;
            while e < body.len() {
                match &body[e] {
                    Tok::Punct('(' | '[' | '{') => depth += 1,
                    Tok::Punct(')' | ']' | '}') => depth -= 1,
                    Tok::Punct('=' | ';' | ':') if depth == 0 => break,
                    _ => {}
                }
                e += 1;
            }
            names.extend(pattern_names(&body[j + 1..e]));
        } else if ident(body.get(j), "for") && !punct(body.get(j + 1), '<') {
            let mut e = j + 1;
            while e < body.len()
                && !ident(body.get(e), "in")
                && !matches!(body[e], Tok::Punct('{' | ';' | '='))
            {
                e = skip(body, e);
            }
            names.extend(pattern_names(&body[j + 1..e]));
        } else if ident(body.get(j), "match") {
            arm_patterns(body, j, &mut names);
        } else if opens_closure(body, j) {
            names.extend(closure_params(body, j).0);
        }
    }
    names
}

/// The index past the token at `k`, or past the group it opens (`(`, `[`, `{`, or a turbofish's `::<`).
fn skip(t: &[Tok], k: usize) -> usize {
    let turbofish =
        punct(t.get(k), '<') && k >= 2 && punct(t.get(k - 1), ':') && punct(t.get(k - 2), ':');
    if matches!(t[k], Tok::Punct('(' | '[' | '{')) || turbofish {
        past_group(t, k)
    } else {
        k + 1
    }
}

/// The names a pattern binds (`Some(due)`, `(a, b)`, `K::A { name: label, ref x }`, `x @ 1..=5`): its lower-case
/// identifiers, but a path's segments, a field name before its `:`, and `mut`, `ref`, `box`, `true` and `false`.
fn pattern_names(t: &[Tok]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for (k, x) in t.iter().enumerate() {
        let Tok::Ident(w) = x else { continue };
        let before_colon = punct(t.get(k + 1), ':');
        let path_tail = k >= 2 && punct(t.get(k - 1), ':') && punct(t.get(k - 2), ':');
        let named = matches!(t.get(k + 1), Some(Tok::Punct('(' | '{' | '!')));
        if before_colon
            || path_tail
            || named
            || matches!(w.as_str(), "mut" | "ref" | "box" | "true" | "false")
            || w.starts_with(char::is_uppercase)
        {
            continue;
        }
        names.insert(w.clone());
    }
    names
}

/// The names the arms of the `match` at `j` bind: each arm's pattern up to its `=>` (a guard's `if` ends it). An arm's
/// expression ends at a top-level `,`, or after its block when it is one (`{…}`, `if … {…} else {…}`, `match … {…}`,
/// `loop`, `while`, `for`, `unsafe`) and no `.` or `?` follows.
fn arm_patterns(body: &[Tok], j: usize, names: &mut BTreeSet<String>) {
    let mut k = j + 1;
    while k < body.len() && !punct(body.get(k), '{') {
        k = if matches!(body[k], Tok::Punct('(' | '[')) {
            past_group(body, k)
        } else {
            k + 1
        };
    }
    if k >= body.len() {
        return;
    }
    let end = past_group(body, k) - 1;
    let arrow = |p: usize| punct(body.get(p), '=') && punct(body.get(p + 1), '>');
    let mut p = k + 1;
    while p < end {
        let start = p;
        let mut guard = None;
        while p < end && !arrow(p) {
            if guard.is_none() && ident(body.get(p), "if") {
                guard = Some(p);
            }
            p = skip(body, p);
        }
        names.extend(pattern_names(&body[start..guard.unwrap_or(p)]));
        p += 2;
        let block_like = punct(body.get(p), '{')
            || matches!(
                word(body.get(p)),
                Some("if" | "match" | "loop" | "while" | "for" | "unsafe")
            );
        if block_like {
            loop {
                while p < end && !punct(body.get(p), '{') {
                    p = if matches!(body[p], Tok::Punct('(' | '[')) {
                        past_group(body, p)
                    } else {
                        p + 1
                    };
                }
                if p >= end {
                    break;
                }
                p = past_group(body, p);
                if !ident(body.get(p), "else") {
                    break;
                }
                p += 1;
            }
            if !(punct(body.get(p), '.') || punct(body.get(p), '?')) {
                if punct(body.get(p), ',') {
                    p += 1;
                }
                continue;
            }
        }
        while p < end && !punct(body.get(p), ',') {
            p = skip(body, p);
        }
        p += 1;
    }
}

/// The paths a render argument calls with the hostile input: the whole argument when it is one path (a function
/// given by name, which the helper calls), or, in a closure, each `a::b::f(…)` not after a `.` whose arguments name
/// one of the closure's parameters. A one-segment name in `bound` is a variable or a closure, not a function, whether
/// called or handed over whole.
fn called_paths(render: &[Tok], bound: &BTreeSet<String>) -> Vec<Vec<String>> {
    let (whole, past) = path_at(render, 0);
    if !whole.is_empty() && past == render.len() {
        let shadowed = whole.len() == 1 && bound.contains(&whole[0]);
        return if shadowed { vec![] } else { vec![whole] };
    }
    let start = usize::from(ident(render.first(), "move"));
    if !opens_closure(render, start) {
        return vec![];
    }
    let (params, mut j) = closure_params(render, start);
    let mut found = vec![];
    while j < render.len() {
        if word(render.get(j)).is_some() && !punct(render.get(j.wrapping_sub(1)), '.') {
            let (segs, next) = path_at(render, j);
            if punct(render.get(next), '(') {
                let args = &render[next..past_group(render, next)];
                let takes_input = args.iter().enumerate().any(|(k, x)| {
                    matches!(x, Tok::Ident(w) if params.contains(w))
                        && !(k > 0 && punct(args.get(k - 1), '.'))
                });
                let shadowed = segs.len() == 1 && bound.contains(&segs[0]);
                if takes_input && !shadowed {
                    found.push(segs);
                }
            }
            j = next;
        } else {
            j += 1;
        }
    }
    found
}

/// The paths a function body calls (`f(`, `a::f(`, `self.f(` as `Self::f`) or hands on as a function, a path
/// standing alone as an argument (`.map(story_row)`). A method call on anything but `self` is not resolved, and a
/// one-segment name in `bound` (a parameter, a `let`, a closure's parameter, a pattern's binding) is a variable, not a
/// function.
fn body_calls(body: &[Tok], bound: &BTreeSet<String>) -> Vec<Vec<String>> {
    let mut found = vec![];
    let mut j = 0;
    while j < body.len() {
        if word(body.get(j)).is_none() {
            j += 1;
            continue;
        }
        let after_dot = j > 0 && punct(body.get(j - 1), '.');
        let on_self = after_dot && j > 1 && ident(body.get(j - 2), "self");
        let (mut segs, next) = path_at(body, j);
        if segs.len() == 1 && bound.contains(&segs[0]) && !on_self {
            j = next;
            continue;
        }
        let opens = j > 0 && (punct(body.get(j - 1), '(') || punct(body.get(j - 1), ','));
        let closes = punct(body.get(next), ')') || punct(body.get(next), ',');
        if on_self && punct(body.get(next), '(') {
            segs.insert(0, "Self".to_string());
            found.push(segs);
        } else if !after_dot && (punct(body.get(next), '(') || (opens && closes)) {
            found.push(segs);
        }
        j = next;
    }
    found
}

/// The function a call path in `module` (in an `impl` of `owner`) names, among the scan's definitions, when the tokens
/// can tell; `None` otherwise. The first segment is looked up as the compiler would for these shapes: `crate`,
/// `self`, `super` or `Self`; else a definition in `module`, then a name an explicit `use` in `module` brings in
/// (by name or alias), then a glob's. Nothing is guessed from a name alone.
fn resolve<'a>(
    segs: &[String],
    module: &str,
    owner: Option<&str>,
    scope: Option<&str>,
    scan: &'a Scan,
) -> Option<&'a Def> {
    resolve_in(segs, module, owner, scope, scan, 0)
}

/// `resolve`, following a glob into the module it names (`use super::*` brings in the parent's imports too) up to
/// `depth` 4. A function's own `use`s (`scope`) come before its module's, explicit before glob in each.
fn resolve_in<'a>(
    segs: &[String],
    module: &str,
    owner: Option<&str>,
    scope: Option<&str>,
    scan: &'a Scan,
    depth: usize,
) -> Option<&'a Def> {
    let exact = |p: &[String]| {
        let p = p.join("::");
        scan.defs.iter().find(|d| d.path == p)
    };
    let mut tries: Vec<Vec<String>> = vec![];
    match segs[0].as_str() {
        "crate" | "self" | "super" => tries.push(absolute(segs, module)),
        "Self" => {
            let mut p = absolute(&["self".to_string()], module);
            p.push(owner?.to_string());
            p.extend(segs[1..].iter().cloned());
            tries.push(p);
        }
        first => {
            let imported = |s: Option<&str>| {
                let here: Vec<&Use> = scan
                    .uses
                    .iter()
                    .filter(|u| u.module == module && u.scope.as_deref() == s)
                    .collect();
                let named = here.iter().filter(|u| u.alias == first).map(|u| {
                    let mut p = u.path.clone();
                    p.extend(segs[1..].iter().cloned());
                    p
                });
                let globbed = here.iter().filter(|u| u.alias == "*").map(|u| {
                    let mut p = u.path.clone();
                    p.extend(segs.iter().cloned());
                    p
                });
                named.chain(globbed).collect::<Vec<_>>()
            };
            if scope.is_some() {
                tries.extend(imported(scope));
            }
            let mut local = absolute(&["self".to_string()], module);
            local.extend(segs.iter().cloned());
            tries.push(local);
            tries.extend(imported(None));
        }
    }
    if let Some(d) = tries.iter().find_map(|p| exact(p)) {
        return Some(d);
    }
    if depth >= 4 || matches!(segs[0].as_str(), "crate" | "self" | "super" | "Self") {
        return None;
    }
    scan.uses
        .iter()
        .filter(|u| u.module == module && u.alias == "*")
        .filter(|u| u.scope.is_none() || u.scope.as_deref() == scope)
        .find_map(|u| resolve_in(segs, &u.path.join("::"), None, None, scan, depth + 1))
}

/// The qualified renderers some hostile call reaches: those its render argument calls, and those they call in turn
/// (a private helper of a tested renderer runs on the same hostile input), through any function of the crate.
fn tested(scan: &Scan) -> BTreeSet<String> {
    let mut reached = BTreeSet::new();
    let mut todo: Vec<&Def> = vec![];
    // A one-name call is a candidate only under a name the helper's checks go by: theirs, or an alias of them.
    let names: BTreeSet<&str> = HOSTILE
        .into_iter()
        .chain(
            scan.uses
                .iter()
                .filter(|u| u.path.last().is_some_and(|l| HOSTILE.contains(&l.as_str())))
                .map(|u| u.alias.as_str()),
        )
        .collect();
    for call in &scan.calls {
        if call.helper.len() == 1 && !names.contains(call.helper[0].as_str()) {
            continue;
        }
        let (owner, scope) = (call.owner.as_deref(), Some(call.scope.as_str()));
        let helper = resolve(&call.helper, &call.module, owner, scope, scan);
        if !helper.is_some_and(|h| HOSTILE.iter().any(|n| h.path == format!("hostile::{n}"))) {
            continue;
        }
        for segs in called_paths(&call.render, &call.bound) {
            todo.extend(resolve(&segs, &call.module, owner, scope, scan));
        }
    }
    while let Some(d) = todo.pop() {
        if !reached.insert(d.path.clone()) {
            continue;
        }
        for segs in &d.calls {
            todo.extend(resolve(
                segs,
                &d.module,
                d.owner.as_deref(),
                Some(&d.scope),
                scan,
            ));
        }
    }
    scan.defs
        .iter()
        .filter(|d| d.is_renderer() && reached.contains(&d.path))
        .map(|d| d.path.clone())
        .collect()
}

/// The renderers no hostile test calls and `exempt` does not list.
fn untested(scan: &Scan, exempt: &[(&str, &str)]) -> Vec<String> {
    let called = tested(scan);
    let mut missing: Vec<String> = scan
        .defs
        .iter()
        .filter(|d| d.is_renderer())
        .map(|d| d.path.clone())
        .filter(|p| !called.contains(p) && !exempt.iter().any(|(e, _)| e == p))
        .collect();
    missing.sort();
    missing.dedup();
    missing
}

/// Reads `src` as the file at `rel` (relative to `src/`) into `scan`.
fn scan_file(rel: &Path, src: &str, scan: &mut Scan) {
    let t = toks(src);
    walk(&t, 0, t.len(), &file_module(rel), None, false, scan);
}

/// Whether a file under `src` is read for renderers (its hostile calls are read either way).
fn holds_renderers(rel: &Path) -> bool {
    !OUT_OF_REACH.iter().any(|(p, _)| rel.starts_with(p))
}

fn crate_scan() -> Scan {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![];
    rust_files(&src, &mut files);
    let mut scan = Scan::default();
    for file in files {
        let rel = file.strip_prefix(&src).unwrap();
        let mut one = Scan::default();
        scan_file(rel, &std::fs::read_to_string(&file).unwrap(), &mut one);
        if !holds_renderers(rel) {
            one.defs.iter_mut().for_each(|d| d.excluded = true);
        }
        scan.defs.extend(one.defs);
        scan.calls.extend(one.calls);
        scan.uses.extend(one.uses);
    }
    scan
}

#[test]
fn every_renderer_has_a_hostile_test() {
    let scan = crate_scan();
    // The walk found renderers in the shared modules and in the commands (a moved file would make this pass
    // vacuously).
    for known in ["render::story_row", "commands::auth::connection_line"] {
        assert!(
            scan.defs.iter().any(|d| d.path == known && d.is_renderer()),
            "{known} is not among the renderers found"
        );
    }
    let missing = untested(&scan, EXEMPT);
    assert!(
        missing.is_empty(),
        "call each from the render argument of a hostile::assert_one_line or assert_no_stored_text, or add it to \
         EXEMPT with the reason it needs none:\n{}",
        missing.join("\n")
    );
}

/// Every exemption still names a renderer no hostile test reaches, and every out-of-reach path still exists, so
/// neither list can outlive what it excuses.
#[test]
fn every_exemption_names_a_renderer() {
    let scan = crate_scan();
    let reached = tested(&scan);
    for (name, _) in EXEMPT {
        assert!(
            scan.defs.iter().any(|d| d.path == *name && d.is_renderer()),
            "{name} is exempt but is no renderer"
        );
        assert!(
            !reached.contains(*name),
            "{name} is exempt but a hostile test reaches it: drop the exemption"
        );
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for (path, _) in OUT_OF_REACH {
        assert!(
            src.join(path).exists(),
            "{path} is out of reach but is gone"
        );
    }
}

/// The hostile helper as a fixture: a test's call must resolve to one of its two checks to count.
fn with_helper() -> Scan {
    let mut scan = Scan::default();
    scan_file(
        Path::new("hostile.rs"),
        "
        pub(crate) fn assert_one_line<T: S>(f: &T, p: &Paths, render: impl Fn(&T) -> String) -> Vec<String> { c }
        pub(crate) fn assert_no_stored_text<T: S>(f: &T, p: &Paths, render: impl Fn(&T) -> String) { c }
        ",
        &mut scan,
    );
    scan.defs.iter_mut().for_each(|d| d.excluded = true);
    scan
}

/// The check finds a renderer however its signature is spread (a standard type by its full path too), in any module,
/// private ones and methods included, by its qualified name, and skips `async` functions, other return types and `#[cfg(test)]` items.
#[test]
fn the_check_finds_renderers_by_qualified_name() {
    let src = "
        pub fn plain(s: &StoryDto) -> String { x }
        pub(crate) fn lines<'a>(
            xs: impl Iterator<Item = &'a WarRoomEntryDto>,
            now: DateTime<Utc>,
        ) -> Vec<String> { y }
        fn maybe(l: &[WebLinkDto]) -> Option<String> where T: X { z }
        fn word(s: DeliveryState) -> &'static str { w }
        fn wire<T: Serialize>(v: T) -> anyhow::Result<String> { v }
        fn pair(e: &Error) -> (String, String) { p }
        fn escaped(s: &str) -> Cow<'_, str> { c }
        fn mixed(s: &str) -> (State, u64) { m }
        fn std_text(s: &str) -> std::string::String { a }
        fn std_result(s: &str) -> std::result::Result<String, Error> { b }
        fn std_cow(s: &str) -> std::borrow::Cow<'_, str> { c }
        fn std_option(s: &str) -> ::std::option::Option<std::string::String> { d }
        fn std_other(s: &str) -> std::path::PathBuf { e }
        async fn fetch(c: &Client) -> anyhow::Result<String> { c }
        struct Row { f: fn(&StoryDto) -> String }
        impl fmt::Display for Row { fn fmt(&self, f: &mut Formatter) -> fmt::Result { f } }
        impl<'a> Row<'a> { fn text(&self) -> String { s } }
        #[cfg(test)]
        fn helper() -> String { h }
        #[cfg(test)]
        mod tests { fn fixture() -> String { f } }
        mod inner { fn deep() -> String { d } }
    ";
    let mut scan = Scan::default();
    scan_file(Path::new("commands/story.rs"), src, &mut scan);
    let renderers: Vec<&str> = scan
        .defs
        .iter()
        .filter(|d| d.is_renderer())
        .map(|d| d.path.as_str())
        .collect();
    assert_eq!(
        renderers,
        [
            "commands::story::plain",
            "commands::story::lines",
            "commands::story::maybe",
            "commands::story::wire",
            "commands::story::pair",
            "commands::story::escaped",
            "commands::story::std_text",
            "commands::story::std_result",
            "commands::story::std_cow",
            "commands::story::std_option",
            "commands::story::Row::text",
            "commands::story::inner::deep",
        ]
    );
}

/// GRA-1002's gaps, closed: a renderer a hostile test only names (as a value, in the fixture, outside the render
/// argument) or reaches by a method call is not tested, and one name in two modules is two renderers, each needing
/// its own call.
#[test]
fn only_a_call_from_the_render_argument_counts() {
    let mut scan = with_helper();
    scan_file(
        Path::new("render.rs"),
        "
        pub fn called(s: &S) -> String { a }
        pub fn given(s: &S) -> String { a }
        pub fn named(s: &S) -> String { a }
        pub fn outside(s: &S) -> String { a }
        pub fn method_only(s: &S) -> String { a }
        pub fn shared(s: &S) -> String { a }
        #[cfg(test)]
        mod tests {
            use super::*;
            use crate::hostile::*;
            #[test]
            fn a() {
                let _ = assert_one_line(&s, &Paths::none(), |s| called(s));
                let _ = crate::hostile::assert_one_line(&s, &Paths::none(), given);
            }
            #[test]
            fn b() {
                let f = named;
                let x = outside(&s);
                let _ = assert_one_line(&named(&s), &Paths::none(), |s| { let g = named; x.clone() });
                assert_no_stored_text(&s, &Paths::none(), |s| s.method_only());
            }
        }
        ",
        &mut scan,
    );
    scan_file(
        Path::new("commands/story.rs"),
        "
        fn shared(s: &S) -> String { b }
        fn private_row(s: &S) -> String { b }
        #[cfg(test)]
        mod tests {
            #[test]
            fn c() { let _ = crate::hostile::assert_one_line(&s, &p, |s| crate::render::shared(s)); }
        }
        ",
        &mut scan,
    );
    assert_eq!(
        untested(&scan, &[]),
        [
            "commands::story::private_row",
            "commands::story::shared",
            "render::method_only",
            "render::named",
            "render::outside",
        ]
    );
    // A bare name two modules share, called where neither is in scope, is credited to neither.
    let mut ambiguous = with_helper();
    scan_file(
        Path::new("a.rs"),
        "fn dup(s: &S) -> String { a }",
        &mut ambiguous,
    );
    scan_file(
        Path::new("b.rs"),
        "fn dup(s: &S) -> String { b }",
        &mut ambiguous,
    );
    scan_file(
        Path::new("c.rs"),
        "#[cfg(test)] mod tests { use crate::hostile::*; fn t() { let _ = assert_one_line(&s, &p, |s| dup(s)); } }",
        &mut ambiguous,
    );
    assert_eq!(untested(&ambiguous, &[]), ["a::dup", "b::dup"]);
}

/// A tested renderer's own calls are followed by their resolved paths: a helper it calls, one it hands on, a
/// method on `self` and a renderer it imports are tested through it; a function of the same name elsewhere, or one
/// only a renderer no test reaches calls, is not.
#[test]
fn a_tested_renderers_calls_are_followed() {
    let mut scan = with_helper();
    scan_file(
        Path::new("render.rs"),
        "
        use crate::relations::{web_links as links, self};
        pub fn shown(s: &S) -> String { helper(s) + &s.xs.iter().map(row).collect::<String>() + &links(s) }
        fn helper(s: &S) -> String { Fmt::text(&Fmt(s)) + &relations::listing(s) }
        fn row(x: &X) -> String { x }
        fn untested(s: &S) -> String { lonely(s) }
        fn lonely(s: &S) -> String { s }
        struct Fmt(S);
        impl Fmt { fn text(&self) -> String { self.part() } fn part(&self) -> String { p } }
        #[cfg(test)]
        mod tests {
            use super::*;
            use crate::hostile::*;
            #[test]
            fn t() { let _ = assert_one_line(&s, &p, |s| shown(s)); }
        }
        ",
        &mut scan,
    );
    scan_file(
        Path::new("relations.rs"),
        "pub fn web_links(s: &S) -> String { w } pub fn listing(s: &S) -> String { l } fn helper(s: &S) -> String { h }",
        &mut scan,
    );
    assert_eq!(
        untested(&scan, &[]),
        ["relations::helper", "render::lonely", "render::untested"]
    );
}

/// A name resolves as the compiler would: a definition in the module first, then an explicit `use`, then a glob, so an
/// explicit import beside `use super::*` wins over the parent's renderer of the same name.
#[test]
fn a_name_resolves_local_then_explicit_then_glob() {
    let mut scan = with_helper();
    scan_file(
        Path::new("render.rs"),
        "
        pub fn story_row(s: &S) -> String { a }
        #[cfg(test)]
        mod tests {
            use super::*;
            use crate::hostile::*;
            use crate::relations::story_row;
            fn t() { let _ = assert_one_line(&s, &p, |s| story_row(s)); }
        }
        ",
        &mut scan,
    );
    scan_file(
        Path::new("relations.rs"),
        "pub fn story_row(s: &S) -> String { b }",
        &mut scan,
    );
    scan_file(
        Path::new("commands/story.rs"),
        "
        use crate::render::*;
        fn story_row(s: &S) -> String { c }
        #[cfg(test)]
        mod tests {
            use super::*;
            use crate::hostile::*;
            fn t() { let _ = assert_one_line(&s, &p, |s| story_row(s)); }
        }
        ",
        &mut scan,
    );
    assert_eq!(untested(&scan, &[]), ["render::story_row"]);
}

/// A name bound in the same body (a `let`, a closure, a parameter) is not a function, so neither a variable nor a
/// test-local closure named like a renderer earns that renderer credit, called in the closure or handed over whole;
/// and a direct call earns credit only when the render closure's parameter is among its arguments.
#[test]
fn bound_names_and_calls_off_the_hostile_input_earn_nothing() {
    let mut scan = with_helper();
    scan_file(
        Path::new("render.rs"),
        "
        pub fn title(s: &S) -> String { t }
        pub fn story_row(s: &S) -> String { r }
        pub fn harmless(s: &str) -> String { h }
        pub fn plain(s: &S) -> String { p }
        pub fn web(s: &S) -> String { w }
        pub fn shown(s: &S, row: &R) -> String { let title = s.t.clone(); join(&s, title) + &row(s) }
        pub fn row(s: &S) -> String { x }
        #[cfg(test)]
        mod tests {
            use super::*;
            use crate::hostile::*;
            fn a() { let _ = assert_one_line(&s, &p, |s| shown(s, &r)); }
            fn b() {
                let story_row = |s: &S| plain(s);
                let _ = assert_one_line(&s, &p, |s| story_row(s));
            }
            fn c() { let _ = assert_one_line(&v, &p, |v| { harmless(\"plain\"); web(v) }); }
            fn d() {
                let story_row = |s: &S| plain(s);
                let _ = assert_one_line(&s, &p, story_row);
            }
        }
        ",
        &mut scan,
    );
    assert_eq!(
        untested(&scan, &[]),
        [
            "render::harmless",
            "render::plain",
            "render::row",
            "render::story_row",
            "render::title"
        ]
    );
}

/// A name a pattern binds (`Some(due)` in a match arm, `for (entry, n) in`, a struct pattern's `name: label`, an
/// `if let`) is a variable, so a renderer of that name is not tested through the function that binds it; a function
/// handed on by name (`.map(row)`) still is.
#[test]
fn pattern_bindings_are_not_functions() {
    let mut scan = with_helper();
    scan_file(
        Path::new("render.rs"),
        "
        pub fn queue_reason(r: &R) -> String {
            match r.due { Some(due) => format!(\"due {due}\"), None => String::new() }
        }
        pub fn listed(r: &R) -> String {
            let mut o = String::new();
            for (entry, n) in r.xs.iter().zip(1..) { o.push_str(&numbered(entry, n)); }
            if let Some(item) = &r.item { o.push_str(&shown(item)); }
            o + &r.rows.iter().map(row).collect::<String>()
        }
        pub fn arm(k: &K) -> String {
            match k {
                K::A { name: label } => quoted(label),
                K::B(n) if n > 0 => { counted(n) }
                K::C(Some(inner), _) | K::D(inner) => wrapped(inner),
                _ => other(k),
            }
        }
        pub fn due(d: &D) -> String { d }
        pub fn entry(e: &E) -> String { e }
        pub fn item(i: &I) -> String { i }
        pub fn label(l: &L) -> String { l }
        pub fn inner(i: &I) -> String { i }
        pub fn row(r: &R) -> String { r }
        #[cfg(test)]
        mod tests {
            use super::*;
            use crate::hostile::*;
            fn t() {
                let _ = assert_one_line(&r, &p, |r| queue_reason(r));
                let _ = assert_one_line(&r, &p, |r| listed(r));
                let _ = assert_one_line(&k, &p, |k| arm(k));
            }
        }
        ",
        &mut scan,
    );
    assert_eq!(
        untested(&scan, &[]),
        [
            "render::due",
            "render::entry",
            "render::inner",
            "render::item",
            "render::label"
        ]
    );
}

/// A `use` inside a function is in scope there only, and there it comes before the module's: two tests importing two
/// renderers by one name credit each its own, and a module's import of that name does not reach a function that
/// imports another.
#[test]
fn a_function_local_import_stays_in_its_function() {
    let mut scan = with_helper();
    for (file, src) in [
        ("a.rs", "pub fn row(s: &S) -> String { a }"),
        ("b.rs", "pub fn row(s: &S) -> String { b }"),
        ("c.rs", "pub fn row(s: &S) -> String { c }"),
    ] {
        scan_file(Path::new(file), src, &mut scan);
    }
    scan_file(
        Path::new("render.rs"),
        "
        #[cfg(test)]
        mod tests {
            use crate::hostile::*;
            fn plain() { use crate::a::row; assert_eq!(row(&s), \"x\"); }
            fn hostile() { use crate::b::row; let _ = assert_one_line(&s, &p, |s| row(s)); }
        }
        #[cfg(test)]
        mod more {
            use crate::hostile::*;
            use crate::a::row;
            fn t() { use crate::c::row; let _ = assert_one_line(&s, &p, row); }
        }
        ",
        &mut scan,
    );
    assert_eq!(untested(&scan, &[]), ["a::row"]);
}

/// Only a call that resolves to the hostile helper's checks counts, by path, import or alias: a function of the same
/// name in another module, or a method of that name, earns nothing.
#[test]
fn only_the_hostile_helpers_checks_count() {
    let mut scan = with_helper();
    scan_file(
        Path::new("other.rs"),
        "pub fn assert_one_line<T>(f: &T, p: &P, r: impl Fn(&T) -> String) {}",
        &mut scan,
    );
    scan_file(
        Path::new("render.rs"),
        "
        pub fn by_other(s: &S) -> String { a }
        pub fn by_method(s: &S) -> String { a }
        pub fn by_path(s: &S) -> String { a }
        pub fn by_alias(s: &S) -> String { a }
        pub fn by_module(s: &S) -> String { a }
        #[cfg(test)]
        mod tests {
            use super::*;
            use crate::hostile::assert_no_stored_text as quiet;
            use crate::hostile;
            fn t() {
                let _ = crate::other::assert_one_line(&s, &p, by_other);
                let _ = checker.assert_one_line(&s, &p, by_method);
                let _ = crate::hostile::assert_one_line(&s, &p, by_path);
                quiet(&s, &p, |s| by_alias(s));
                let _ = hostile::assert_one_line(&s, &p, by_module);
            }
        }
        ",
        &mut scan,
    );
    assert_eq!(
        untested(&scan, &[]),
        ["render::by_method", "render::by_other"]
    );
}

/// A use tree the scan cannot read (a macro's `$name`) is stepped over: the scan ends, and the items after it are read.
#[test]
fn an_unreadable_use_tree_ends_the_scan() {
    let mut scan = Scan::default();
    scan_file(
        Path::new("render.rs"),
        "
        macro_rules! import { ($name:ident) => { use crate::render::{$name, $name as x}; }; }
        pub fn after(s: &S) -> String { a }
        ",
        &mut scan,
    );
    assert_eq!(untested(&scan, &[]), ["render::after"]);
}

/// A hostile call in an `impl` block resolves `Self::` against that block's type, handed over whole or called.
#[test]
fn a_hostile_call_in_an_impl_resolves_self() {
    let mut scan = with_helper();
    scan_file(
        Path::new("render.rs"),
        "
        pub struct Card;
        impl Card {
            pub fn text(c: &Card) -> String { t }
            pub fn line(c: &Card) -> String { l }
            pub fn other(c: &Card) -> String { o }
        }
        #[cfg(test)]
        use crate::hostile::*;
        #[cfg(test)]
        impl Card {
            fn check() {
                let _ = assert_one_line(&c, &p, Self::text);
                let _ = assert_one_line(&c, &p, |c| Self::line(c));
            }
        }
        ",
        &mut scan,
    );
    assert_eq!(untested(&scan, &[]), ["render::Card::other"]);
}
