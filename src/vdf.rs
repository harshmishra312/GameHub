//! Reads Valve's text and binary "VDF" files.
#[derive(Debug, Clone)]
pub enum Vdf {
    Str(String),
    Num(u64),
    Obj(Vec<(String, Vdf)>),
}

impl Vdf {
    pub fn get(&self, k: &str) -> Option<&Vdf> {
        match self {
            Vdf::Obj(v) => v.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn path(&self, ks: &[&str]) -> Option<&Vdf> {
        ks.iter().try_fold(self, |v, k| v.get(k))
    }
    pub fn str(&self) -> &str {
        if let Vdf::Str(s) = self { s } else { "" }
    }
    pub fn num(&self) -> u64 {
        match self {
            Vdf::Num(n) => *n,
            Vdf::Str(s) => s.parse().unwrap_or(0),
            _ => 0,
        }
    }
    pub fn items(&self) -> &[(String, Vdf)] {
        if let Vdf::Obj(v) = self { v } else { &[] }
    }
}

pub fn parse_text(t: &str) -> Vdf {
    let b = t.as_bytes();
    let mut i = 0;
    Vdf::Obj(obj(b, &mut i, 0))
}

enum Tok {
    S(String),
    Open,
    Close,
    End,
}

fn token(b: &[u8], i: &mut usize) -> Tok {
    loop {
        match b.get(*i) {
            None => return Tok::End,
            Some(b'{') => { *i += 1; return Tok::Open }
            Some(b'}') => { *i += 1; return Tok::Close }
            Some(b'/') if b.get(*i + 1) == Some(&b'/') => {
                while *i < b.len() && b[*i] != b'\n' { *i += 1 }
            }
            Some(b'"') => {
                *i += 1;
                let mut s = Vec::new();
                while let Some(&c) = b.get(*i) {
                    *i += 1;
                    match c {
                        b'"' => break,
                        b'\\' => {
                            if let Some(&n) = b.get(*i) {
                                *i += 1;
                                s.push(match n { b'n' => b'\n', b't' => b'\t', o => o });
                            }
                        }
                        c => s.push(c),
                    }
                }
                return Tok::S(String::from_utf8_lossy(&s).into_owned());
            }
            Some(c) if c.is_ascii_whitespace() => *i += 1,
            Some(_) => {
                let s = *i;
                while *i < b.len() && !b[*i].is_ascii_whitespace() && !b"{}\"".contains(&b[*i]) { *i += 1 }
                return Tok::S(String::from_utf8_lossy(&b[s..*i]).into_owned());
            }
        }
    }
}

fn obj(b: &[u8], i: &mut usize, depth: u32) -> Vec<(String, Vdf)> {
    let mut v = Vec::new();
    while let Tok::S(k) = token(b, i) {
        match token(b, i) {
            Tok::S(s) => v.push((k, Vdf::Str(s))),
            Tok::Open if depth < 64 => { let o = obj(b, i, depth + 1); v.push((k, Vdf::Obj(o))) }
            _ => break,
        }
    }
    v
}

pub fn parse_binary(b: &[u8]) -> Vdf { parse_keyed(b, None) }
/// Steam's app list keeps the words apart and only writes their numbers.
pub fn parse_keyed(b: &[u8], words: Option<&[String]>) -> Vdf {
    let mut i = 0;
    Vdf::Obj(bin(b, &mut i, 0, words).unwrap_or_default())
}

pub fn cstr(b: &[u8], i: &mut usize) -> Option<String> {
    let e = b.get(*i..)?.iter().position(|c| *c == 0)?;
    let s = String::from_utf8_lossy(&b[*i..*i + e]).into_owned();
    *i += e + 1;
    Some(s)
}

fn bin(b: &[u8], i: &mut usize, depth: u32, words: Option<&[String]>) -> Option<Vec<(String, Vdf)>> {
    let mut v = Vec::new();
    while let Some(&t) = b.get(*i) {
        *i += 1;
        if t == 8 || depth > 32 {
            break;
        }
        let k = match words {
            Some(w) => { *i += 4; w.get(u32::from_le_bytes(b.get(*i - 4..*i)?.try_into().ok()?) as usize)?.clone() }
            None => cstr(b, i)?,
        };
        let val = match t {
            0 => Vdf::Obj(bin(b, i, depth + 1, words)?),
            1 => Vdf::Str(cstr(b, i)?),
            2 | 3 | 4 | 6 => {
                let n = u32::from_le_bytes(b.get(*i..*i + 4)?.try_into().ok()?);
                *i += 4;
                Vdf::Num(n as u64)
            }
            7 | 10 => {
                let n = u64::from_le_bytes(b.get(*i..*i + 8)?.try_into().ok()?);
                *i += 8;
                Vdf::Num(n)
            }
            _ => return Some(v),
        };
        v.push((k, val));
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text() {
        let v = parse_text("\"a\" { \"P\" \"H:\\\\Steam\" // c\n \"b\" { \"1\" \"2\" } }");
        assert_eq!(v.path(&["a", "p"]).unwrap().str(), "H:\\Steam");
        assert_eq!(v.path(&["a", "b", "1"]).unwrap().num(), 2);
    }
    #[test]
    fn broken_input_does_not_crash() {
        parse_text("\"a\" { \"b");
        parse_binary(&[0, b'a', 0, 7, b'b', 0, 1, 2]);
        parse_binary(&[1]);
    }
}
