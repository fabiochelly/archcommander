// Reads gettext `.po` files. Shared, by `include!`, between build.rs and the library.

/// The texts of one language.
pub struct Po {
    /// `Language:` in the header.
    pub code: String,
    /// `Plural-Forms:` in the header.
    pub plural: String,
    /// Source text, and its translation: one per plural form.
    pub texts: Vec<(String, Vec<String>)>,
    /// What was left out: a text asking for a value that the source does not have.
    pub errors: Vec<String>,
}

pub fn parse(text: &str) -> Po {
    let mut po = Po { code: String::new(), plural: String::new(), texts: vec![], errors: vec![] };
    // Entries end at a blank line; `fuzzy` ones are not used, nor untranslated ones.
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(str::trim).chain([""]);
    loop {
        let (mut ctx, mut id, mut many, mut strs, mut fuzzy, mut seen) = (String::new(), String::new(), String::new(), Vec::<String>::new(), false, false);
        // What a line with only a string continues.
        let mut at = 0;
        let mut over = true;
        for l in lines.by_ref() {
            if l.is_empty() {
                over = false;
                if seen { break } else { continue }
            }
            if let Some(flags) = l.strip_prefix("#,") {
                fuzzy |= flags.split(',').any(|f| f.trim() == "fuzzy");
            }
            if l.starts_with('#') {
                continue;
            }
            let Some(q) = l.find('"') else { continue };
            let s = unquote(&l[q..]);
            match l[..q].trim() {
                "msgctxt" => at = 1,
                "msgid" => (at, seen) = (2, true),
                "msgid_plural" => at = 3,
                k if k.starts_with("msgstr") => {
                    at = 4;
                    strs.push(String::new());
                }
                _ => {}
            }
            match at {
                1 => ctx += &s,
                2 => id += &s,
                3 => many += &s,
                4 => strs.last_mut().unwrap().push_str(&s),
                _ => {}
            }
        }
        if seen && !fuzzy && strs.iter().all(|s| !s.is_empty()) && !strs.is_empty() {
            if id.is_empty() {
                let field = |k: &str| strs[0].lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").trim().to_string();
                (po.code, po.plural) = (field("Language:"), field("Plural-Forms:"));
            } else if let Some(bad) = strs.iter().find(|s| holes(s).iter().any(|h| !holes(&id).contains(h) && !holes(&many).contains(h))) {
                po.errors.push(format!("unknown value in {bad:?}, translation of {id:?}"));
            } else {
                po.texts.push((if ctx.is_empty() { id } else { format!("{ctx}\u{4}{id}") }, strs));
            }
        }
        if over {
            return po;
        }
    }
}

fn unquote(s: &str) -> String {
    let s = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(s);
    let (mut out, mut it) = (String::new(), s.chars());
    while let Some(c) = it.next() {
        out.push(match c {
            '\\' => match it.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some(c) => c,
                None => break,
            },
            c => c,
        });
    }
    out
}

/// The values a text asks for: `{}` counts as `{0}`, then `{1}`…; `{x:.1}` as `{x}`.
pub fn holes(text: &str) -> Vec<String> {
    let (mut out, mut next, mut rest) = (vec![], 0, text);
    while let Some(i) = rest.find('{') {
        rest = &rest[i + 1..];
        if let Some(r) = rest.strip_prefix('{') {
            rest = r;
            continue;
        }
        let Some(end) = rest.find('}') else { break };
        let name = rest[..end].split(':').next().unwrap_or("");
        out.push(if name.is_empty() {
            next += 1;
            (next - 1).to_string()
        } else {
            name.to_string()
        });
        rest = &rest[end + 1..];
    }
    out
}
