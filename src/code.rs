//! Coloration syntaxique de la visionneuse, calculée hors du fil d'affichage.
//!
//! Le texte s'affiche tout de suite, les couleurs arrivent derrière. On ne
//! garde qu'une classe par morceau de ligne : changer de thème ne coûte rien.

use crate::theme::{mix, Theme};
use egui::Color32;
use std::path::Path;
use std::str::FromStr;
use std::sync::OnceLock;
use syntect::highlighting::{Color, HighlightIterator, HighlightState, Highlighter, ScopeSelectors, StyleModifier, Theme as SynTheme, ThemeItem, ThemeSettings};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

/// Morceau de ligne : longueur en octets, classe.
pub type Span = (u16, u8);

/// Au-delà, ce n'est plus du code qu'on lit.
pub const MAX: u64 = 8 << 20;

/// Classes de jetons ; l'indice + 1 voyage dans la composante rouge.
const CLASSES: &[&str] = &[
    "comment, punctuation.definition.comment",
    "string, constant.character, markup.raw, markup.inline.raw",
    "constant.numeric, constant.language, constant.other, support.constant, variable.language",
    "keyword, storage, keyword.operator.word, punctuation.definition.keyword",
    "entity.name.function, support.function, variable.function, meta.function-call variable.function",
    "entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, entity.name.trait, entity.name.interface, entity.other.inherited-class, support.class, support.type, storage.type.primitive",
    "entity.name.tag, markup.heading, entity.name.section, punctuation.definition.heading",
    "entity.other.attribute-name, support.type.property-name, meta.mapping.key string, entity.name.constant, variable.other.member, markup.bold, markup.italic",
    "keyword.operator, punctuation.accessor, punctuation.separator.namespace",
    "constant.character.escape, constant.other.placeholder, string.regexp, markup.underline.link",
    "markup.deleted, invalid",
    "markup.inserted",
    "variable, variable.parameter, variable.other.readwrite, variable.other.php, punctuation.definition.variable",
];

pub fn color(class: u8, th: &Theme) -> Color32 {
    match class {
        1 => mix(th.bg, th.dim, 0.85),
        2 => th.green,
        3 => th.orange,
        4 => th.magenta,
        5 => th.accent,
        6 => th.yellow,
        7 | 11 => th.red,
        8 | 9 => th.cyan,
        10 => mix(th.green, th.cyan, 0.5),
        12 => th.green,
        13 => mix(th.text, th.red, 0.35),
        _ => th.text,
    }
}

fn set() -> &'static SyntaxSet {
    static S: OnceLock<SyntaxSet> = OnceLock::new();
    S.get_or_init(two_face::syntax::extra_newlines)
}

fn theme() -> &'static SynTheme {
    static T: OnceLock<SynTheme> = OnceLock::new();
    T.get_or_init(|| {
        let ink = |r: u8| Some(Color { r, g: 0, b: 0, a: 255 });
        SynTheme {
            settings: ThemeSettings { foreground: ink(0), ..Default::default() },
            scopes: CLASSES
                .iter()
                .enumerate()
                .map(|(i, s)| ThemeItem {
                    scope: ScopeSelectors::from_str(s).unwrap_or_default(),
                    style: StyleModifier { foreground: ink(i as u8 + 1), background: None, font_style: None },
                })
                .collect(),
            ..Default::default()
        }
    })
}

/// Langage d'après le nom, l'extension, puis la première ligne (`#!`).
fn language(path: &Path, first: &str) -> Option<&'static SyntaxReference> {
    let s = set();
    let name = path.file_name()?.to_string_lossy();
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    // Extensions que les grammaires ne revendiquent pas.
    let ext = match ext.as_str() {
        "qml" | "mjs" | "cjs" | "jsonc" if s.find_syntax_by_extension(&ext).is_none() => "js",
        "phtml" | "inc" => "php",
        "service" | "desktop" | "conf" | "cfg" => "ini",
        e => e,
    };
    s.find_syntax_by_extension(&name)
        .or_else(|| s.find_syntax_by_extension(ext).filter(|_| !ext.is_empty()))
        .or_else(|| s.find_syntax_by_first_line(first))
        .filter(|x| x.name != "Plain Text")
}

