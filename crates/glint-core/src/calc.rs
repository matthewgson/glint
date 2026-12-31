//! A tiny, allocation-light calculator so `2^10 * 3` answers instantly
//! without shelling out. Recursive descent over a byte slice.
//!
//! Grammar:
//! ```text
//! expr   := term (('+' | '-') term)*
//! term   := power (('*' | '/' | '%' | 'x' | '×' | '÷') power)*   // also implicit: 2pi, 3(4)
//! power  := unary ('^' | '**') power | unary
//! unary  := ('-' | '+') unary | postfix
//! postfix:= atom '!'*
//! atom   := number | ident | ident '(' expr ')' | '(' expr ')'
//! ```

/// Evaluate `input` if it looks like arithmetic. Plain numbers ("42") and
/// plain words return `None` so they don't hijack ordinary searches.
pub fn evaluate(input: &str) -> Option<f64> {
    let input = input.trim();
    let input = input.strip_prefix('=').unwrap_or(input).trim();
    // (Longer is a pasted text, and brackets could nest too deep for the stack.)
    if input.is_empty() || input.len() > 1000 || !commas_group_thousands(input) {
        return None;
    }
    let normalized = input.replace('×', "*").replace('÷', "/").replace(',', "");
    let mut p = Parser { s: normalized.as_bytes(), i: 0, ops: 0 };
    let v = p.expr()?;
    p.ws();
    if p.i != p.s.len() || p.ops == 0 || !v.is_finite() {
        return None;
    }
    Some(v)
}

