//! Interface languages, in the gettext format. The source texts are in English; the translations
//! are in `lang/*.po`, which any translation tool can edit (Poedit, Weblate, Crowdin…).
//!
//! - `tr!("Close")` gives a `&'static str`; `tr!("{n} items")` or `tr!("Copy of {}", x)` a
//!   `String`, like `format!`.
//! - `trn!(n, "{n} item", "{n} items")` picks the plural form of the language for `n`.
//! - `tr_noop!("Close")` marks a text kept in a constant; `tr(text)` translates it when shown.
//!
//! The `.po` files are compiled into the program. One found in the user's folder (see [`init`])
//! completes or corrects them, or adds a language, without compiling anything. Each use of a macro
//! remembers its translation: showing a text costs one atomic read.

pub use i18n_macros::{tr, trn};
use plural::Plural;
use std::collections::HashMap;
use std::fmt::{Display, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};

#[cfg(test)]
extern crate self as i18n;
mod plural;
include!("po.rs");
include!(concat!(env!("OUT_DIR"), "/built_in.rs"));

type Forms = &'static [&'static str];

pub struct BuiltIn {
    code: &'static str,
    plural: &'static str,
    texts: &'static [(&'static str, Forms)],
}

struct Language {
    code: String,
    plural: Plural,
    built_in: &'static [(&'static str, Forms)],
    /// From the user's folder; comes first.
    own: HashMap<String, Forms>,
}

/// The user's `.po` files.
static DIR: OnceLock<PathBuf> = OnceLock::new();
/// Languages are few, and changed by hand: they are never freed.
static CURRENT: LazyLock<AtomicPtr<Language>> = LazyLock::new(|| AtomicPtr::new(load(&std::env::var("ARCHCMD_LANG").unwrap_or_default())));

fn current() -> &'static Language {
    // SAFETY: only ever holds what `load` leaked.
    unsafe { &*CURRENT.load(Ordering::Acquire) }
}

fn leak(s: Vec<String>) -> Forms {
    Vec::leak(s.into_iter().map(|s| &*s.leak()).collect())
}

fn load(code: &str) -> *mut Language {
    let own = DIR.get().filter(|_| is_code(code)).and_then(|d| std::fs::read_to_string(d.join(format!("{code}.po"))).ok()).map(|s| parse(&s));
    for e in own.iter().flat_map(|p| &p.errors) {
        eprintln!("{code}.po: {e}");
    }
    let built_in = BUILT_IN.iter().find(|b| b.code == code);
    let header = own.as_ref().map(|p| p.plural.as_str()).filter(|p| !p.is_empty()).or(built_in.map(|b| b.plural)).unwrap_or("");
    let known = own.is_some() || built_in.is_some();
    Box::leak(Box::new(Language {
        code: if known { code } else { "en" }.into(),
        plural: Plural::new(header),
        built_in: built_in.map_or(&[], |b| b.texts),
        own: own.map(|p| p.texts.into_iter().map(|(k, v)| (k, leak(v))).collect()).unwrap_or_default(),
    }))
}

/// A file name, never a path.
fn is_code(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "_-@".contains(c))
}

/// To call first: where the user's `.po` files are, and the language ("en", "fr", "pt_BR"…).
/// Unknown: English.
pub fn init(dir: PathBuf, code: &str) {
    let _ = DIR.set(dir);
    set_lang(code);
}

pub fn set_lang(code: &str) {
    CURRENT.store(load(code), Ordering::Release);
}

pub fn code() -> &'static str {
    &current().code
}

/// Every language there is: its code, and its own name if the file gives it.
pub fn languages() -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = vec![("en".into(), "English".into())];
    let mut add = |code: String, name: Option<String>| match all.iter_mut().find(|l| l.0 == code) {
        Some(l) => l.1 = name.unwrap_or(std::mem::take(&mut l.1)),
        None => all.push((code.clone(), name.unwrap_or(code))),
    };
    for b in BUILT_IN {
        add(b.code.into(), search(b.texts, NAME).map(|v| v[0].into()));
    }
    for f in DIR.get().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path()) {
        let code = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if f.extension().is_some_and(|x| x == "po") && is_code(&code) {
            let po = parse(&std::fs::read_to_string(&f).unwrap_or_default());
            add(code, po.texts.into_iter().find(|t| t.0 == NAME).map(|t| t.1[0].clone()));
        }
    }
    all
}

