//! Filtre approximatif (touche « f ») : casse et accents ignorés, mots dans
//! n'importe quel ordre. Du plus au moins sûr, un mot est accepté :
//! d'un seul tenant, par ses lettres dans l'ordre (« pdj » → petit déjeuner),
//! ou à une faute de frappe près.

use crate::util::folded;
use std::ops::Range;

/// Lettres sautées tolérées entre deux lettres d'un même mot du nom.
const NEAR: usize = 3;
/// Longueur à partir de laquelle une faute de frappe est pardonnée.
const TYPO: usize = 5;

pub struct Query(Vec<Vec<char>>);

struct Name {
    text: Vec<char>,
    /// Octet d'origine de chaque lettre.
    at: Vec<usize>,
    /// Début de mot : après un séparateur, une majuscule, un chiffre.
    head: Vec<bool>,
}

impl Name {
    fn new(s: &str) -> Name {
        let mut n = Name { text: Vec::with_capacity(s.len()), at: Vec::with_capacity(s.len()), head: Vec::with_capacity(s.len()) };
        let mut prev = ' ';
        // Dans « 0042 », le 4 ouvre aussi le nombre.
        let mut zeros = false;
        for (i, c) in s.char_indices() {
            let head = c.is_alphanumeric() && (!prev.is_alphanumeric() || (c.is_uppercase() && prev.is_lowercase()) || c.is_numeric() != prev.is_numeric() || (zeros && c.is_ascii_digit()));
            zeros = c == '0' && (zeros || !prev.is_numeric());
            let mut add = |f: char, head: bool| {
                n.text.push(f);
                n.at.push(i);
                n.head.push(head);
            };
            if c.is_ascii() {
                add(c.to_ascii_lowercase(), head);
            } else {
                // Rien pour un accent isolé, deux lettres pour « œ ».
                let f = folded(c.encode_utf8(&mut [0; 4]));
                if f.is_empty() {
                    continue;
                }
                f.chars().enumerate().for_each(|(k, f)| add(f, head && k == 0));
            }
            prev = c;
        }
        n
    }
}

