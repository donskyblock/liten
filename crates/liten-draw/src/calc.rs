//! Arithmetic for the calculator and the launcher.

/// Works out `text`. `ans` is the previous result and angles are in degrees if `degrees` is set.
pub fn evaluate(text: &str, ans: f64, degrees: bool) -> Option<f64> {
    let c: Vec<char> = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '*' | '·' | '⋅' => '×',
            '/' | ':' => '÷',
            '−' | '–' => '-',
            c => c.to_ascii_lowercase(),
        })
        .collect();
    if c.is_empty() || c.len() > 300 {
        return None;
    }
    let mut p = Parser { c, at: 0, ans, degrees, depth: 0 };
    let value = p.sum()?;
    (p.at == p.c.len() && value.is_finite()).then_some(value)
}

struct Parser {
    c: Vec<char>,
    at: usize,
    ans: f64,
    degrees: bool,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.c.get(self.at).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        let hit = self.peek() == Some(c);
        self.at += hit as usize;
        hit
    }

    fn sum(&mut self) -> Option<f64> {
        let mut value = self.product()?;
        loop {
            let sign = if self.eat('+') { 1.0 } else if self.eat('-') { -1.0 } else { return Some(value) };
            let start = self.at;
            let next = self.product()?;
            // 200 + 10% means ten percent of the 200, as on any pocket calculator.
            let percent = self.c[self.at - 1] == '%' && self.c[start..self.at - 1].iter().all(|c| c.is_ascii_digit() || *c == '.');
            value += sign * if percent { value * next } else { next };
        }
    }

    fn product(&mut self) -> Option<f64> {
        let mut value = self.signed()?;
        loop {
            if self.eat('×') {
                value *= self.signed()?;
            } else if self.eat('÷') {
                value /= self.signed()?;
            } else if self.word("mod") {
                value = value.rem_euclid(self.signed()?);
            } else if self.peek().is_some_and(|c| c == '(' || c.is_alphabetic() || "√π".contains(c)) {
                // 2π and 3(4+5) need no sign in between.
                value *= self.power()?;
            } else {
                return Some(value);
            }
        }
    }

    fn signed(&mut self) -> Option<f64> {
        self.depth += 1;
        let value = if self.depth > 60 {
            None
        } else if self.eat('-') {
            self.signed().map(|v| -v)
        } else if self.eat('+') {
            self.signed()
        } else {
            self.power()
        };
        self.depth -= 1;
        value
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.postfix()?;
        // To the right first, so 2^3^2 is 2^9; -2^2 is -4.
        if self.eat('^') { Some(base.powf(self.signed()?)) } else { Some(base) }
    }

    fn postfix(&mut self) -> Option<f64> {
        let mut value = self.atom()?;
        loop {
            if self.eat('!') {
                if value < 0.0 || value.fract() != 0.0 || value > 170.0 {
                    return None;
                }
                value = (1..=value as u32).map(f64::from).product();
            } else if self.eat('%') {
                value /= 100.0;
            } else if self.eat('²') {
                value *= value;
            } else {
                return Some(value);
            }
        }
    }

    fn word(&mut self, word: &str) -> bool {
        let hit = word.chars().enumerate().all(|(i, c)| self.c.get(self.at + i) == Some(&c));
        if hit {
            self.at += word.chars().count();
        }
        hit
    }

    fn atom(&mut self) -> Option<f64> {
        let c = self.peek()?;
        if c.is_ascii_digit() || c == '.' {
            let start = self.at;
            while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.' || c == ',' || c == '_') {
                self.at += 1;
            }
            let digits: String = self.c[start..self.at].iter().filter(|c| !matches!(c, ',' | '_')).collect();
            return digits.parse().ok();
        }
        if self.eat('(') {
            self.depth += 1;
            let value = if self.depth > 60 { None } else { self.sum() }?;
            self.depth -= 1;
            // Closing brackets at the very end may be left out.
            return (self.eat(')') || self.at == self.c.len()).then_some(value);
        }
        if self.eat('√') {
            return Some(self.signed()?.sqrt());
        }
        if self.eat('π') || self.word("pi") {
            return Some(std::f64::consts::PI);
        }
        if self.word("ans") {
            return Some(self.ans);
        }
        let to = if self.degrees { std::f64::consts::PI / 180.0 } else { 1.0 };
        for name in ["asin", "acos", "atan", "sin", "cos", "tan", "sqrt", "cbrt", "log2", "log", "ln", "exp", "abs", "floor", "ceil", "round"] {
            if self.word(name) {
                let v = self.signed()?;
                let exact = |v: f64| if v.abs() < 1e-15 { 0.0 } else { v };
                return Some(match name {
                    "asin" => v.asin() / to,
                    "acos" => v.acos() / to,
                    "atan" => v.atan() / to,
                    "sin" => exact((v * to).sin()),
                    "cos" => exact((v * to).cos()),
                    "tan" if (v * to).cos().abs() < 1e-15 => return None,
                    "tan" => exact((v * to).tan()),
                    "sqrt" => v.sqrt(),
                    "cbrt" => v.cbrt(),
                    "log2" => v.log2(),
                    "log" => v.log10(),
                    "ln" => v.ln(),
                    "exp" => v.exp(),
                    "abs" => v.abs(),
                    "floor" => v.floor(),
                    "ceil" => v.ceil(),
                    _ => v.round(),
                });
            }
        }
        self.eat('e').then_some(std::f64::consts::E)
    }
}

