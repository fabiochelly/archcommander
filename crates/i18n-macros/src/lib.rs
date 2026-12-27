//! `tr!` and `trn!`: see the `i18n` crate.

use proc_macro::{Delimiter, Group, Ident, Punct, Spacing, Span, TokenStream, TokenTree};
use std::fmt::Write;

#[proc_macro]
pub fn tr(input: TokenStream) -> TokenStream {
    expand(input, false).unwrap_or_else(error)
}

#[proc_macro]
pub fn trn(input: TokenStream) -> TokenStream {
    expand(input, true).unwrap_or_else(error)
}

fn error(e: String) -> TokenStream {
    format!("::core::compile_error!({e:?})").parse().unwrap()
}

fn expand(input: TokenStream, plural: bool) -> Result<TokenStream, String> {
    let mut parts = split(input).into_iter();
    let count = if plural { Some(parts.next().ok_or("trn! starts with a number")?) } else { None };
    let one = text(parts.next())?;
    let many = if plural { Some(text(parts.next())?) } else { None };
    let args: Vec<Arg> = parts.map(Arg::new).collect();

    // The values, each formatted as the source says; a translation refers to them by name.
    let mut values: Vec<(String, String)> = vec![];
    let mut used = vec![false; args.len()];
    for t in [Some(&one), many.as_ref()].into_iter().flatten() {
        for (name, spec) in holes(t)? {
            let at = name.parse::<usize>().ok().or_else(|| args.iter().position(|a| a.name.as_deref() == Some(&name)));
            let value = match at {
                Some(i) => {
                    *used.get_mut(i).ok_or_else(|| format!("no argument {i} for {t:?}"))? = true;
                    format!("::core::format_args!(\"{{0{spec}}}\", __{i})")
                }
                None => format!("::core::format_args!(\"{{{name}{spec}}}\")"),
            };
            match values.iter().find(|v| v.0 == name) {
                Some(v) if v.1 != value => return Err(format!("{name} has two formats in {t:?}")),
                Some(_) => {}
                None => values.push((name, value)),
            }
        }
    }
    if let Some(i) = used.iter().position(|u| !u) {
        return Err(format!("argument {i} is not used by {one:?}"));
    }
    let find = match &many {
        Some(m) => format!("__SITE.many(__n, {one:?}, {m:?})"),
        None => format!("__SITE.one({one:?})"),
    };
    let mut body = String::from("static __SITE: ::i18n::Site = ::i18n::Site::new();");
    // `{{` stands for a brace: also to be read by `fill`.
    if values.is_empty() && !one.contains(['{', '}']) {
        body += &find;
    } else {
        write!(body, "::i18n::fill({find}, &[").unwrap();
        for (name, value) in &values {
            write!(body, "({name:?}, &{value}),").unwrap();
        }
        body += "])";
    }
    let body: TokenStream = body.parse().map_err(|e| format!("{e}"))?;
    if args.is_empty() && count.is_none() {
        return Ok(group(Delimiter::Brace, body).into());
    }
    // match (&(n), &(a), …) { (__n, __0, …) => { … } }
    let (mut inputs, mut names) = (TokenStream::new(), TokenStream::new());
    let count = count.map(|c| ("__n".to_string(), c.into_iter().collect::<TokenStream>()));
    let args = args.into_iter().enumerate().map(|(i, a)| (format!("__{i}"), a.value));
    for (name, value) in count.into_iter().chain(args) {
        inputs.extend([punct('&'), group(Delimiter::Parenthesis, value), punct(',')]);
        names.extend([ident(&name), punct(',')]);
    }
    let mut arm = TokenStream::from(group(Delimiter::Parenthesis, names));
    arm.extend("=>".parse::<TokenStream>().unwrap());
    arm.extend([group(Delimiter::Brace, body)]);
    Ok([ident("match"), group(Delimiter::Parenthesis, inputs), group(Delimiter::Brace, arm)].into_iter().collect())
}

fn group(d: Delimiter, s: TokenStream) -> TokenTree {
    Group::new(d, s).into()
}
fn punct(c: char) -> TokenTree {
    Punct::new(c, Spacing::Alone).into()
}
fn ident(s: &str) -> TokenTree {
    Ident::new(s, Span::call_site()).into()
}

/// One argument, with its name if it has one (`x = value`).
struct Arg {
    name: Option<String>,
    value: TokenStream,
}

impl Arg {
    fn new(t: Vec<TokenTree>) -> Self {
        match &t[..] {
            [TokenTree::Ident(n), TokenTree::Punct(p), ..] if p.as_char() == '=' && p.spacing() == Spacing::Alone => Arg { name: Some(n.to_string()), value: t[2..].iter().cloned().collect() },
            _ => Arg { name: None, value: t.into_iter().collect() },
        }
    }
}

fn split(input: TokenStream) -> Vec<Vec<TokenTree>> {
    let mut out = vec![vec![]];
    for t in input {
        match &t {
            TokenTree::Punct(p) if p.as_char() == ',' => out.push(vec![]),
            _ => out.last_mut().unwrap().push(t),
        }
    }
    if out.last().is_some_and(Vec::is_empty) {
        out.pop();
    }
    out
}

/// The value of a string literal, also when it comes from another macro.
fn text(t: Option<Vec<TokenTree>>) -> Result<String, String> {
    match t.as_deref() {
        Some([TokenTree::Literal(l)]) => unescape(&l.to_string()),
        Some([TokenTree::Group(g)]) if g.delimiter() == Delimiter::None => text(Some(g.stream().into_iter().collect())),
        _ => Err("a text is expected here".into()),
    }
}

/// Name and format of each `{…}`; `{}` is `{0}`, then `{1}`…
fn holes(text: &str) -> Result<Vec<(String, String)>, String> {
    let (mut out, mut next, mut rest) = (vec![], 0, text);
    while let Some(i) = rest.find(['{', '}']) {
        rest = &rest[i..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            rest = &rest[2..];
            continue;
        }
        let end = rest.find('}').filter(|_| rest.starts_with('{')).ok_or_else(|| format!("unbalanced braces in {text:?}"))?;
        let (name, spec) = rest[1..end].split_at(rest[1..end].find(':').unwrap_or(end - 1));
        out.push((
            if name.is_empty() {
                next += 1;
                (next - 1).to_string()
            } else {
                name.into()
            },
            spec.into(),
        ));
        rest = &rest[end + 1..];
    }
    Ok(out)
}

fn unescape(l: &str) -> Result<String, String> {
    if let Some(r) = l.strip_prefix('r') {
        return Ok(r.trim_matches('#').trim_matches('"').into());
    }
    let mut out = String::new();
    let mut it = l.strip_prefix('"').and_then(|l| l.strip_suffix('"')).ok_or("a text is expected here")?.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\n') => while it.next_if(|c| c.is_whitespace()).is_some() {},
            Some(c @ ('"' | '\\' | '\'')) => out.push(c),
            c => return Err(format!("escape not supported here: {c:?}")),
        }
    }
    Ok(out)
}