/// Each language translates this by its own name.
const NAME: &str = "name of this language\u{4}English";

fn search(t: &'static [(&'static str, Forms)], key: &str) -> Option<Forms> {
    t.binary_search_by(|x| x.0.cmp(key)).ok().map(|i| t[i].1)
}

fn find(l: &'static Language, key: &str) -> Option<Forms> {
    l.own.get(key).copied().or_else(|| search(l.built_in, key))
}

/// Translates a text marked with `tr_noop!`; unknown, it stays as it is.
pub fn tr(key: &str) -> &str {
    find(current(), key).map_or(key, |f| f[0])
}

/// The form of a pair marked with `trn_noop!` that suits `n`.
pub fn trn(n: impl Count, pair: (&'static str, &'static str)) -> &'static str {
    plural(current(), find(current(), pair.0), n.count(), pair)
}

fn plural(l: &Language, forms: Option<Forms>, n: u64, pair: (&'static str, &'static str)) -> &'static str {
    match forms {
        Some(f) => f.get(l.plural.form(n)).unwrap_or(&f[f.len() - 1]),
        None if n == 1 => pair.0,
        None => pair.1,
    }
}

/// Marks a text for translation, without translating it.
#[macro_export]
macro_rules! tr_noop {
    ($s:literal) => {
        $s
    };
}
/// The same for a singular and its plural.
#[macro_export]
macro_rules! trn_noop {
    ($one:literal, $many:literal $(,)?) => {
        ($one, $many)
    };
}

/// A number that a text agrees with.
pub trait Count {
    fn count(&self) -> u64;
}
macro_rules! counts {
    ($($t:ty)*) => { $(impl Count for $t { fn count(&self) -> u64 { *self as u64 } })* };
}
counts!(u8 u16 u32 u64 usize i32 i64);
impl<T: Count> Count for &T {
    fn count(&self) -> u64 {
        (**self).count()
    }
}

/// `1.5` as the language writes it.
pub fn decimal(s: String) -> String {
    match tr(DECIMAL) {
        DECIMAL => s,
        sep => s.replace('.', sep.trim_matches(['1', '2'])),
    }
}
const DECIMAL: &str = "1.2";

/// What separates thousands.
pub fn thousands() -> &'static str {
    tr("1,234").trim_matches(['1', '2', '3', '4'])
}

// ---------------------------------------------------------------- behind the macros

#[doc(hidden)]
pub struct Found {
    lang: *const Language,
    forms: Option<Forms>,
}
// SAFETY: `lang` is only compared.
unsafe impl Sync for Found {}

/// What one use of a macro found, for the current language.
#[doc(hidden)]
pub struct Site(AtomicPtr<Found>);

impl Site {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Site {
        Site(AtomicPtr::new(std::ptr::null_mut()))
    }

    #[inline]
    fn get(&self, key: &'static str) -> (&'static Language, Option<Forms>) {
        let l = current();
        // SAFETY: null, or leaked by `fill`.
        match unsafe { self.0.load(Ordering::Acquire).as_ref() } {
            Some(f) if std::ptr::eq(f.lang, l) => (l, f.forms),
            _ => (l, self.fill(l, key)),
        }
    }

    #[cold]
    fn fill(&self, l: &'static Language, key: &'static str) -> Option<Forms> {
        // One at a time, so that two threads do not both leak.
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let forms = find(l, key);
        self.0.store(Box::leak(Box::new(Found { lang: l, forms })), Ordering::Release);
        forms
    }

    #[inline]
    pub fn one(&self, key: &'static str) -> &'static str {
        self.get(key).1.map_or(key, |f| f[0])
    }

    pub fn many(&self, n: &impl Count, one: &'static str, many: &'static str) -> &'static str {
        let (l, f) = self.get(one);
        plural(l, f, n.count(), (one, many))
    }
}