pub struct Painter {
    hl: Highlighter<'static>,
    parse: ParseState,
    state: HighlightState,
}

impl Painter {
    pub fn new(path: &Path, first: &str) -> Option<Painter> {
        let l = language(path, first)?;
        let hl = Highlighter::new(theme());
        let state = HighlightState::new(&hl, ScopeStack::new());
        Some(Painter { hl, parse: ParseState::new(l), state })
    }

    /// Lignes à donner dans l'ordre, sans leur fin de ligne.
    pub fn line(&mut self, l: &str) -> Vec<Span> {
        let full = format!("{l}\n");
        let Ok(ops) = self.parse.parse_line(&full, set()) else { return vec![] };
        let mut out: Vec<Span> = vec![];
        let mut left = l.len();
        for (st, s) in HighlightIterator::new(&mut self.state, &ops, &full, &self.hl) {
            let n = s.len().min(left);
            left -= n;
            if n == 0 {
                continue;
            }
            match out.last_mut() {
                Some(x) if x.1 == st.foreground.r => x.0 += n as u16,
                _ => out.push((n as u16, st.foreground.r)),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classes(name: &str, src: &str) -> Vec<Vec<(String, u8)>> {
        let mut p = Painter::new(Path::new(name), src.lines().next().unwrap()).unwrap();
        src.lines()
            .map(|l| {
                let mut at = 0;
                p.line(l)
                    .into_iter()
                    .map(|(n, c)| {
                        at += n as usize;
                        (l[at - n as usize..at].trim().to_string(), c)
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn jetons() {
        assert!(CLASSES.iter().all(|s| ScopeSelectors::from_str(s).is_ok()));
        let has = |v: &[(String, u8)], s: &str, c: u8| assert!(v.iter().any(|x| x.0.contains(s) && x.1 == c), "{s} {c} : {v:?}");
        let v = classes("a.rs", "/* deux\nlignes */ fn main() { let x = \"é\"; }");
        has(&v[0], "deux", 1);
        has(&v[1], "lignes", 1);
        has(&v[1], "fn", 4);
        has(&v[1], "main", 5);
        has(&v[1], "é", 2);
        let v = classes("a.php", "<?php\nclass A { function f() { return 12; } }");
        has(&v[1], "return", 4);
        has(&v[1], "12", 3);
        assert!(Painter::new(Path::new("notes.txt"), "bonjour").is_none());
        for n in ["a.js", "a.ts", "a.tsx", "a.vue", "a.css", "a.html", "a.json", "a.toml", "a.yaml", "a.sql", "a.sh", "a.py", "a.qml", "a.lua", "a.md", "a.xml", "a.ini", "Dockerfile", "Makefile", "a.diff"] {
            assert!(Painter::new(Path::new(n), "").is_some(), "{n}");
        }
        assert!(Painter::new(Path::new("script"), "#!/bin/bash").is_some());
    }

    /// `cargo test --release debit -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn debit() {
        let php = "<?php\nclass A {\n    /** doc */\n    public function f(string $x): array {\n        $l = $x ? json_decode(\"a $x b\", true) : [];\n        return [$l['k'] ?? 12, 'z'];\n    }\n}\n".repeat(200);
        let js = "export async function f(a, b = 3) {\n  const { x } = await get(`/u/${a}`); // note\n  return x.map((y) => y * 2);\n}\n".repeat(200);
        for (name, s) in [("a.php", php.as_str()), ("a.php", php.as_str()), ("a.js", js.as_str()), ("app.rs", include_str!("app.rs"))] {
            let t = std::time::Instant::now();
            let mut p = Painter::new(Path::new(name), "").unwrap();
            let mut first = t.elapsed();
            for (i, l) in s.lines().enumerate() {
                p.line(l);
                if i == 60 {
                    first = t.elapsed();
                }
            }
            println!("{name} : 60 lignes {first:?}, {} lignes {:?}", s.lines().count(), t.elapsed());
        }
    }
}