/// `1,234,567.5` or `12,34,567`, but not `1,5`: that may mean one and a half.
fn commas_group_thousands(s: &str) -> bool {
    s.split(|c: char| !c.is_ascii_digit() && c != ',' && c != '.').filter(|n| n.contains(',')).all(|n| {
        let (int, frac) = n.split_once('.').unwrap_or((n, ""));
        let groups: Vec<usize> = int.split(',').map(str::len).collect();
        let [first, middle @ .., last] = groups.as_slice() else { return false };
        !frac.contains(',') && (1..=3).contains(first) && middle.iter().all(|n| (2..=3).contains(n)) && *last == 3
    })
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    /// Count of operators/functions seen; a bare literal is not a calculation.
    ops: u32,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        loop {
            if self.eat(b'+') {
                self.ops += 1;
                v += self.term()?;
            } else if self.eat(b'-') {
                self.ops += 1;
                v -= self.term()?;
            } else {
                return Some(v);
            }
        }
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        loop {
            match self.peek() {
                Some(b'*') if self.s.get(self.i + 1) != Some(&b'*') => {
                    self.i += 1;
                    self.ops += 1;
                    v *= self.power()?;
                }
                Some(b'x') if self.next_is_operand_after(1) => {
                    self.i += 1;
                    self.ops += 1;
                    v *= self.power()?;
                }
                Some(b'/') => {
                    self.i += 1;
                    self.ops += 1;
                    v /= self.power()?;
                }
                Some(b'%') => {
                    self.i += 1;
                    self.ops += 1;
                    v %= self.power()?;
                }
                // Implicit multiplication: `2pi`, `3(4+1)`, `(1+1)(2)`.
                Some(c) if c == b'(' || c.is_ascii_alphabetic() => {
                    let save = self.i;
                    match self.power() {
                        Some(r) => {
                            self.ops += 1;
                            v *= r;
                        }
                        None => {
                            self.i = save;
                            return Some(v);
                        }
                    }
                }
                _ => return Some(v),
            }
        }
    }

    /// `x` is multiplication only when followed by something that starts an operand.
    fn next_is_operand_after(&self, skip: usize) -> bool {
        let mut j = self.i + skip;
        while j < self.s.len() && self.s[j].is_ascii_whitespace() {
            j += 1;
        }
        matches!(self.s.get(j), Some(c) if c.is_ascii_digit() || *c == b'(' || *c == b'.')
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.unary()?;
        if self.eat(b'^') {
            self.ops += 1;
            return Some(base.powf(self.power()?));
        }
        if self.peek() == Some(b'*') && self.s.get(self.i + 1) == Some(&b'*') {
            self.i += 2;
            self.ops += 1;
            return Some(base.powf(self.power()?));
        }
        Some(base)
    }

    fn unary(&mut self) -> Option<f64> {
        if self.eat(b'-') {
            return Some(-self.unary()?);
        }
        if self.eat(b'+') {
            return self.unary();
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Option<f64> {
        let mut v = self.atom()?;
        while self.eat(b'!') {
            self.ops += 1;
            if v < 0.0 || v.fract() != 0.0 || v > 170.0 {
                return None;
            }
            v = (1..=v as u64).map(|n| n as f64).product();
        }
        Some(v)
    }

    fn atom(&mut self) -> Option<f64> {
        match self.peek()? {
            b'(' => {
                self.i += 1;
                let v = self.expr()?;
                if !self.eat(b')') {
                    return None;
                }
                Some(v)
            }
            c if c.is_ascii_digit() || c == b'.' => self.number(),
            c if c.is_ascii_alphabetic() => self.ident(),
            _ => None,
        }
    }

    fn number(&mut self) -> Option<f64> {
        let start = self.i;
        // Hex / binary literals.
        if self.s[self.i..].starts_with(b"0x") || self.s[self.i..].starts_with(b"0b") {
            let radix = if self.s[self.i + 1] == b'x' { 16 } else { 2 };
            self.i += 2;
            let ds = self.i;
            while self.i < self.s.len() && (self.s[self.i] as char).is_digit(radix) {
                self.i += 1;
            }
            let digits = std::str::from_utf8(&self.s[ds..self.i]).ok()?;
            return u64::from_str_radix(digits, radix).ok().map(|n| n as f64);
        }
        while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.' || self.s[self.i] == b'_') {
            self.i += 1;
        }
        // Exponent: 1e9, 2.5E-3
        if self.i < self.s.len() && (self.s[self.i] == b'e' || self.s[self.i] == b'E') {
            let save = self.i;
            self.i += 1;
            if self.i < self.s.len() && (self.s[self.i] == b'-' || self.s[self.i] == b'+') {
                self.i += 1;
            }
            let ds = self.i;
            while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                self.i += 1;
            }
            if self.i == ds {
                self.i = save;
            }
        }
        let text: String = std::str::from_utf8(&self.s[start..self.i]).ok()?.replace('_', "");
        text.parse().ok()
    }

    fn ident(&mut self) -> Option<f64> {
        let start = self.i;
        while self.i < self.s.len() && self.s[self.i].is_ascii_alphanumeric() {
            self.i += 1;
        }
        let name = std::str::from_utf8(&self.s[start..self.i]).ok()?.to_ascii_lowercase();
        let constant = match name.as_str() {
            "pi" => Some(std::f64::consts::PI),
            "e" => Some(std::f64::consts::E),
            "tau" => Some(std::f64::consts::TAU),
            _ => None,
        };
        if let Some(c) = constant {
            return Some(c);
        }
        let f: fn(f64) -> f64 = match name.as_str() {
            "sqrt" => f64::sqrt,
            "cbrt" => f64::cbrt,
            "sin" => f64::sin,
            "cos" => f64::cos,
            "tan" => f64::tan,
            "asin" => f64::asin,
            "acos" => f64::acos,
            "atan" => f64::atan,
            "sinh" => f64::sinh,
            "cosh" => f64::cosh,
            "tanh" => f64::tanh,
            "ln" => f64::ln,
            "log" | "log10" => f64::log10,
            "log2" => f64::log2,
            "exp" => f64::exp,
            "abs" => f64::abs,
            "floor" => f64::floor,
            "ceil" => f64::ceil,
            "round" => f64::round,
            _ => {
                self.i = start;
                return None;
            }
        };
        if !self.eat(b'(') {
            self.i = start;
            return None;
        }
        let arg = self.expr()?;
        if !self.eat(b')') {
            return None;
        }
        self.ops += 1;
        Some(f(arg))
    }
}