/// Puts the values in a text.
#[doc(hidden)]
pub fn fill(text: &str, values: &[(&str, &dyn Display)]) -> String {
    let (mut out, mut next, mut rest) = (String::with_capacity(text.len() + 16), 0usize, text);
    while let Some(i) = rest.find(['{', '}']) {
        out += &rest[..i];
        let two = rest.as_bytes().get(i + 1) == rest.as_bytes().get(i);
        let end = rest[i..].find('}').filter(|_| !two && rest.as_bytes()[i] == b'{');
        let Some(end) = end else {
            // `{{`, `}}`, or a stray brace.
            out += &rest[i..i + 1];
            rest = &rest[i + 1 + two as usize..];
            continue;
        };
        let name = rest[i + 1..i + end].split(':').next().unwrap_or("");
        let value = if name.is_empty() {
            next += 1;
            values.iter().find(|v| v.0.parse() == Ok(next - 1))
        } else {
            values.iter().find(|v| v.0 == name)
        };
        if let Some(v) = value {
            let _ = write!(out, "{}", v.1);
        }
        rest = &rest[i + end + 1..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_and_own_files() {
        let dir = std::env::temp_dir().join(format!("i18n-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let head = "msgid \"\"\nmsgstr \"\"\n\"Language: xx\\n\"\n\"Plural-Forms: nplurals=1; plural=0;\\n\"\n\n";
        std::fs::write(
            dir.join("xx.po"),
            format!(
                "{head}#, fuzzy\nmsgid \"Cancel\"\nmsgstr \"no\"\n\nmsgid \"Close\"\nmsgstr \"\"\n\"Z\"\n\"u\"\n\nmsgid \"{{}} item\"\nmsgid_plural \"{{}} items\"\nmsgstr[0] \"<{{}}>\"\n\n\
                 msgid \"Delete {{}} from {{}}?\"\nmsgstr \"{{1}}: {{0}}\"\n\nmsgid \"Delete {{}}?\"\nmsgstr \"{{oops}}\"\n"
            ),
        )
        .unwrap();
        init(dir.clone(), "fr");
        let n = 2;
        let all = || (tr!("Close"), tr!("Cancel"), trn!(n, "{} item", "{} items", n), tr!("Delete {} from {}?", "a", 1), tr!("Delete {}?", 'b'));
        assert_eq!(all(), ("Fermer", "Annuler", "2 éléments".into(), "Supprimer a de 1 ?".into(), "Supprimer b ?".into()));
        assert_eq!((tr("Trash"), tr("not in the files"), decimal("1.5".into())), ("Corbeille", "not in the files", "1,5".into()));
        set_lang("en");
        assert_eq!(all(), ("Close", "Cancel", "2 items".into(), "Delete a from 1?".into(), "Delete b?".into()));
        assert_eq!((decimal("1.5".into()), thousands()), ("1.5".into(), ","));
        // Fuzzy, or asking for an unknown value: the source text.
        set_lang("xx");
        assert_eq!(all(), ("Zu", "Cancel", "<2>".into(), "1: a".into(), "Delete b?".into()));
        assert_eq!(languages(), [("en", "English"), ("es", "Español"), ("fr", "Français"), ("xx", "xx")].map(|(a, b)| (a.to_string(), b.to_string())));
        set_lang("../xx");
        assert_eq!(code(), "en");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Every text of the template is translated, in every language of the program.
    #[test]
    fn complete() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../lang/");
        let pot = std::fs::read_to_string(format!("{dir}archcommander.pot")).unwrap();
        let count = pot.lines().filter(|l| l.starts_with("msgid \"")).count() - 1;
        for b in BUILT_IN {
            let po = parse(&std::fs::read_to_string(format!("{dir}{}.po", b.code)).unwrap());
            assert_eq!((b.texts.len(), po.errors), (count, vec![]), "{}: run lang/update.sh, then translate what is missing", b.code);
        }
    }

    #[test]
    fn values() {
        assert_eq!(fill("{{{a}}} {} {b:>4} {}", &[("a", &1), ("0", &"y"), ("b", &"x"), ("1", &"z")]), "{1} y x z");
        let (sub, more) = ("a", "b");
        assert_eq!(tr!("{sub}, {}{more} {:.1}", 1, 2.25), "a, 1b 2.2");
        assert_eq!(fill("} {", &[]), "} {");
        assert_eq!(holes("{} {{no}} {n:.1} {}"), ["0", "n", "1"]);
    }
}
