//! Forme rangée d'une ligne : son texte en UTF-8, par morceaux de même style.
//!
//! Longueur sur deux octets, puis pour chaque morceau : nombre de cases
//! (deux octets), un octet de style (0 : ordinaire ; 1 : deux couleurs et les attributs
//! suivent), et le texte. Ce qui est rare (accents combinés, liens) est à part.

use std::cell::RefCell;
use std::cmp::max;
use std::sync::Arc;

use crate::term::cell::{Cell, CellExtra, Flags};
use crate::vte::ansi::{Color, NamedColor, Rgb};

const FG: Color = Color::Named(NamedColor::Foreground);
const BG: Color = Color::Named(NamedColor::Background);

/// Première case, nombre de cases, contenu partagé.
type Extra = (u32, u32, Arc<CellExtra>);

#[derive(Clone, Debug)]
pub struct Packed {
    data: Box<[u8]>,
    #[allow(clippy::box_collection)]
    extra: Option<Box<Vec<Extra>>>,
}

thread_local!(static BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) });

pub fn pack(cells: &[Cell]) -> Packed {
    let mut extra: Vec<Extra> = Vec::new();
    let data = BUF.with_borrow_mut(|b| {
        // Place pour le pire cas : ensuite, plus rien à vérifier case par case.
        b.resize(max(b.len(), 2 + cells.len() * 17), 0);
        b[..2].copy_from_slice(&(cells.len() as u16).to_le_bytes());
        let (mut at, mut from) = (2, 0);
        while from < cells.len() {
            let x = &cells[from];
            // Le nombre de cases s'écrit après coup, sur deux octets.
            let head = at;
            at += 3;
            if x.fg == FG && x.bg == BG && x.flags.is_empty() {
                b[head + 2] = 0;
            } else {
                b[head + 2] = 1;
                b[at..at + 4].copy_from_slice(&put(x.fg));
                b[at + 4..at + 8].copy_from_slice(&put(x.bg));
                b[at + 8..at + 10].copy_from_slice(&x.flags.bits().to_le_bytes());
                at += 10;
            }
            let mut n = 0;
            let room = &mut b[at..][..(cells.len() - from) * 4];
            let mut w = 0;
            for c in &cells[from..] {
                if c.flags != x.flags || c.fg != x.fg || c.bg != x.bg {
                    break;
                }
                if c.c.is_ascii() {
                    room[w] = c.c as u8;
                    w += 1;
                } else {
                    w += c.c.encode_utf8(&mut room[w..]).len();
                }
                if let Some(e) = &c.extra {
                    let at = (from + n) as u32;
                    match extra.last_mut() {
                        Some((from, n, k)) if *from + *n == at && Arc::ptr_eq(k, e) => *n += 1,
                        _ => extra.push((at, 1, e.clone())),
                    }
                }
                n += 1;
            }
            b[head..head + 2].copy_from_slice(&(n as u16).to_le_bytes());
            at += w;
            from += n;
        }
        b[..at].into()
    });
    extra.shrink_to_fit();
    Packed { data, extra: (!extra.is_empty()).then(|| Box::new(extra)) }
}

pub fn unpack(p: &Packed, out: &mut Vec<Cell>) {
    let mut b = &p.data[2..];
    while !b.is_empty() {
        let n = u16::from_le_bytes([b[0], b[1]]) as usize;
        let mut like = Cell::default();
        let style = b[2];
        b = &b[3..];
        if style == 1 {
            like.fg = get(b);
            like.bg = get(&b[4..]);
            like.flags = Flags::from_bits_retain(u16::from_le_bytes([b[8], b[9]]));
            b = &b[10..];
        }
        let cell = |c| Cell { c, fg: like.fg, bg: like.bg, flags: like.flags, extra: None };
        if b[..n].is_ascii() {
            out.extend(b[..n].iter().map(|c| cell(*c as char)));
            b = &b[n..];
        } else {
            // Le premier octet d'un caractère donne sa longueur.
            let mut end = 0;
            for _ in 0..n {
                end += match b[end] {
                    0..0x80 => 1,
                    0x80..0xe0 => 2,
                    0xe0..0xf0 => 3,
                    _ => 4,
                };
            }
            out.extend(std::str::from_utf8(&b[..end]).unwrap().chars().map(cell));
            b = &b[end..];
        }
    }
    for (from, n, e) in p.extra.iter().flat_map(|e| e.iter()) {
        for c in &mut out[*from as usize..][..*n as usize] {
            c.extra = Some(e.clone());
        }
    }
}

pub fn len(p: &Packed) -> usize {
    u16::from_le_bytes([p.data[0], p.data[1]]) as usize
}

pub fn weight(p: &Packed) -> usize {
    p.data.len() + p.extra.as_ref().map_or(0, |e| 24 + e.capacity() * size_of::<Extra>())
}

fn put(c: Color) -> [u8; 4] {
    match c {
        Color::Named(n) => {
            let n = (n as u16).to_le_bytes();
            [0, n[0], n[1], 0]
        },
        Color::Indexed(i) => [1, i, 0, 0],
        Color::Spec(c) => [2, c.r, c.g, c.b],
    }
}

fn get(b: &[u8]) -> Color {
    match b[0] {
        0 => Color::Named(NAMES.iter().copied().find(|n| *n as u16 == u16::from_le_bytes([b[1], b[2]])).unwrap_or(NamedColor::Foreground)),
        1 => Color::Indexed(b[1]),
        _ => Color::Spec(Rgb { r: b[1], g: b[2], b: b[3] }),
    }
}

/// Les plus fréquentes d'abord.
const NAMES: [NamedColor; 29] = {
    use NamedColor::*;
    [
        Foreground, Background, Black, Red, Green, Yellow, Blue, Magenta, Cyan, White, BrightBlack, BrightRed, BrightGreen,
        BrightYellow, BrightBlue, BrightMagenta, BrightCyan, BrightWhite, Cursor, DimBlack, DimRed, DimGreen, DimYellow,
        DimBlue, DimMagenta, DimCyan, DimWhite, BrightForeground, DimForeground,
    ]
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_named_colors() {
        for n in NAMES {
            assert_eq!(get(&put(Color::Named(n))), Color::Named(n));
        }
        assert_eq!(NAMES.iter().map(|n| *n as usize).collect::<std::collections::BTreeSet<_>>().len(), 29);
    }

    #[test]
    fn round_trip() {
        // Lignes de toutes longueurs, styles et caractères mêlés.
        let mut seed = 7u32;
        let mut rnd = move |n: u32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) % n
        };
        for len in (1..300).chain([1000, 16383]) {
            let mut like = Cell::default();
            let v: Vec<Cell> = (0..len)
                .map(|_| {
                    if rnd(6) == 0 {
                        like = Cell::default();
                        like.fg = [FG, Color::Indexed(rnd(256) as u8), Color::Spec(Rgb { r: 1, g: rnd(256) as u8, b: 3 })][rnd(3) as usize];
                        like.bg = [BG, Color::Named(NamedColor::Red), Color::Indexed(9)][rnd(3) as usize];
                        like.flags = Flags::from_bits_truncate(rnd(65536) as u16);
                        if rnd(4) == 0 {
                            like.push_zerowidth('\u{301}');
                        }
                    }
                    let mut c = like.clone();
                    c.c = ['a', ' ', '\t', 'é', '日', '🦀', '\u{7f}', 'ÿ'][rnd(8) as usize];
                    c
                })
                .collect();
            let p = pack(&v);
            let mut w = Vec::new();
            unpack(&p, &mut w);
            assert_eq!(v, w);
            assert_eq!(super::len(&p), len as usize);
        }
    }
}