impl Query {
    pub fn new(s: &str) -> Query {
        Query(folded(s).split_whitespace().map(|w| w.chars().collect()).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Pertinence de ce nom ; `None` : écarté.
    pub fn score(&self, name: &str) -> Option<i32> {
        let n = Name::new(name);
        self.0.iter().map(|w| word(w, &n, None)).sum()
    }

    /// Parties du nom à mettre en valeur, dans l'ordre.
    pub fn spans(&self, name: &str) -> Vec<Range<usize>> {
        let n = Name::new(name);
        let mut hits = vec![];
        for w in &self.0 {
            if word(w, &n, Some(&mut hits)).is_none() {
                return vec![];
            }
        }
        hits.sort_unstable();
        let mut out: Vec<Range<usize>> = vec![];
        for i in hits {
            let a = n.at[i];
            // Jusqu'à la lettre suivante, accent séparé compris.
            let b = n.at[i..].iter().copied().find(|x| *x > a).unwrap_or(name.len());
            match out.last_mut() {
                Some(l) if l.end >= a => l.end = l.end.max(b),
                _ => out.push(a..b),
            }
        }
        out
    }
}

fn word(w: &[char], n: &Name, mut hits: Option<&mut Vec<usize>>) -> Option<i32> {
    // D'un seul tenant : au début du nom, au début d'un mot, ou ailleurs.
    let whole = (0..(n.text.len() + 1).saturating_sub(w.len())).filter(|&i| n.text[i..].starts_with(w)).map(|i| (if i == 0 { 3000 } else if n.head[i] { 2000 } else { 1000 }, i));
    if let Some((s, i)) = whole.max_by_key(|x| (x.0, std::cmp::Reverse(x.1))) {
        if let Some(h) = &mut hits {
            h.extend(i..i + w.len());
        }
        return Some(s);
    }
    letters(w, n, &mut hits).or_else(|| typo(w, n, &mut hits))
}

/// Les lettres dans l'ordre. La première ouvre un mot ; les autres en ouvrent
/// un aussi, ou suivent de près la précédente.
fn letters(w: &[char], n: &Name, hits: &mut Option<&mut Vec<usize>>) -> Option<i32> {
    let mut left = w.iter();
    let mut want = left.next();
    for c in &n.text {
        if want == Some(c) {
            want = left.next();
        }
    }
    if want.is_some() || w.len() < 2 {
        return None;
    }
    let (len, none) = (n.text.len(), (i32::MIN, 0));
    // Meilleur résultat finissant à cette lettre, et d'où il vient.
    let mut rows: Vec<Vec<(i32, usize)>> = vec![];
    rows.push((0..len).map(|j| if n.text[j] == w[0] && n.head[j] { (20 - (j as i32).min(10), 0) } else { none }).collect());
    for c in &w[1..] {
        let prev = rows.last().unwrap();
        let mut far = none;
        let row = (0..len)
            .map(|j| {
                if j > NEAR && prev[j - NEAR - 1].0 > far.0 {
                    far = (prev[j - NEAR - 1].0, j - NEAR - 1);
                }
                if n.text[j] != *c {
                    return none;
                }
                let gain = if n.head[j] { 12 } else { 0 };
                let near = (j.saturating_sub(NEAR + 1)..j).filter(|&k| prev[k].0 > i32::MIN).map(|k| {
                    let gap = (j - k - 1) as i32;
                    (prev[k].0 + gain + if gap == 0 { 15 } else { 6 - 3 * gap }, k)
                });
                let jump = (n.head[j] && far.0 > i32::MIN).then(|| (far.0 + gain - 6, far.1));
                near.chain(jump).max().unwrap_or(none)
            })
            .collect();
        rows.push(row);
    }
    let (mut j, best) = rows.last().unwrap().iter().enumerate().max_by_key(|x| x.1.0).map(|(j, x)| (j, x.0)).filter(|x| x.1 > i32::MIN)?;
    if let Some(h) = hits {
        for r in rows.iter().rev() {
            h.push(j);
            j = r[j].1;
        }
    }
    Some(500 + best.clamp(-200, 400))
}

/// Une lettre en trop, manquante, changée, ou deux interverties.
fn typo(w: &[char], n: &Name, hits: &mut Option<&mut Vec<usize>>) -> Option<i32> {
    if w.len() < TYPO {
        return None;
    }
    let same = |t: &[char]| {
        let a = w.iter().zip(t).take_while(|(x, y)| x == y).count();
        let b = w.iter().rev().zip(t.iter().rev()).take_while(|(x, y)| x == y).count();
        let (m, l) = (w.len(), t.len());
        a + b + 1 >= m.max(l) || (m == l && a + b + 2 == m && w[a] == t[a + 1] && w[a + 1] == t[a])
    };
    // La faute porte rarement sur la première lettre : partir d'un début de mot.
    for i in (0..n.text.len()).filter(|&i| n.head[i] && n.text[i] == w[0]) {
        for l in [w.len(), w.len() - 1, w.len() + 1] {
            if n.text.get(i..i + l).is_some_and(same) {
                if let Some(h) = hits {
                    h.extend(i..i + l);
                }
                return Some(100);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(q: &str, names: &[&str]) -> Vec<String> {
        let q = Query::new(q);
        let mut v: Vec<_> = names.iter().filter_map(|n| Some((q.score(n)?, n.to_string()))).collect();
        v.sort_by_key(|x| -x.0);
        v.into_iter().map(|x| x.1).collect()
    }

    #[test]
    fn approche_et_classement() {
        let all = ["Budget 2026.xlsx", "Petit déjeuner.jpg", "Déjeuner Paris.jpg", "indejouable.txt", "DSC_0042.jpg", "rapport_annuel-v2.pdf", "FactureClient.pdf", "Cœur.png"];
        assert_eq!(found("dej", &all), ["Déjeuner Paris.jpg", "Petit déjeuner.jpg", "indejouable.txt"]);
        assert_eq!(found("pdj", &all), ["Petit déjeuner.jpg"]);
        assert_eq!(found("djn", &all).len(), 2);
        assert_eq!(found("paris DÉJ", &all), ["Déjeuner Paris.jpg"]);
        assert_eq!(found("dejeuenr", &all).len(), 2);
        assert_eq!(found("dejuner", &all).len(), 2);
        assert_eq!(found("rapan", &all), ["rapport_annuel-v2.pdf"]);
        assert_eq!(found("fc", &all), ["FactureClient.pdf"]);
        assert_eq!(found("d42", &all), ["DSC_0042.jpg"]);
        assert_eq!(found("coeur", &all), ["Cœur.png"]);
        assert_eq!(found("xyz", &all), [""; 0]);
        assert_eq!(found("bpdf", &all), [""; 0], "lettres éparpillées");
        assert_eq!(found("", &all).len(), all.len());
    }

    #[test]
    fn lettres_en_valeur() {
        let s = |q: &str, n: &str| Query::new(q).spans(n).into_iter().map(|r| n[r].to_string()).collect::<Vec<_>>();
        assert_eq!(s("dej", "Petit déjeuner"), ["déj"]);
        assert_eq!(s("dej", "de\u{301}jeuner"), ["de\u{301}j"]);
        assert_eq!(s("pdj", "Petit déjeuner"), ["P", "d", "j"]);
        assert_eq!(s("coeur", "Mon Cœur"), ["Cœur"]);
        assert_eq!(s("petit jeu", "Petit déjeuner"), ["Petit", "jeu"]);
        assert_eq!(s("x", "Petit"), [""; 0]);
    }
}
