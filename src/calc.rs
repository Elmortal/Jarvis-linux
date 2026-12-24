//! Калькулятор: «2 плюс 2 умножить на 3», «15 процентов от 200», «корень из 81».

use std::sync::LazyLock;

use regex::Regex;

use crate::nlu::{Phrase, Value, low};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number {
    Whole(i128),
    Real(f64),
}

impl Number {
    fn real(self) -> f64 {
        match self {
            Number::Whole(n) => n as f64,
            Number::Real(x) => x,
        }
    }

    /// Целое с целым считаем точно, а при переполнении — приближённо.
    fn with(self, other: Number, exact: fn(i128, i128) -> Option<i128>, rough: fn(f64, f64) -> f64) -> Number {
        if let (Number::Whole(a), Number::Whole(b)) = (self, other)
            && let Some(n) = exact(a, b)
        {
            return Number::Whole(n);
        }
        Number::Real(rough(self.real(), other.real()))
    }
}

/// Как число произнести и показать: до шести значащих цифр, с запятой.
pub fn shown(value: Number) -> String {
    match value {
        Number::Whole(n) => n.to_string(),
        Number::Real(x) if x.fract() == 0.0 => format!("{:.0}", x + 0.0),
        Number::Real(x) => short(x).replace('.', ","),
    }
}

/// Шесть значащих цифр без лишних нулей: 0.333333, 1.23457e+06.
fn short(x: f64) -> String {
    let rounded = format!("{x:.5e}");
    let (digits, power) = rounded.split_once('e').unwrap();
    let power: i32 = power.parse().unwrap();
    let trim = |s: &str| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s.to_string() };
    if (-4..6).contains(&power) {
        trim(&format!("{x:.*}", (5 - power) as usize))
    } else {
        format!("{}e{}{:02}", trim(digits), if power < 0 { '-' } else { '+' }, power.abs())
    }
}

pub fn calculate(text: &str) -> Option<Number> {
    static RULES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
            (r"([\d.,]+)\s*процент\w*\s+от\s+([\d.,]+)", "($1/100*$2)"),
            (r"кор(?:ень|ня)\s+(?:квадратный\s+)?из\s+([\d.,]+)", "($1**0.5)"),
            (r"\bв квадрате\b", "**2"),
            (r"\bв кубе\b", "**3"),
            (r"\bв степени\b", "**"),
            (r"\bплюс\b", "+"),
            (r"\bминус\b", "-"),
            (r"\b(?:умножить|помножить|умноженное) на\b", "*"),
            (r"\b(?:разделить|поделить|делить|деленное) на\b", "/"),
            (r"(\d)\s+на\s+(\d)", "$1*$2"), // «сколько будет семь на восемь»
            (r"[×х](\s*\d)", "*$1"),
            (r"÷|:", "/"),
            (r"\^", "**"),
        ]
        .map(|(rule, to)| (Regex::new(rule).unwrap(), to))
        .into()
    });
    let mut line = low(text);
    for (rule, to) in RULES.iter() {
        line = rule.replace_all(&line, *to).into_owned();
    }
    let mut source: Vec<char> = line.trim().chars().collect();
    for i in 1..source.len().saturating_sub(1) {
        if source[i] == ',' && source[i - 1].is_ascii_digit() && source[i + 1].is_ascii_digit() {
            source[i] = '.';
        }
    }
    let known = |c: &char| c.is_ascii_digit() || c.is_whitespace() || ".+-*/()%".contains(*c);
    if !source.iter().all(known) || !source.iter().any(|c| "+-*/%".contains(*c)) || !source.iter().any(char::is_ascii_digit) {
        return None;
    }
    let mut parser = Parser { source: &source, at: 0, depth: 0 };
    let value = parser.sum()?;
    parser.space();
    (parser.at == source.len() && value.real().is_finite()).then_some(value)
}

