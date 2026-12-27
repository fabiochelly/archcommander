//! `Plural-Forms:` of a `.po` file: a C expression that gives, for `n`, the form to use.

enum Expr {
    N,
    Num(u64),
    Not(Box<Expr>),
    Op(&'static str, Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
}

pub struct Plural(Expr);

/// By rising priority.
const OPS: [&[&str]; 6] = [&["||"], &["&&"], &["==", "!="], &["<=", ">=", "<", ">"], &["+", "-"], &["*", "/", "%"]];

impl Plural {
    /// Unreadable or absent: as in English.
    pub fn new(header: &str) -> Plural {
        let src: String = header.split("plural=").nth(1).unwrap_or("").chars().filter(|c| !c.is_whitespace() && *c != ';').collect();
        let mut s = src.as_str();
        match ternary(&mut s, 0) {
            Some(e) if s.is_empty() => Plural(e),
            _ => Plural(Expr::Op("!=", Box::new(Expr::N), Box::new(Expr::Num(1)))),
        }
    }

    pub fn form(&self, n: u64) -> usize {
        eval(&self.0, n) as usize
    }
}

fn eval(e: &Expr, n: u64) -> u64 {
    match e {
        Expr::N => n,
        Expr::Num(x) => *x,
        Expr::Not(a) => (eval(a, n) == 0) as u64,
        Expr::If(c, a, b) => eval(if eval(c, n) != 0 { a } else { b }, n),
        Expr::Op(op, a, b) => {
            let (a, b) = (eval(a, n), eval(b, n));
            match *op {
                "||" => (a != 0 || b != 0) as u64,
                "&&" => (a != 0 && b != 0) as u64,
                "==" => (a == b) as u64,
                "!=" => (a != b) as u64,
                "<=" => (a <= b) as u64,
                ">=" => (a >= b) as u64,
                "<" => (a < b) as u64,
                ">" => (a > b) as u64,
                "+" => a.wrapping_add(b),
                "-" => a.wrapping_sub(b),
                "*" => a.wrapping_mul(b),
                "/" => a.checked_div(b).unwrap_or(0),
                _ => a.checked_rem(b).unwrap_or(0),
            }
        }
    }
}

fn ternary(s: &mut &str, depth: u32) -> Option<Expr> {
    if depth > 50 {
        return None;
    }
    let c = binary(s, 0, depth)?;
    if !eat(s, "?") {
        return Some(c);
    }
    let a = ternary(s, depth + 1)?;
    eat(s, ":").then_some(())?;
    Some(Expr::If(Box::new(c), Box::new(a), Box::new(ternary(s, depth + 1)?)))
}

fn binary(s: &mut &str, level: usize, depth: u32) -> Option<Expr> {
    let Some(ops) = OPS.get(level) else { return unary(s, depth) };
    let mut a = binary(s, level + 1, depth)?;
    while let Some(op) = ops.iter().find(|op| eat(s, op)) {
        a = Expr::Op(op, Box::new(a), Box::new(binary(s, level + 1, depth)?));
    }
    Some(a)
}

fn unary(s: &mut &str, depth: u32) -> Option<Expr> {
    if depth > 50 {
        return None;
    }
    if eat(s, "!") {
        return Some(Expr::Not(Box::new(unary(s, depth + 1)?)));
    }
    if eat(s, "(") {
        let e = ternary(s, depth + 1)?;
        return eat(s, ")").then_some(e);
    }
    if eat(s, "n") {
        return Some(Expr::N);
    }
    let len = s.bytes().take_while(u8::is_ascii_digit).count();
    let x = s[..len].parse().ok()?;
    *s = &s[len..];
    Some(Expr::Num(x))
}

fn eat(s: &mut &str, what: &str) -> bool {
    s.strip_prefix(what).map(|r| *s = r).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms() {
        let all = |h: &str, n: &[u64]| n.iter().map(|n| Plural::new(h).form(*n)).collect::<Vec<_>>();
        assert_eq!(all("nplurals=2; plural=(n > 1);", &[0, 1, 2]), [0, 0, 1]);
        assert_eq!(all("", &[0, 1, 2]), [1, 0, 1]);
        assert_eq!(all("nplurals=1; plural=0;", &[0, 1, 2]), [0, 0, 0]);
        let polish = "nplurals=3; plural=(n==1 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);";
        assert_eq!(all(polish, &[1, 2, 5, 12, 22, 25]), [0, 1, 2, 2, 1, 2]);
        // Broken: English, without a panic.
        assert_eq!(all("plural=((((n", &[1, 2]), [0, 1]);
        assert_eq!(all(&format!("plural={}", "(".repeat(100_000)), &[1, 2]), [0, 1]);
    }
}