/// A result without binary noise such as 0.30000000000000004.
pub fn format(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let size = value.abs().log10().floor() as i32;
    if !(-7..15).contains(&size) {
        let text = format!("{value:.9e}");
        let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
        return format!("{}×10^{power}", digits.trim_end_matches('0').trim_end_matches('.'));
    }
    let text = format!("{value:.*}", (11 - size).clamp(0, 14) as usize);
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    if text == "-0" { "0".into() } else { text.to_string() }
}

/// The same with a comma after every three digits, for reading.
pub fn grouped(value: f64) -> String {
    let text = format(value);
    if text.contains('×') {
        return text;
    }
    let (whole, rest) = text.find('.').map_or((text.as_str(), ""), |i| text.split_at(i));
    let (sign, digits) = whole.strip_prefix('-').map_or(("", whole), |d| ("−", d));
    let mut out = sign.to_string();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(d);
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_come_out_right() {
        let e = |t: &str| evaluate(t, 7.0, true).map(format).unwrap_or("error".into());
        for (text, want) in [
            ("2+3×4", "14"), ("−(2+3)÷5", "-1"), ("1÷0", "error"), ("2+", "error"), ("", "error"), ("0.1+0.2", "0.3"), ("-2^2", "-4"), ("2^3^2", "512"),
            ("2^-1", "0.5"), ("200+10%", "220"), ("200-10%", "180"), ("50%", "0.5"), ("200×10%", "20"), ("5!", "120"), ("(-1)!", "error"), ("2π", "6.28318530718"),
            ("3(1+1)", "6"), ("√16+1", "5"), ("sin(30)", "0.5"), ("cos 90", "0"), ("tan90", "error"), ("ln e", "1"), ("log(1000", "3"), ("ans×2", "14"),
            ("1,234.5*2", "2469"), ("10 mod 4", "2"), ("√-1", "error"), ("1..2", "error"), ("hello", "error"), ("2 3", "23"), ("10^20", "1×10^20"), ("1÷3", "0.333333333333"),
            ("123456789012345", "123456789012345"), ("0.00000012", "0.00000012"),
        ] {
            assert_eq!(e(text), want, "{text}");
        }
        assert_eq!(e(&"(".repeat(290)), "error");
        assert_eq!(grouped(-1234567.25), "−1,234,567.25");
        assert_eq!(grouped(123.0), "123");
    }
}