/// Human formatting: `1234567.5` → `1,234,567.5`; tiny/huge values use
/// scientific notation; float noise like `0.30000000000000004` is trimmed.
pub fn format(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let a = v.abs();
    if !(1e-6..1e15).contains(&a) {
        return format!("{v:e}");
    }
    // 12 significant digits removes binary floating-point noise.
    let digits_before = (a.log10().floor() as i32 + 1).max(1);
    let decimals = (12 - digits_before).clamp(0, 12) as usize;
    let s = format!("{:.*}", decimals, a);
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    let (int, frac) = s.split_once('.').map_or((s.as_str(), None), |(i, f)| (i, Some(f)));
    let mut grouped = String::with_capacity(int.len() + int.len() / 3 + 1);
    for (n, ch) in int.chars().enumerate() {
        if n > 0 && (int.len() - n) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let sign = if v < 0.0 { "-" } else { "" };
    match frac {
        Some(f) => format!("{sign}{grouped}.{f}"),
        None => format!("{sign}{grouped}"),
    }
}

/// Plain, copy-friendly formatting (no thousands separators).
pub fn format_plain(v: f64) -> String {
    format(v).replace(',', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(s: &str) -> f64 {
        evaluate(s).unwrap_or_else(|| panic!("{s} should evaluate"))
    }

    #[test]
    fn arithmetic() {
        assert_eq!(ev("1+2*3"), 7.0);
        assert_eq!(ev("(1+2)*3"), 9.0);
        assert_eq!(ev("2^10"), 1024.0);
        assert_eq!(ev("2**3**2"), 512.0);
        assert_eq!(ev("-3^2"), 9.0); // unary binds tighter, like most calculators' input
        assert_eq!(ev("10 % 4"), 2.0);
        assert_eq!(ev("5!"), 120.0);
        assert_eq!(ev("3 x 4"), 12.0);
        assert_eq!(ev("1,000 * 3"), 3000.0);
        assert_eq!(ev("0xff + 1"), 256.0);
        assert_eq!(ev("1e3 / 4"), 250.0);
        assert!((ev("2pi") - std::f64::consts::TAU).abs() < 1e-12);
        assert!((ev("sqrt(16) + ln(e)") - 5.0).abs() < 1e-12);
        assert_eq!(ev("= 6/3"), 2.0);
    }

    #[test]
    fn not_calculations() {
        for s in ["", "42", "pi", "safari", "x", "notes app", "1/0", "sqrt(", "hello world", "e"] {
            assert!(evaluate(s).is_none(), "{s:?} should not evaluate");
        }
    }

    #[test]
    fn commas_only_between_thousands() {
        assert_eq!(ev("1,234,567.5 + 1"), 1_234_568.5);
        assert_eq!(ev("12,34,567 + 1"), 1_234_568.0); // as written in India
        // Elsewhere 1,5 is one and a half: no answer beats a wrong one.
        for s in ["1,5 + 2", "3,14 * 2", "1.234,5 + 1", "1.234,567 + 1", "1,0000 + 1", "0,125 * 8,", ",5 + 1"] {
            assert!(evaluate(s).is_none(), "{s:?} should not evaluate");
        }
    }

    #[test]
    fn deep_nesting() {
        for s in ["(", "-", "2^", "sqrt(", "1("] {
            assert!(evaluate(&s.repeat(200_000)).is_none());
            evaluate(&format!("{}1", s.repeat(150)));
        }
    }

    #[test]
    fn formatting() {
        assert_eq!(format(1234567.5), "1,234,567.5");
        assert_eq!(format(0.1 + 0.2), "0.3");
        assert_eq!(format(-1000.0), "-1,000");
        assert_eq!(format(3.0), "3");
        assert_eq!(format_plain(1234.5), "1234.5");
    }
}
