//! Documents texte (.docx, .odt) : une mise en forme légère, à la largeur de
//! l'aperçu. Titres, gras, listes et tableaux ; ni pages, ni polices du fichier.
//!
//! Le document est lu d'un coup (quelques millisecondes), mais seuls les
//! paragraphes à l'écran sont mis en page : la longueur ne compte pas.

use crate::theme::{alpha, mix, Theme};
use crate::util::thousands;
use crate::xml::{int, links, near, part, string, unzip, Xml, Zip};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{pos2, vec2, Align, FontFamily, FontId, Painter, Rect, Sense, Stroke, Ui};
use i18n::{tr, trn};
use std::collections::HashMap;
use std::path::Path;

pub fn is_doc(ext: &str) -> bool {
    ["docx", "docm", "dotx", "odt", "ott"].contains(&ext)
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Look {
    bold: bool,
    italic: bool,
    under: bool,
    strike: bool,
    link: bool,
    /// Image, dont seule la place est dite.
    aside: bool,
    /// Taille, en demi-points ; 0 : celle du texte courant.
    size: u16,
}

#[derive(Clone, Default, Debug)]
struct Para {
    text: String,
    /// Fin de chaque morceau dans `text`, et son allure.
    runs: Vec<(usize, Look)>,
    /// Niveau de titre ; 0 : texte courant.
    head: u8,
    /// Retrait et puce, ou numéro.
    item: Option<(u8, String)>,
    side: Side,
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Side {
    #[default]
    Left,
    Center,
    Right,
}

impl Para {
    fn push(&mut self, s: &str, l: Look) {
        if s.is_empty() {
            return;
        }
        self.text.push_str(s);
        match self.runs.last_mut() {
            Some(r) if r.1 == l => r.0 = self.text.len(),
            _ => self.runs.push((self.text.len(), l)),
        }
    }

    fn blank(&self) -> bool {
        self.text.trim().is_empty()
    }
}

struct Slot {
    paras: Vec<Para>,
    span: usize,
}

enum Block {
    Para(Para),
    /// Une ligne du tableau n° `table`.
    Row { table: usize, first: bool, cells: Vec<Slot> },
}

/// Ce que la lecture des deux formats remplit.
#[derive(Default)]
struct Build {
    blocks: Vec<Block>,
    /// Tableaux : longueur du plus long texte de chaque colonne.
    tables: Vec<Vec<f32>>,
    /// Tableaux imbriqués ouverts, et la ligne en cours du premier.
    depth: usize,
    row: Vec<Slot>,
    fresh: bool,
}

impl Build {
    fn para(&mut self, p: Para) {
        if self.depth > 0 {
            if let Some(s) = self.row.last_mut().filter(|_| !p.blank()) {
                s.paras.push(p);
            }
        } else if !p.blank() || matches!(self.blocks.last(), Some(Block::Para(l)) if !l.blank()) {
            // Des lignes vides à la suite n'en font qu'une.
            self.blocks.push(Block::Para(p));
        }
    }

    fn open_table(&mut self) {
        self.depth += 1;
        if self.depth == 1 {
            self.tables.push(vec![]);
            self.fresh = true;
        }
    }

    fn cell(&mut self) {
        if self.depth == 1 {
            self.row.push(Slot { paras: vec![], span: 1 });
        }
    }

    fn close_row(&mut self) {
        if self.depth != 1 {
            return;
        }
        let cells = std::mem::take(&mut self.row);
        let w = self.tables.last_mut().unwrap();
        let mut at = 0;
        for c in &cells {
            w.resize(w.len().max(at + c.span), 0.0);
            let long = c.paras.iter().flat_map(|p| p.text.lines()).map(|l| l.chars().count()).max().unwrap_or(0) as f32;
            // Une case à cheval sur plusieurs colonnes ne dit rien de chacune.
            if c.span == 1 {
                w[at] = w[at].max(long);
            }
            at += c.span;
        }
        if cells.iter().any(|c| !c.paras.is_empty()) {
            self.blocks.push(Block::Row { table: self.tables.len() - 1, first: std::mem::take(&mut self.fresh), cells });
        }
    }
}

// -------------------------------------------------------------------- docx

#[derive(Clone, Default)]
struct Style {
    base: String,
    head: Option<u8>,
    bold: Option<bool>,
    italic: Option<bool>,
    size: Option<u16>,
    side: Option<Side>,
    list: Option<(usize, usize)>,
}

impl Style {
    /// Complète avec le style dont celui-ci hérite.
    fn over(self, b: &Style) -> Style {
        Style {
            base: b.base.clone(),
            head: self.head.or(b.head),
            bold: self.bold.or(b.bold),
            italic: self.italic.or(b.italic),
            size: self.size.or(b.size),
            side: self.side.or(b.side),
            list: self.list.or(b.list),
        }
    }
}

fn resolve(all: &HashMap<String, Style>, id: &str) -> Style {
    let mut s = all.get(id).cloned().unwrap_or_default();
    for _ in 0..12 {
        let Some(b) = all.get(&s.base).filter(|_| !s.base.is_empty()) else { break };
        s = s.over(b);
    }
    s
}

fn on(a: &[u8]) -> bool {
    !matches!(near(a, "val"), Some(b"0" | b"false" | b"none" | b"off"))
}

fn side(v: Option<&[u8]>) -> Option<Side> {
    Some(match v? {
        b"center" => Side::Center,
        b"right" | b"end" => Side::Right,
        _ => Side::Left,
    })
}

/// Styles du document, et la taille courante qu'il annonce.
fn docx_styles(b: &[u8]) -> HashMap<String, Style> {
    let mut all = HashMap::new();
    let mut now: Option<(String, Style)> = None;
    for t in Xml::new(b) {
        if t.close {
            if t.name == b"style"
                && let Some((k, s)) = now.take()
            {
                all.insert(k, s);
            }
            continue;
        }
        let v = near(t.attrs, "val");
        if t.name == b"style" {
            now = near(t.attrs, "styleId").map(|i| (string(i), Style::default()));
            continue;
        }
        let Some((_, s)) = &mut now else { continue };
        let level = |s: &Style| s.list.unwrap_or_default();
        match t.name {
            b"name" => {
                let n = v.map(string).unwrap_or_default().to_lowercase();
                s.head = match n.as_str() {
                    "title" => Some(1),
                    "subtitle" => Some(3),
                    n => n.strip_prefix("heading ").and_then(|n| n.parse().ok()),
                };
            }
            b"outlineLvl" => s.head = s.head.or(v.and_then(int).filter(|n| *n < 9).map(|n| n as u8 + 1)),
            b"basedOn" => s.base = v.map(string).unwrap_or_default(),
            b"b" => s.bold = Some(on(t.attrs)),
            b"i" => s.italic = Some(on(t.attrs)),
            b"sz" => s.size = v.and_then(int).map(|n| n as u16),
            b"jc" => s.side = side(v),
            b"numId" => s.list = Some((v.and_then(int).unwrap_or(0), level(s).1)),
            b"ilvl" => s.list = Some((level(s).0, v.and_then(int).unwrap_or(0).min(8))),
            _ => {}
        }
    }
    all
}

#[derive(Clone, Default)]
struct Level {
    kind: String,
    text: String,
    start: usize,
}

/// Listes : à quel modèle renvoie chaque numéro, et les niveaux des modèles.
#[derive(Default)]
struct Lists {
    of: HashMap<usize, usize>,
    models: HashMap<usize, Vec<Level>>,
    counts: HashMap<usize, [usize; 9]>,
}

fn roman(mut n: usize) -> String {
    let mut s = String::new();
    for (v, r) in [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] {
        while n >= v && s.len() < 20 {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

fn count(n: usize, kind: &str) -> String {
    let letter = || ((b'a' + (n.max(1) - 1) as u8 % 26) as char).to_string().repeat((n.max(1) - 1) / 26 % 8 + 1);
    match kind {
        "lowerLetter" | "a" => letter(),
        "upperLetter" | "A" => letter().to_uppercase(),
        "lowerRoman" | "i" => roman(n),
        "upperRoman" | "I" => roman(n).to_uppercase(),
        _ => n.to_string(),
    }
}

fn bullet(level: usize) -> String {
    ["•", "◦", "▪"][level % 3].into()
}

impl Lists {
    fn read(b: &[u8]) -> Lists {
        let mut l = Lists::default();
        let (mut model, mut num) = (None, None);
        for t in Xml::new(b).filter(|t| !t.close) {
            let v = near(t.attrs, "val");
            let last = model.and_then(|m| l.models.get_mut(&m)).and_then(|v| v.last_mut());
            match (t.name, last) {
                (b"abstractNum", _) => {
                    model = near(t.attrs, "abstractNumId").and_then(int);
                    l.models.insert(model.unwrap_or(0), vec![]);
                }
                (b"lvl", _) => {
                    if let Some(v) = model.and_then(|m| l.models.get_mut(&m)) {
                        v.push(Level { start: 1, ..Default::default() });
                    }
                }
                (b"numFmt", Some(x)) => x.kind = v.map(string).unwrap_or_default(),
                (b"lvlText", Some(x)) => x.text = v.map(string).unwrap_or_default(),
                (b"start", Some(x)) => x.start = v.and_then(int).unwrap_or(1),
                (b"num", _) => (num, model) = (near(t.attrs, "numId").and_then(int), None),
                (b"abstractNumId", _) => {
                    if let (Some(n), Some(m)) = (num, v.and_then(int)) {
                        l.of.insert(n, m);
                    }
                }
                _ => {}
            }
        }
        l
    }

    /// Puce ou numéro du prochain élément.
    fn next(&mut self, (num, level): (usize, usize)) -> Option<String> {
        let id = *self.of.get(&num)?;
        let m = self.models.get(&id)?;
        let l = m.get(level)?;
        if l.kind == "bullet" {
            return Some(bullet(level));
        }
        let c = self.counts.entry(id).or_insert([0; 9]);
        c[level] = if c[level] == 0 { l.start } else { c[level] + 1 };
        c[level + 1..].fill(0);
        let mut s = l.text.clone();
        for i in 0..=level {
            if let Some(m) = m.get(i) {
                s = s.replace(&format!("%{}", i + 1), &count(c[i].max(1), &m.kind));
            }
        }
        Some(if l.kind == "none" { String::new() } else { s })
    }
}

fn docx(z: &mut Zip) -> Option<Build> {
    let main = links(z, "").into_iter().find(|l| l.1 == "officeDocument").map_or("word/document.xml".into(), |l| l.2);
    let b = part(z, &main)?;
    let to = links(z, &main);
    let mut get = |k: &str| to.iter().find(|l| l.1 == k).and_then(|l| part(z, &l.2)).unwrap_or_default();
    let styles = docx_styles(&get("styles"));
    let mut lists = Lists::read(&get("numbering"));

    let mut out = Build::default();
    /// Paragraphe ouvert : une zone de texte en contient d'autres.
    #[derive(Default)]
    struct Open {
        para: Para,
        style: Style,
        list: (Option<usize>, Option<usize>),
        /// Dans ses réglages : leur « rPr » ne concerne que la marque de fin.
        props: bool,
        look: Look,
        run: bool,
    }
    let mut open: Vec<Open> = vec![];
    let (mut skip, mut link) = (0usize, false);
    let mut x = Xml::new(&b);
    while let Some(t) = x.next() {
        // Même contenu, redit pour les anciennes versions.
        if t.name == b"Fallback" {
            if t.close { skip = skip.saturating_sub(1) } else { skip += !t.empty as usize }
            continue;
        }
        if skip > 0 {
            continue;
        }
        let v = near(t.attrs, "val");
        match (t.name, t.close) {
            (b"p", false) => {
                if t.empty { out.para(Para::default()) } else { open.push(Open::default()) }
                continue;
            }
            (b"p", true) => {
                let Some(mut o) = open.pop() else { continue };
                let list = o.style.list.unwrap_or_default();
                let list = (o.list.0.unwrap_or(list.0), o.list.1.unwrap_or(list.1).min(8));
                o.para.head = o.style.head.unwrap_or(0);
                o.para.side = o.para.side_or(o.style.side);
                if list.0 > 0 && !o.para.blank() {
                    o.para.item = lists.next(list).map(|m| (list.1 as u8, m));
                }
                out.para(o.para);
                continue;
            }
            (b"tbl", false) => out.open_table(),
            (b"tbl", true) => out.depth = out.depth.saturating_sub(1),
            (b"tc", false) => out.cell(),
            (b"tr", true) => out.close_row(),
            (b"gridSpan", false) if out.depth == 1 => {
                if let Some(s) = out.row.last_mut() {
                    s.span = v.and_then(int).unwrap_or(1).clamp(1, 64);
                }
            }
            (b"hyperlink", c) => link = !c && !t.empty,
            _ => {}
        }
        let Some(o) = open.last_mut() else { continue };
        match (t.name, t.close) {
            (b"pPr", c) => o.props = !c && !t.empty,
            (b"pStyle", false) => o.style = resolve(&styles, &v.map(string).unwrap_or_default()),
            (b"numId", false) => o.list.0 = v.and_then(int),
            (b"ilvl", false) => o.list.1 = v.and_then(int),
            (b"outlineLvl", false) => o.style.head = v.and_then(int).filter(|n| *n < 9).map(|n| n as u8 + 1),
            (b"jc", false) if o.props => o.style.side = side(v),
            (b"r", false) => {
                o.run = true;
                o.look = Look { bold: o.style.bold == Some(true), italic: o.style.italic == Some(true), size: o.style.size.unwrap_or(0), link, ..Default::default() };
            }
            (b"r", true) => o.run = false,
            _ if !o.run => {}
            (b"rStyle", false) => {
                let s = resolve(&styles, &v.map(string).unwrap_or_default());
                o.look.bold = s.bold.unwrap_or(o.look.bold);
                o.look.italic = s.italic.unwrap_or(o.look.italic);
                o.look.size = s.size.unwrap_or(o.look.size);
            }
            (b"b", false) => o.look.bold = on(t.attrs),
            (b"i", false) => o.look.italic = on(t.attrs),
            (b"u", false) => o.look.under = on(t.attrs),
            (b"strike" | b"dstrike", false) => o.look.strike = on(t.attrs),
            (b"sz", false) => o.look.size = v.and_then(int).unwrap_or(0) as u16,
            (b"t", false) if !t.empty => {
                let s = string(x.text());
                o.para.push(&s, o.look);
            }
            (b"tab", false) => o.para.push("\t", o.look),
            (b"noBreakHyphen", false) => o.para.push("-", o.look),
            (b"br" | b"cr", false) if near(t.attrs, "type").is_none_or(|t| t == b"textWrapping") => o.para.push("\n", o.look),
            (b"blip" | b"imagedata", false) => o.para.push(tr!("[image]"), Look { aside: true, ..Default::default() }),
            _ => {}
        }
    }
    Some(out)
}

impl Para {
    fn side_or(&self, s: Option<Side>) -> Side {
        s.unwrap_or(self.side)
    }
}

// --------------------------------------------------------------------- odt

#[derive(Clone, Default)]
struct Odt {
    base: String,
    bold: Option<bool>,
    italic: Option<bool>,
    under: bool,
    strike: bool,
    size: Option<u16>,
    side: Option<Side>,
}

/// Styles, et listes : genre de chaque niveau, vide pour une puce.
fn odt_styles(b: &[u8], all: &mut HashMap<String, Odt>, lists: &mut HashMap<String, Vec<String>>) {
    let (mut now, mut list) = (None::<(String, Odt)>, None::<String>);
    for t in Xml::new(b) {
        match (t.name, t.close) {
            (b"style", false) => {
                let s = near(t.attrs, "name").map(|n| (string(n), Odt { base: near(t.attrs, "parent-style-name").map(string).unwrap_or_default(), ..Default::default() }));
                match s {
                    Some((k, s)) if t.empty => drop(all.insert(k, s)),
                    s => now = s,
                }
            }
            (b"style", true) => all.extend(now.take()),
            (b"list-style", false) => {
                list = near(t.attrs, "name").map(string);
                lists.extend(list.clone().map(|l| (l, vec![])));
            }
            (b"list-level-style-bullet" | b"list-level-style-number", false) => {
                if let Some(l) = list.as_ref().and_then(|l| lists.get_mut(l)) {
                    let suffix = near(t.attrs, "num-suffix").map(string).unwrap_or_default();
                    l.push(near(t.attrs, "num-format").filter(|f| !f.is_empty()).map_or(String::new(), |f| string(f) + &suffix));
                }
            }
            (b"text-properties", false) => {
                let Some((_, s)) = &mut now else { continue };
                s.bold = near(t.attrs, "font-weight").map(|w| w == b"bold" || int(w).is_some_and(|w| w >= 600)).or(s.bold);
                s.italic = near(t.attrs, "font-style").map(|w| w != b"normal").or(s.italic);
                s.under |= near(t.attrs, "text-underline-style").is_some_and(|w| w != b"none");
                s.strike |= near(t.attrs, "text-line-through-style").is_some_and(|w| w != b"none");
                s.size = near(t.attrs, "font-size").and_then(|w| std::str::from_utf8(w.strip_suffix(b"pt")?).ok()?.parse::<f32>().ok()).map(|n| (n * 2.0) as u16).or(s.size);
            }
            (b"paragraph-properties", false) => {
                if let Some((_, s)) = &mut now {
                    s.side = side(near(t.attrs, "text-align")).or(s.side);
                }
            }
            _ => {}
        }
    }
}

fn odt(z: &mut Zip) -> Option<Build> {
    let b = part(z, "content.xml")?;
    let (mut all, mut lists) = (HashMap::new(), HashMap::new());
    odt_styles(&part(z, "styles.xml").unwrap_or_default(), &mut all, &mut lists);
    odt_styles(&b, &mut all, &mut lists);
    let get = |a: &[u8]| {
        let mut s: Odt = near(a, "style-name").and_then(|n| all.get(&string(n))).cloned().unwrap_or_default();
        for _ in 0..12 {
            let Some(b) = all.get(&s.base).filter(|_| !s.base.is_empty()) else { break };
            s = Odt { base: b.base.clone(), bold: s.bold.or(b.bold), italic: s.italic.or(b.italic), under: s.under || b.under, strike: s.strike || b.strike, size: s.size.or(b.size), side: s.side.or(b.side) };
        }
        s
    };
    let look = |s: &Odt, l: Look| Look { bold: s.bold.unwrap_or(l.bold), italic: s.italic.unwrap_or(l.italic), under: s.under || l.under, strike: s.strike || l.strike, size: s.size.unwrap_or(l.size), ..l };

    let mut out = Build::default();
    let mut open: Vec<(Para, Vec<Look>)> = vec![];
    // Listes ouvertes : style, et rang du dernier élément.
    let mut nest: Vec<(String, usize)> = vec![];
    let (mut mark, mut skip) = (None, 0usize);
    let mut x = Xml::new(&b);
    while let Some(t) = x.next() {
        // Commentaires et textes supprimés.
        if matches!(t.name, b"annotation" | b"tracked-changes" | b"note-citation" | b"note-body") {
            if t.close { skip = skip.saturating_sub(1) } else { skip += !t.empty as usize }
        } else if skip == 0 {
            match (t.name, t.close) {
                (b"p" | b"h", false) => {
                    let s = get(t.attrs);
                    let head = if t.name == b"h" { near(t.attrs, "outline-level").and_then(int).unwrap_or(1).clamp(1, 9) as u8 } else { 0 };
                    let p = Para { head, side: s.side.unwrap_or_default(), item: mark.take(), ..Default::default() };
                    if t.empty { out.para(p) } else { open.push((p, vec![look(&s, Look::default())])) }
                }
                (b"p" | b"h", true) => {
                    if let Some((p, _)) = open.pop() {
                        out.para(p);
                    }
                }
                (b"list", false) if !t.empty => {
                    let name = near(t.attrs, "style-name").map(string).or_else(|| nest.last().map(|n| n.0.clone())).unwrap_or_default();
                    nest.push((name, 0));
                }
                (b"list", true) => drop(nest.pop()),
                (b"list-item", false) => {
                    let level = nest.len().max(1) - 1;
                    if let Some((l, n)) = nest.last_mut() {
                        *n += 1;
                        let f = lists.get(l).and_then(|v| v.get(level)).map_or("", |s| s);
                        mark = Some((level as u8, if f.is_empty() { bullet(level) } else { count(*n, &f[..1]) + &f[1..] }));
                    }
                }
                (b"table", false) if !t.empty => out.open_table(),
                (b"table", true) => out.depth = out.depth.saturating_sub(1),
                (b"table-cell", false) => {
                    out.cell();
                    if out.depth == 1
                        && let Some(s) = out.row.last_mut()
                    {
                        s.span = near(t.attrs, "number-columns-spanned").and_then(int).unwrap_or(1).clamp(1, 64);
                    }
                }
                (b"table-row", true) => out.close_row(),
                _ => {}
            }
            if let Some((p, l)) = open.last_mut() {
                let now = *l.last().unwrap();
                match (t.name, t.close) {
                    (b"span", false) if !t.empty => l.push(look(&get(t.attrs), now)),
                    (b"a", false) if !t.empty => l.push(Look { link: true, ..now }),
                    (b"span" | b"a", true) if l.len() > 1 => drop(l.pop()),
                    (b"s", false) => p.push(&" ".repeat(near(t.attrs, "c").and_then(int).unwrap_or(1).min(200)), now),
                    (b"tab", false) => p.push("\t", now),
                    (b"line-break", false) => p.push("\n", now),
                    (b"image", false) => p.push(tr!("[image]"), Look { aside: true, ..Default::default() }),
                    _ => {}
                }
            }
        }
        if skip == 0
            && let Some((p, l)) = open.last_mut()
        {
            let r = x.text();
            if !r.is_empty() {
                p.push(&string(r).replace(['\n', '\r', '\t'], " "), *l.last().unwrap());
            }
        }
    }
    Some(out)
}

// --------------------------------------------------------------- affichage

pub struct Doc {
    blocks: Vec<Block>,
    tables: Vec<Vec<f32>>,
    /// Taille du texte courant du fichier, en demi-points.
    base: u16,
    words: usize,
    /// Hauteurs à la largeur et à la taille données ; négative : estimée.
    tall: Vec<f32>,
    fit: (f32, f32),
    /// Premier bloc à l'écran, et ce qui en est déjà passé.
    top: (usize, f32),
    view: f32,
    find: Option<regex::Regex>,
    hit: Option<usize>,
    lost: bool,
}

/// `None` : pas un document lisible. `Err` : message pour l'utilisateur.
pub fn open(p: &Path) -> Option<Result<Doc, String>> {
    let Some(mut z) = unzip(p) else {
        return crate::xml::locked(p).then(|| Err(tr!("Password-protected document").into()));
    };
    let odf = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("odt") || e.eq_ignore_ascii_case("ott"));
    Some(Ok(Doc::new(if odf { odt(&mut z) } else { docx(&mut z) }?)))
}

fn paras(b: &Block) -> Box<dyn Iterator<Item = &Para> + '_> {
    match b {
        Block::Para(p) => Box::new(std::iter::once(p)),
        Block::Row { cells, .. } => Box::new(cells.iter().flat_map(|c| &c.paras)),
    }
}

impl Doc {
    fn new(b: Build) -> Doc {
        let mut sizes: HashMap<u16, usize> = HashMap::new();
        let mut words = 0;
        for p in b.blocks.iter().flat_map(paras) {
            words += p.text.split_whitespace().count();
            let mut from = 0;
            for (end, l) in &p.runs {
                if p.head == 0 && l.size > 0 {
                    *sizes.entry(l.size).or_default() += end - from;
                }
                from = *end;
            }
        }
        let base = sizes.into_iter().max_by_key(|s| s.1).map_or(0, |s| s.0);
        Doc { blocks: b.blocks, tables: b.tables, base, words, tall: vec![], fit: (0.0, 0.0), top: (0, 0.0), view: 400.0, find: None, hit: None, lost: false }
    }

    /// Le texte seul.
    pub fn text(&self) -> String {
        let mut o = String::new();
        for b in &self.blocks {
            match b {
                Block::Para(p) => {
                    if let Some((l, m)) = &p.item {
                        o += &"  ".repeat(*l as usize);
                        o += m;
                        o.push(' ');
                    }
                    o += &p.text;
                }
                Block::Row { cells, .. } => {
                    let c: Vec<String> = cells.iter().map(|c| c.paras.iter().map(|p| p.text.replace('\n', " ")).collect::<Vec<_>>().join(" ")).collect();
                    o += &c.join(" │ ");
                }
            }
            o.push('\n');
        }
        o
    }

    /// Avance de `y` points et de `pages`.
    pub fn go(&mut self, y: f32, pages: f32) {
        self.top.1 += y + pages * self.view;
    }

    pub fn home(&mut self) {
        self.top = (0, 0.0);
    }

    pub fn end(&mut self) {
        self.top = (self.blocks.len().max(1) - 1, 1e6);
    }

    /// Un autre texte à chercher : repartir du début.
    pub fn restart(&mut self) {
        self.hit = None;
    }

    /// Prochain bloc qui contient ce texte.
    pub fn search(&mut self, needle: &str, back: bool) {
        self.find = regex::RegexBuilder::new(&regex::escape(needle)).case_insensitive(true).build().ok().filter(|_| !needle.is_empty());
        let Some(re) = &self.find else { return };
        let is = |i: &usize| paras(&self.blocks[*i]).any(|p| re.is_match(&p.text));
        let r = match (self.hit, back) {
            (Some(h), true) => (0..h).rev().find(is),
            (Some(h), false) => (h + 1..self.blocks.len()).find(is),
            (None, true) => (0..self.blocks.len()).rev().find(is),
            (None, false) => (0..self.blocks.len()).find(is),
        };
        self.lost = r.is_none();
        if let Some(r) = r {
            (self.hit, self.top) = (Some(r), (r, -self.view / 3.0));
        }
    }

    fn job(&self, p: &Para, w: f32, size: f32, th: &Theme, bold: bool) -> LayoutJob {
        let scale = [1.0, 1.65, 1.4, 1.22, 1.1][p.head.min(4) as usize];
        let mut j = LayoutJob { wrap: TextWrapping { max_width: w.max(20.0), ..Default::default() }, ..Default::default() };
        j.halign = match p.side {
            Side::Left => Align::LEFT,
            Side::Center => Align::Center,
            Side::Right => Align::RIGHT,
        };
        let format = |l: &Look| {
            // Les tailles du fichier, ramenées à la nôtre.
            let k = if p.head > 0 || l.size == 0 || self.base == 0 { scale } else { (l.size as f32 / self.base as f32).clamp(0.85, 1.8) };
            let s = (size * k * 2.0).round() / 2.0;
            let font = if p.head > 0 && p.head < 4 { crate::flair::bold(s) } else if p.head > 0 || l.bold || bold { crate::flair::semi(s) } else { FontId::new(s, FontFamily::Proportional) };
            let ink = if l.aside { th.dim } else if l.link { th.accent } else if p.head > 0 || l.bold || bold { th.bright } else { th.text };
            let line = |on: bool| if on { Stroke::new(1.0, alpha(ink, 0.7)) } else { Stroke::NONE };
            TextFormat { font_id: font, color: ink, italics: l.italic || l.aside, underline: line(l.under || l.link), strikethrough: line(l.strike), line_height: Some((s * if p.head > 0 { 1.3 } else { 1.5 }).round()), ..Default::default() }
        };
        let hits: Vec<_> = self.find.iter().flat_map(|re| re.find_iter(&p.text)).map(|m| m.range()).collect();
        if p.head > 0
            && let Some((_, m)) = p.item.as_ref().filter(|i| !i.1.is_empty())
        {
            j.append(&format!("{m} "), 0.0, format(&Look::default()));
        }
        let mut from = 0;
        for (end, l) in &p.runs {
            let f = format(l);
            // Découpé là où commence et finit chaque texte trouvé.
            let mut at = from;
            for h in hits.iter().filter(|h| h.end > from && h.start < *end) {
                let (a, b) = (h.start.max(at), h.end.min(*end));
                if a > at {
                    j.append(&p.text[at..a], 0.0, f.clone());
                }
                j.append(&p.text[a..b], 0.0, TextFormat { background: alpha(th.yellow, 0.35), ..f.clone() });
                at = b;
            }
            if at < *end {
                j.append(&p.text[at..*end], 0.0, f);
            }
            from = *end;
        }
        j
    }

    /// Dessine un paragraphe en `at`, ou le mesure seulement. Rend sa hauteur.
    fn para(&self, p: &Painter, q: &Para, at: egui::Pos2, w: f32, size: f32, th: &Theme, bold: bool, draw: bool) -> f32 {
        let mut x = 0.0;
        if q.head == 0
            && let Some((l, m)) = &q.item
        {
            let f = FontId::proportional(size);
            let g = p.layout_no_wrap(m.clone(), f, th.accent);
            let step = size * 1.5;
            x = (*l as f32 * step).min(w * 0.4);
            let room = step.max(g.size().x + size * 0.5);
            if draw {
                let drop = ((size * 1.5).round() - g.size().y) / 2.0;
                p.galley(pos2(at.x + x + room - g.size().x - size * 0.5, at.y + drop), g, th.accent);
            }
            x += room;
        }
        let g = p.layout_job(self.job(q, w - x, size, th, bold));
        let h = g.size().y;
        if draw {
            let ax = match q.side {
                Side::Left => at.x + x,
                Side::Center => at.x + (x + w) / 2.0,
                Side::Right => at.x + w,
            };
            p.galley(pos2(ax, at.y), g, th.text);
        }
        h
    }

    /// Largeurs des colonnes : leur texte s'il tient, sinon les plus longues se replient.
    fn columns(&self, table: usize, w: f32, size: f32) -> Vec<f32> {
        let want: Vec<f32> = self.tables[table].iter().map(|n| n.clamp(2.0, 400.0) * size * 0.56 + 18.0).collect();
        if want.iter().sum::<f32>() <= w {
            return want;
        }
        // Le plafond commun qui fait tout tenir.
        let (mut left, mut n, mut cap) = (w, want.len(), w);
        let mut v = want.clone();
        v.sort_by(f32::total_cmp);
        for x in v {
            cap = left / n as f32;
            if x > cap {
                break;
            }
            (left, n) = (left - x, n - 1);
        }
        want.iter().map(|x| x.min(cap)).collect()
    }

    /// Dessine ou mesure un bloc. Rend sa hauteur, espaces compris.
    fn block(&self, p: &Painter, i: usize, at: egui::Pos2, w: f32, size: f32, th: &Theme, draw: bool) -> f32 {
        match &self.blocks[i] {
            Block::Para(q) if q.blank() => (size * 0.7).round(),
            Block::Para(q) => {
                let list = q.item.is_some() && q.head == 0;
                let before = if q.head > 0 && i > 0 { size * 0.9 } else { 0.0 };
                let after = if list { size * 0.2 } else { size * 0.55 };
                let h = self.para(p, q, at + vec2(0.0, before), w, size, th, false, draw);
                (before + h + after).round()
            }
            Block::Row { table, first, cells } => {
                const PAD: egui::Vec2 = vec2(9.0, 5.0);
                let cols = self.columns(*table, w, size);
                let last = !matches!(self.blocks.get(i + 1), Some(Block::Row { table: t, .. }) if t == table);
                // Un tableau se détache de ce qui le précède.
                let gap = if *first && i > 0 { (size * 0.5).round() } else { 0.0 };
                let at = at + vec2(0.0, gap);
                let place = |draw: bool| {
                    let (mut x, mut c, mut tall) = (0.0, 0, size * 1.5);
                    for s in cells {
                        let cw: f32 = cols[c..(c + s.span).min(cols.len())].iter().sum();
                        let mut y = PAD.y;
                        for q in &s.paras {
                            y += self.para(p, q, at + vec2(x + PAD.x, y), cw - 2.0 * PAD.x, size, th, *first, draw);
                        }
                        tall = tall.max(y + PAD.y);
                        (x, c) = (x + cw, c + s.span);
                    }
                    tall.round()
                };
                let h = place(false);
                if draw {
                    let r = Rect::from_min_size(at, vec2(cols.iter().sum(), h));
                    if *first {
                        p.rect_filled(r, 0.0, mix(th.bg, th.text, 0.06));
                    }
                    let line = Stroke::new(1.0, mix(th.bg, th.text, 0.16));
                    if *first {
                        p.hline(r.x_range(), r.top(), line);
                    }
                    p.hline(r.x_range(), r.bottom(), line);
                    let (mut x, mut c) = (r.left(), 0);
                    p.vline(x, r.y_range(), line);
                    for s in cells {
                        x += cols[c..(c + s.span).min(cols.len())].iter().sum::<f32>();
                        c += s.span;
                        p.vline(x, r.y_range(), line);
                    }
                    place(true);
                }
                gap + h + if last { size } else { 0.0 }
            }
        }
    }

    /// Hauteur probable, avant de l'avoir mis en page.
    fn guess(&self, i: usize, w: f32, size: f32) -> f32 {
        let lines = |n: usize, w: f32| (n as f32 * size * 0.52 / w.max(40.0)).ceil().max(1.0) * size * 1.5;
        match &self.blocks[i] {
            Block::Para(p) if p.blank() => size * 0.7,
            Block::Para(p) => lines(p.text.len(), w) + size * if p.head > 0 { 2.0 } else { 0.55 },
            Block::Row { cells, .. } => cells.iter().map(|c| lines(c.paras.iter().map(|p| p.text.len()).sum(), w / cells.len().max(1) as f32)).fold(0.0, f32::max) + 10.0,
        }
    }

    /// Affiche et rend l'état pour le pied de page.
    pub fn ui(&mut self, ui: &mut Ui, area: Rect, th: &Theme, size: f32) -> String {
        let ctx = ui.ctx().clone();
        let p = ui.painter_at(area);
        self.view = area.height() * 0.9;
        if self.blocks.is_empty() {
            p.text(area.center(), egui::Align2::CENTER_CENTER, tr!("Empty document"), FontId::proportional(size), th.dim);
            return String::new();
        }
        // Une ligne trop longue se lit mal : au-delà, le texte est centré.
        let w = (area.width() - 44.0).clamp(80.0, size * 52.0).round();
        let left = (area.center().x - w / 2.0).round();
        if self.fit != (w, size) {
            self.fit = (w, size);
            self.tall = (0..self.blocks.len()).map(|i| -self.guess(i, w, size)).collect();
        }
        let resp = ui.interact(area, ui.scope_id().with("document"), Sense::hover());
        if resp.contains_pointer() {
            self.top.1 -= crate::wheel::take(&ctx).y;
        }
        const AIR: f32 = 16.0;
        let n = self.blocks.len();
        let at = pos2(left, 0.0);
        let mut tall = std::mem::take(&mut self.tall);
        // Un grand saut se contente des estimations : ne pas mettre en page tout
        // ce qu'il traverse.
        let far = area.height() * 3.0;
        let mut know = |i: usize, left: f32| {
            if left.abs() > far {
                return tall[i].abs();
            }
            if tall[i] <= 0.0 {
                tall[i] = self.block(&p, i, at, w, size, th, false).max(1.0);
            }
            tall[i]
        };
        // Rattache la position au bloc réellement en haut de l'écran.
        let (mut i, mut y) = self.top;
        let mut settle = |i: &mut usize, y: &mut f32| {
            while *y < 0.0 && *i > 0 {
                *i -= 1;
                *y += know(*i, *y);
            }
            while *i + 1 < n {
                let h = know(*i, *y);
                if *y < h {
                    break;
                }
                *y -= h;
                *i += 1;
            }
        };
        settle(&mut i, &mut y);
        let mut stop = false;
        if i == 0 && y < 0.0 {
            (y, stop) = (0.0, true);
        }
        // Ne pas défiler au-delà de la fin.
        let (mut k, mut end) = (i, AIR - y);
        while k < n && end < area.height() {
            if tall[k] <= 0.0 {
                tall[k] = self.block(&p, k, at, w, size, th, false).max(1.0);
            }
            end += tall[k];
            k += 1;
        }
        if k == n && end + AIR < area.height() && (i > 0 || y > 0.0) {
            y -= area.height() - end - AIR;
            stop = true;
            while y < 0.0 && i > 0 {
                i -= 1;
                if tall[i] <= 0.0 {
                    tall[i] = self.block(&p, i, at, w, size, th, false).max(1.0);
                }
                y += tall[i];
            }
            y = y.max(0.0);
        }
        if stop {
            crate::wheel::stop(&ctx);
        }
        self.top = (i, y);

        let mut sy = area.top() + AIR - y;
        for k in i..n {
            if sy > area.bottom() {
                break;
            }
            if self.hit == Some(k) {
                let h = tall[k].abs();
                p.rect_filled(Rect::from_min_size(pos2(left - 14.0, sy), vec2(3.0, h)), 1.5, th.accent);
            }
            tall[k] = self.block(&p, k, pos2(left, sy.round()), w, size, th, true).max(1.0);
            sy += tall[k];
        }

        // Barre : la hauteur totale est estimée, puis se précise.
        let all = tall.iter().map(|h| h.abs()).sum::<f32>() + 2.0 * AIR;
        let was = tall[..i].iter().map(|h| h.abs()).sum::<f32>() + y;
        let mut off = vec2(0.0, was.min((all - area.height()).max(0.0)));
        let held = off.y;
        crate::sheet::bars(ui, area, vec2(area.width(), all), &mut off, th);
        if off.y != held {
            let mut y = off.y;
            let mut i = 0;
            while i + 1 < n && y >= tall[i].abs() {
                y -= tall[i].abs();
                i += 1;
            }
            self.top = (i, y);
            ctx.request_repaint();
        }
        self.tall = tall;
        let s = trn!(self.words, "{} word", "{} words", thousands(self.words as u64));
        if self.lost { tr!("Nothing more found   {s}") } else { s }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn file(name: &str, parts: &[(&str, &str)]) -> std::path::PathBuf {
        let f = std::env::temp_dir().join(format!("ac-{}-{name}", std::process::id()));
        let mut z = zip::ZipWriter::new(std::fs::File::create(&f).unwrap());
        for (n, s) in parts {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(s.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        f
    }

    #[test]
    fn word() {
        let f = file("a.docx", &[
            ("word/_rels/document.xml.rels", r#"<Relationships><Relationship Id="a" Type="x/styles" Target="styles.xml"/><Relationship Id="b" Type="x/numbering" Target="numbering.xml"/></Relationships>"#),
            ("word/styles.xml", r#"<w:styles><w:style w:styleId="T1"><w:name w:val="heading 1"/></w:style><w:style w:styleId="Mien"><w:basedOn w:val="T1"/></w:style></w:styles>"#),
            ("word/numbering.xml", r#"<w:numbering><w:abstractNum w:abstractNumId="7"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl><w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%1.%2)"/></w:lvl></w:abstractNum><w:num w:numId="3"><w:abstractNumId w:val="7"/></w:num></w:numbering>"#),
            ("word/document.xml", r#"<w:document><w:body><w:p><w:pPr><w:pStyle w:val="Mien"/></w:pPr><w:r><w:t>Titre &amp; co</w:t></w:r></w:p><w:p/><w:p/>
<w:p><w:pPr><w:rPr><w:b/></w:rPr></w:pPr><w:r><w:t xml:space="preserve">un </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>gras</w:t></w:r><w:r><w:rPr><w:b w:val="0"/></w:rPr><w:br/><w:t>fin</w:t><w:delText>non</w:delText></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>a</w:t></w:r></w:p><w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>b</w:t></w:r></w:p><w:p><w:pPr><w:numPr><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>c</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>x</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>y</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>large</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
<w:p><w:r><mc:AlternateContent><mc:Choice><w:txbxContent><w:p><w:r><w:t>zone</w:t></w:r></w:p></w:txbxContent></mc:Choice><mc:Fallback><w:p><w:r><w:t>zone</w:t></w:r></w:p></mc:Fallback></mc:AlternateContent></w:r><w:r><w:t>hôte</w:t></w:r></w:p></w:body></w:document>"#),
        ]);
        let mut d = open(&f).unwrap().ok().unwrap();
        std::fs::remove_file(f).unwrap();
        assert_eq!(d.text(), "Titre & co\n\nun gras\nfin\n1. a\n  1.a) b\n2. c\nx │ y\nlarge\nzone\nhôte\n");
        let Block::Para(p) = &d.blocks[0] else { panic!() };
        assert_eq!(p.head, 1);
        let Block::Para(p) = &d.blocks[2] else { panic!() };
        assert_eq!(p.runs.iter().map(|r| (r.0, r.1.bold)).collect::<Vec<_>>(), [(3, false), (7, true), (11, false)]);
        assert_eq!(d.tables, [[1.0, 1.0]]);
        d.search("HÔTE", false);
        assert_eq!((d.hit, d.lost), (Some(d.blocks.len() - 1), false));
        d.search("hôte", false);
        assert!(d.lost);
    }

    #[test]
    fn opendocument() {
        let f = file("a.odt", &[("content.xml", r#"<office:document-content><office:automatic-styles><style:style style:name="G"><style:text-properties fo:font-weight="bold"/></style:style><text:list-style style:name="L"><text:list-level-style-number text:level="1" style:num-suffix="." style:num-format="1"/><text:list-level-style-bullet text:level="2"/></text:list-style></office:automatic-styles><office:body><office:text><text:h text:outline-level="2">Titre</text:h><text:p>un <text:span text:style-name="G">gras<text:s text:c="2"/></text:span>fin<office:annotation><text:p>note</text:p></office:annotation>.</text:p>
<text:list text:style-name="L"><text:list-item><text:p>a</text:p><text:list><text:list-item><text:p>b</text:p></text:list-item></text:list></text:list-item><text:list-item><text:p>c</text:p></text:list-item></text:list><table:table><table:table-row><table:table-cell><text:p>x</text:p></table:table-cell><table:table-cell><text:p>y</text:p></table:table-cell></table:table-row></table:table></office:text></office:body></office:document-content>"#)]);
        let d = open(&f).unwrap().ok().unwrap();
        std::fs::remove_file(f).unwrap();
        assert_eq!(d.text(), "Titre\nun gras  fin.\n1. a\n  ◦ b\n2. c\nx │ y\n");
        let Block::Para(p) = &d.blocks[1] else { panic!() };
        assert!(p.runs[1].1.bold && !p.runs[2].1.bold);
    }

    #[test]
    fn numeros() {
        assert_eq!([count(4, "lowerRoman"), count(28, "upperLetter"), count(3, "decimal")], ["iv", "BB", "3"]);
    }

    /// AC_FICHIERS, un chemin par ligne.
    #[test]
    #[ignore]
    fn mesure_documents() {
        let mut v = vec![];
        for l in std::env::var("AC_FICHIERS").unwrap().lines() {
            let t = std::time::Instant::now();
            match open(Path::new(l)) {
                Some(Ok(d)) => v.push((t.elapsed().as_secs_f64() * 1e3, d.blocks.len(), d.words, d.tables.len())),
                _ => println!("illisible"),
            }
        }
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        println!("{} documents, médiane {:?}, vides : {}", v.len(), v[v.len() / 2], v.iter().filter(|x| x.2 == 0).count());
        v.iter().rev().take(4).for_each(|x| println!("le plus lent {x:?}"));
    }
}
