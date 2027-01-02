use std::collections::BTreeMap;
pub type Numbers = BTreeMap<String, i64>;

// Numeric parameter grammar. Never delegate expressions to the webview.
struct Parser<'a> {
    rest: &'a str,
    vars: &'a Numbers,
    syntax_only: bool,
}
impl Parser<'_> {
    fn take(&mut self, c: char) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(next) = self.rest.strip_prefix(c) {
            self.rest = next;
            true
        } else {
            false
        }
    }
    fn term(&mut self, depth: usize) -> Result<i64, String> {
        if depth > 48 {
            return Err("表达式嵌套过深".into());
        }
        self.rest = self.rest.trim_start();
        for name in ["min", "max", "abs"] {
            if let Some(rest) = self.rest.strip_prefix(name) {
                self.rest = rest;
                if !self.take('(') {
                    return Err("函数需要左括号".into());
                }
                let left = self.sum(depth + 1)?;
                let result = if name == "abs" {
                    left.checked_abs().ok_or("绝对值超出范围")?
                } else {
                    if !self.take(',') {
                        return Err("需要两个参数".into());
                    }
                    let right = self.sum(depth + 1)?;
                    if name == "min" {
                        left.min(right)
                    } else {
                        left.max(right)
                    }
                };
                if !self.take(')') {
                    return Err("函数缺少右括号".into());
                }
                return Ok(result);
            }
        }
        if self.take('(') {
            let n = self.sum(depth + 1)?;
            if !self.take(')') {
                return Err("缺少右括号".into());
            }
            return Ok(n);
        }
        if self.take('-') {
            return self.term(depth + 1)?.checked_neg().ok_or("数值溢出".into());
        }
        let variable = self.take('$');
        let stop = self
            .rest
            .find(|c: char| {
                if variable {
                    !(c.is_alphanumeric() || c == '_' || c == '.')
                } else {
                    !c.is_ascii_digit()
                }
            })
            .unwrap_or(self.rest.len());
        let (word, tail) = self.rest.split_at(stop);
        self.rest = tail;
        if word.is_empty() {
            return Err("缺少数值或变量名".into());
        }
        if variable {
            return self
                .vars
                .get(word)
                .map(|v| if self.syntax_only { 0 } else { *v })
                .ok_or_else(|| format!("找不到变量 {word}"));
        }
        word.parse()
            .map(|v| if self.syntax_only { 0 } else { v })
            .map_err(|_| "无效的整数".into())
    }
    fn product(&mut self, depth: usize) -> Result<i64, String> {
        let mut n = self.term(depth)?;
        loop {
            n = if self.take('*') {
                n.checked_mul(self.term(depth)?)
            } else if self.take('/') {
                n.checked_div(self.term(depth)?)
            } else if self.take('%') {
                n.checked_rem(self.term(depth)?)
            } else {
                return Ok(n);
            }
            .or(self.syntax_only.then_some(0))
            .ok_or("除数为零或数值溢出")?;
        }
    }
    fn sum(&mut self, depth: usize) -> Result<i64, String> {
        let mut n = self.product(depth)?;
        loop {
            n = if self.take('+') {
                n.checked_add(self.product(depth)?)
            } else if self.take('-') {
                n.checked_sub(self.product(depth)?)
            } else {
                return Ok(n);
            }
            .or(self.syntax_only.then_some(0))
            .ok_or("数值溢出")?;
        }
    }
}

pub fn number(source: &str, vars: &Numbers) -> Result<i64, String> {
    parse_number(source, vars, false)
}

// Dynamic settings may refer to parameters whose defaults are zero, including divisors.
pub fn defer_number(source: &str, vars: &Numbers) -> Result<bool, String> {
    if !source.contains('$') {
        return Ok(false);
    }
    parse_number(source, vars, true)?;
    Ok(true)
}

fn parse_number(source: &str, vars: &Numbers, syntax_only: bool) -> Result<i64, String> {
    let text = source.trim();
    if !text.starts_with(['=', '$']) {
        return text
            .parse()
            .map_err(|_| "请输入整数、变量或以 = 开头的表达式".into());
    }
    let mut p = Parser {
        rest: text.strip_prefix('=').unwrap_or(text),
        vars,
        syntax_only,
    };
    let n = if text.starts_with('=') {
        p.sum(0)?
    } else {
        p.term(0)?
    };
    if !p.rest.trim().is_empty() {
        return Err("表达式有多余内容，运算请以 = 开头".into());
    }
    Ok(n)
}

pub fn validate_condition(source: &str, vars: &Numbers) -> Result<(), String> {
    parse_condition(source, vars, source.contains('$')).map(drop)
}

pub fn condition(source: &str, vars: &Numbers) -> Result<bool, String> {
    parse_condition(source, vars, false)
}

fn parse_condition(source: &str, vars: &Numbers, syntax_only: bool) -> Result<bool, String> {
    let text = source.trim().strip_prefix('=').unwrap_or(source).trim();
    let mut any = false;
    for disjunct in text.split("||") {
        let mut all = true;
        for clause in disjunct.split("&&") {
            let mut p = Parser {
                rest: clause,
                vars,
                syntax_only,
            };
            let left = p.sum(0)?;
            let op = ["==", "!=", ">=", "<=", ">", "<"]
                .into_iter()
                .find(|op| p.rest.starts_with(op))
                .ok_or("条件需要比较运算符")?;
            p.rest = &p.rest[op.len()..];
            let right = p.sum(0)?;
            if !p.rest.trim().is_empty() {
                return Err("条件包含多余内容".into());
            }
            all &= match op {
                "==" => left == right,
                "!=" => left != right,
                ">=" => left >= right,
                "<=" => left <= right,
                ">" => left > right,
                "<" => left < right,
                _ => unreachable!(),
            };
        }
        any |= all;
    }
    Ok(any)
}

#[test]
fn combination_conditions() {
    let vars = Numbers::from([("次数".into(), 3)]);
    assert!(condition("=$次数 > 1 && $次数 <= 3 || 0 == 1", &vars).unwrap());
    assert!(!condition("=$次数 != 3 || 2 < 1", &vars).unwrap());
    assert!(condition("=1 == 1 || $次数 < ", &vars).is_err());
}

#[test]
fn arithmetic() {
    let vars = Numbers::from([("基础延时".into(), 250)]);
    assert_eq!(number("=$基础延时 * 2", &vars).unwrap(), 500);
    assert_eq!(number("=2+3*(11-1)", &vars).unwrap(), 32);
    for bad in [
        "=$无",
        "=3/0",
        "=9223372036854775807+1",
        "$基础延时*2",
        "=()",
        "=1+",
    ] {
        assert!(number(bad, &vars).is_err())
    }
}
#[test]
fn nested_numeric_functions() {
    let vars = Numbers::from([("间隔".into(), -42)]);
    assert_eq!(
        number("=min(100, max(abs($间隔), 5) * 2)", &vars).unwrap(),
        84
    );
    assert!(number("=min(5)", &vars).is_err());
    assert!(number("=abs(0 - 9223372036854775807 - 1)", &vars).is_err());
}
