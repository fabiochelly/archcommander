//! `cargo run -p i18n --bin pot`: writes `lang/archcommander.pot`, the texts to translate, from
//! the sources. `lang/update.sh` then brings the `.po` files up to date.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Where a text is, in the order of the sources.
struct Entry {
    many: Option<String>,
    at: Vec<String>,
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let mut out = String::from(
        "# Texts of ArchCommander.\n# This file is generated: see lang/README.md.\nmsgid \"\"\nmsgstr \"\"\n\"Project-Id-Version: archcommander\\n\"\n\"Report-Msgid-Bugs-To: https://github.com/fabiochelly/archcommander/issues\\n\"\n\"Language: \\n\"\n\"MIME-Version: 1.0\\n\"\n\"Content-Type: text/plain; charset=UTF-8\\n\"\n\"Content-Transfer-Encoding: 8bit\\n\"\n\"Plural-Forms: nplurals=INTEGER; plural=EXPRESSION;\\n\"\n\n\
         #. Write the name of your language, in your language.\nmsgctxt \"name of this language\"\nmsgid \"English\"\nmsgstr \"\"\n\n\
         #. One and a half… written your way: only the separator counts.\nmsgid \"1.2\"\nmsgstr \"\"\n\n\
         #. A thousand and more, written your way: only the separator counts.\nmsgid \"1,234\"\nmsgstr \"\"\n",
    );
    let mut order = vec![];
    let mut all = BTreeMap::<String, Entry>::new();
    let mut files = vec![];
    for d in ["src", "crates/biomerge-app/src", "crates/biomerge-core/src"] {
        walk(&root.join(d), &mut files);
    }
    for f in files {
        let s = std::fs::read_to_string(&f).unwrap();
        let name = f.strip_prefix(&root).unwrap().display().to_string();
        for (line, one, many) in texts(&s) {
            let at = format!("{name}:{line}");
            let e = all.entry(one.clone()).or_insert_with(|| {
                order.push(one);
                Entry { many: None, at: vec![] }
            });
            if e.many.is_some() && many.is_some() && e.many != many {
                panic!("{at}: two plurals for one text, {:?} and {many:?}", e.many);
            }
            e.many = e.many.take().or(many);
            if e.at.last() != Some(&at) {
                e.at.push(at);
            }
        }
    }
    for id in order {
        let e = &all[&id];
        out += &format!("\n#: {}\n", e.at.join(" "));
        if id.contains('{') {
            out += "#, rust-format\n";
        }
        out += &format!("msgid {}\n", quote(&id));
        match &e.many {
            Some(m) => out += &format!("msgid_plural {}\nmsgstr[0] \"\"\nmsgstr[1] \"\"\n", quote(m)),
            None => out += "msgstr \"\"\n",
        }
    }
    std::fs::write(root.join("lang/archcommander.pot"), out).unwrap();
    println!("{} texts", all.len());
}

fn walk(d: &Path, out: &mut Vec<PathBuf>) {
    let mut v: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()).collect();
    v.sort();
    for p in v {
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t"))
}

#[derive(PartialEq)]
enum Token {
    Text(String),
    Word(String),
    Sign(char),
}

/// Line, text and plural of each use of the macros.
fn texts(s: &str) -> Vec<(usize, String, Option<String>)> {
    let t = tokens(s);
    let mut out = vec![];
    for i in 0..t.len().saturating_sub(2) {
        let (Token::Word(w), Token::Sign('!')) = (&t[i].1, &t[i + 1].1) else { continue };
        if !matches!(t[i + 2].1, Token::Sign('(' | '{' | '[')) {
            continue;
        }
        // Up to the closing bracket; texts of inner brackets belong to other calls.
        let (mut depth, mut own) = (0, vec![]);
        for (line, x) in &t[i + 2..] {
            match x {
                Token::Sign('(' | '[' | '{') => depth += 1,
                Token::Sign(')' | ']' | '}') => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Token::Text(s) if depth == 1 => own.push((*line, s.clone())),
                _ => {}
            }
        }
        match w.as_str() {
            "tr" | "tr_noop" => out.extend(own.into_iter().next().map(|(l, s)| (l, s, None))),
            "trn" | "trn_noop" if own.len() >= 2 => out.push((own[0].0, own[0].1.clone(), Some(own[1].1.clone()))),
            // Names and keys of the commands: all are shown. "Ctrl+A" is the same everywhere.
            "cmds" => out.extend(own.into_iter().filter(|o| o.1.split(|c: char| !c.is_alphabetic()).any(|w| w.len() > 2 && !matches!(w, "Ctrl" | "Alt" | "Tab"))).map(|(l, s)| (l, s, None))),
            _ => {}
        }
    }
    out
}

fn tokens(s: &str) -> Vec<(usize, Token)> {
    let c: Vec<char> = s.chars().collect();
    let (mut i, mut line, mut out) = (0, 1, vec![]);
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    while i < c.len() {
        let start = line;
        match c[i] {
            '\n' => line += 1,
            '/' if at(i + 1) == '/' => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '\'' if at(i + 1) == '\\' => {
                i += 3;
                while i < c.len() && c[i] != '\'' {
                    i += 1;
                }
            }
            '\'' if at(i + 2) == '\'' => i += 2,
            'r' if (at(i + 1) == '"' || at(i + 1) == '#') && (i == 0 || !c[i - 1].is_alphanumeric()) => {
                let n = c[i + 1..].iter().take_while(|x| **x == '#').count();
                if at(i + 1 + n) != '"' {
                    i += 1;
                    continue;
                }
                let from = i + n + 2;
                let mut end = from;
                while end < c.len() && !(c[end] == '"' && c[end + 1..].iter().take(n).filter(|x| **x == '#').count() == n) {
                    end += 1;
                }
                let text: String = c[from..end].iter().collect();
                line += text.matches('\n').count();
                out.push((start, Token::Text(text)));
                i = end + n;
            }
            '"' => {
                let mut text = String::new();
                i += 1;
                while i < c.len() && c[i] != '"' {
                    if c[i] == '\\' {
                        i += 1;
                        match at(i) {
                            'n' => text.push('\n'),
                            't' => text.push('\t'),
                            '\n' => {
                                line += 1;
                                while at(i + 1).is_whitespace() {
                                    i += 1;
                                    line += (c[i] == '\n') as usize;
                                }
                            }
                            x => text.push(x),
                        }
                    } else {
                        line += (c[i] == '\n') as usize;
                        text.push(c[i]);
                    }
                    i += 1;
                }
                out.push((start, Token::Text(text)));
            }
            x if x.is_alphanumeric() || x == '_' => {
                let from = i;
                while at(i).is_alphanumeric() || at(i) == '_' {
                    i += 1;
                }
                out.push((start, Token::Word(c[from..i].iter().collect())));
                continue;
            }
            x if x.is_whitespace() => {}
            x => out.push((start, Token::Sign(x))),
        }
        i += 1;
    }
    out
}