struct Parser<'a> {
    source: &'a [char],
    at: usize,
    depth: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        while self.source.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
    }

    /// Следующий знак; `*` и `**`, `/` и `//` — разные знаки.
    fn sign(&mut self) -> Option<&'static str> {
        self.space();
        let c = *self.source.get(self.at)?;
        let twice = self.source.get(self.at + 1) == Some(&c);
        Some(match c {
            '*' if twice => "**",
            '/' if twice => "//",
            '*' => "*",
            '/' => "/",
            '+' => "+",
            '-' => "-",
            '%' => "%",
            '(' => "(",
            ')' => ")",
            _ => return None,
        })
    }

    fn take(&mut self, sign: &str) {
        self.at += sign.len();
    }

    fn sum(&mut self) -> Option<Number> {
        let mut left = self.product()?;
        while let Some(sign @ ("+" | "-")) = self.sign() {
            self.take(sign);
            let right = self.product()?;
            left = match sign {
                "+" => left.with(right, i128::checked_add, |a, b| a + b),
                _ => left.with(right, i128::checked_sub, |a, b| a - b),
            };
        }
        Some(left)
    }

    fn product(&mut self) -> Option<Number> {
        let mut left = self.signed()?;
        while let Some(sign @ ("*" | "/" | "%" | "//")) = self.sign() {
            self.take(sign);
            let right = self.signed()?;
            left = match sign {
                "*" => left.with(right, i128::checked_mul, |a, b| a * b),
                "//" => return None,
                _ if right.real() == 0.0 => return None,
                "/" => Number::Real(left.real() / right.real()),
                // Знак остатка — как у делителя
                _ => left.with(
                    right,
                    |a, b| {
                        let rest = a.checked_rem(b)?;
                        Some(if rest != 0 && (rest < 0) != (b < 0) { rest + b } else { rest })
                    },
                    |a, b| a - b * (a / b).floor(),
                ),
            };
        }
        Some(left)
    }

    fn signed(&mut self) -> Option<Number> {
        self.depth += 1;
        if self.depth > 100 {
            return None; // тысяча скобок подряд — это не пример, а попытка уронить программу
        }
        let value = match self.sign() {
            Some("+") => {
                self.take("+");
                self.signed()
            }
            Some("-") => {
                self.take("-");
                self.signed().map(|n| Number::Whole(0).with(n, i128::checked_sub, |_, b| -b))
            }
            _ => self.power(),
        };
        self.depth -= 1;
        value
    }

    fn power(&mut self) -> Option<Number> {
        let base = self.atom()?;
        if self.sign() != Some("**") {
            return Some(base);
        }
        self.take("**");
        let power = self.signed()?;
        if power.real().abs() > 100.0 || base.real().abs() > 1e6 {
            return None;
        }
        let exact = |a: i128, b: i128| u32::try_from(b).ok().and_then(|b| a.checked_pow(b));
        let value = base.with(power, exact, f64::powf);
        value.real().is_finite().then_some(value)
    }

    fn atom(&mut self) -> Option<Number> {
        if self.sign() == Some("(") {
            self.take("(");
            let value = self.sum()?;
            if self.sign() != Some(")") {
                return None;
            }
            self.take(")");
            return Some(value);
        }
        let start = self.at;
        while self.source.get(self.at).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
            self.at += 1;
        }
        let digits: String = self.source[start..self.at].iter().collect();
        if digits.contains('.') {
            return digits.parse().ok().map(Number::Real);
        }
        digits.parse().ok().map(Number::Whole).or_else(|| digits.parse().ok().map(Number::Real))
    }
}

pub fn resolve(phrase: &Phrase) -> Option<(Value, f64)> {
    let value = calculate(&phrase.raw()).or_else(|| calculate(&phrase.joined()))?;
    Some((Value::Text(shown(value)), 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(text: &str) -> Option<String> {
        calculate(text).map(shown)
    }

    #[test]
    fn counts() {
        for (text, want) in [
            ("2 плюс 2 умножить на 3", "8"),
            ("15 процентов от 200", "30"),
            ("корень из 81", "9"),
            ("10 разделить на 3", "3,33333"),
            ("2 в степени 10", "1024"),
            ("5 в квадрате", "25"),
            ("-2 ** 2", "-4"),
            ("2 ** 3 ** 2", "512"),
            ("-7 % 3", "2"),
            ("1,5 + 1,5", "3"),
            ("3 х 4", "12"),
            ("(1 + 2) * 3", "9"),
            ("1 / 1000000", "1e-06"),
            ("1234567 / 2", "617284"),
            ("99999999999999999999 + 1", "100000000000000000000"),
        ] {
            assert_eq!(check(text).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn refuses() {
        for text in ["привет", "25", "5 / 0", "1000001 ** 2", "2 ** 1000", "7 // 2", "2 3 +", "(2 + 3", "15%", "9 ** 9 ** 9", "..+1"] {
            assert_eq!(check(text), None, "{text}");
        }
        assert_eq!(check(&("(".repeat(5000) + "1+1" + &")".repeat(5000))), None);
    }
}
