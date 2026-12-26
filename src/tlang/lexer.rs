//! Turns T source text into tokens. Comments are `// ...` and `/* ... */`.

/// One piece of T source.
#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    /// A name or a keyword.
    Ident(String),
    /// A number, or a character in quotes such as `'A'`.
    Num(u128),
    /// Text in double quotes, with the escapes already done.
    Str(Vec<u8>),
    /// `.bits` or `.ram`: the name, and the rest of the line.
    Directive(String, String),
    /// An operator or a bracket.
    Punct(&'static str),
    /// The end of the file.
    End,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: usize,
}

/// Every operator. Longer ones come first, so `<<=` is not read as `<` `<` `=`.
const PUNCTUATION: &[&str] = &[
    "<<=", ">>=", "==", "!=", "<=", ">=", "&&", "||", "<<", ">>", "+=", "-=", "*=", "/=", "%=", "&=", "|=",
    "^=", "+", "-", "*", "/", "%", "&", "|", "^", "~", "!", "<", ">", "=", "(", ")", "{", "}", "[", "]", ";",
    ",",
];

/// Split `text` into tokens. `file` is only used in error messages.
pub fn lex(file: &str, text: &str) -> Result<Vec<Token>, String> {
    let mut lexer = Lexer { file, chars: text.chars().collect(), at: 0, line: 1 };
    lexer.run()
}

struct Lexer<'a> {
    file: &'a str,
    chars: Vec<char>,
    at: usize,
    line: usize,
}

impl Lexer<'_> {
    fn peek(&self, offset: usize) -> char {
        self.chars.get(self.at + offset).copied().unwrap_or('\0')
    }

    fn error<T>(&self, message: impl Into<String>) -> Result<T, String> {
        Err(format!("{}:{}: {}", self.file, self.line, message.into()))
    }

    fn run(&mut self) -> Result<Vec<Token>, String> {
        let mut tokens = Vec::new();
        while self.at < self.chars.len() {
            let c = self.chars[self.at];
            if c == '\n' {
                self.line += 1;
                self.at += 1;
                continue;
            }
            if c.is_whitespace() {
                self.at += 1;
                continue;
            }
            if c == '/' && self.peek(1) == '/' {
                while self.at < self.chars.len() && self.chars[self.at] != '\n' {
                    self.at += 1;
                }
                continue;
            }
            if c == '/' && self.peek(1) == '*' {
                self.block_comment()?;
                continue;
            }
            let line = self.line;
            let tok = if c.is_ascii_alphabetic() || c == '_' {
                self.word()
            } else if c.is_ascii_digit() {
                self.number()?
            } else if c == '\'' {
                self.char_literal()?
            } else if c == '"' {
                self.text()?
            } else if c == '.' && self.peek(1).is_ascii_alphabetic() {
                self.directive()
            } else {
                self.punctuation()?
            };
            tokens.push(Token { tok, line });
        }
        tokens.push(Token { tok: Tok::End, line: self.line });
        Ok(tokens)
    }

    fn block_comment(&mut self) -> Result<(), String> {
        self.at += 2;
        loop {
            if self.at >= self.chars.len() {
                return self.error("a /* comment is never closed");
            }
            if self.chars[self.at] == '*' && self.peek(1) == '/' {
                self.at += 2;
                return Ok(());
            }
            if self.chars[self.at] == '\n' {
                self.line += 1;
            }
            self.at += 1;
        }
    }

    fn word(&mut self) -> Tok {
        let start = self.at;
        while self.peek(0).is_ascii_alphanumeric() || self.peek(0) == '_' {
            self.at += 1;
        }
        Tok::Ident(self.chars[start..self.at].iter().collect())
    }

    /// `42`, `0x2a`, `0b101`; underscores may be used to group digits.
    fn number(&mut self) -> Result<Tok, String> {
        let start = self.at;
        while self.peek(0).is_ascii_alphanumeric() || self.peek(0) == '_' {
            self.at += 1;
        }
        let text: String = self.chars[start..self.at].iter().filter(|&&c| c != '_').collect();
        let lower = text.to_ascii_lowercase();
        let (digits, radix) = if let Some(hex) = lower.strip_prefix("0x") {
            (hex, 16)
        } else if let Some(bin) = lower.strip_prefix("0b") {
            (bin, 2)
        } else {
            (lower.as_str(), 10)
        };
        match u128::from_str_radix(digits, radix) {
            Ok(n) => Ok(Tok::Num(n)),
            Err(_) => self.error(format!("'{text}' is not a number")),
        }
    }

    fn char_literal(&mut self) -> Result<Tok, String> {
        self.at += 1;
        let c = self.peek(0);
        let value = if c == '\\' {
            self.at += 1;
            self.escape()? as u128
        } else if c == '\'' || c == '\n' || c == '\0' {
            return self.error("an empty or broken 'character'");
        } else {
            self.at += 1;
            c as u128
        };
        if self.peek(0) != '\'' {
            return self.error("a 'character' must have exactly one character in it");
        }
        self.at += 1;
        Ok(Tok::Num(value))
    }

    fn text(&mut self) -> Result<Tok, String> {
        self.at += 1;
        let mut bytes = Vec::new();
        loop {
            let c = self.peek(0);
            if self.at >= self.chars.len() || c == '\n' {
                return self.error("text in quotes is never closed");
            }
            self.at += 1;
            match c {
                '"' => return Ok(Tok::Str(bytes)),
                '\\' => bytes.push(self.escape()?),
                _ => {
                    let mut buffer = [0; 4];
                    bytes.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
                }
            }
        }
    }

    /// The character after a backslash (already past the backslash).
    fn escape(&mut self) -> Result<u8, String> {
        let c = self.peek(0);
        let value = match c {
            'n' => b'\n',
            't' => b'\t',
            'r' => b'\r',
            '0' => 0,
            'e' => 27,
            '\\' | '\'' | '"' => c as u8,
            _ => return self.error(format!("unknown escape \\{c}")),
        };
        self.at += 1;
        Ok(value)
    }

    /// `.bits 8` or `.ram 16K;`: the rest of the line is kept as the argument.
    fn directive(&mut self) -> Tok {
        self.at += 1;
        let start = self.at;
        while self.peek(0).is_ascii_alphanumeric() {
            self.at += 1;
        }
        let name: String = self.chars[start..self.at].iter().collect();
        let rest_start = self.at;
        while self.at < self.chars.len() && self.chars[self.at] != '\n' {
            self.at += 1;
        }
        let rest: String = self.chars[rest_start..self.at].iter().collect();
        let rest = rest.split("//").next().unwrap_or("").trim().trim_end_matches(';').trim();
        Tok::Directive(name, rest.to_string())
    }

    fn punctuation(&mut self) -> Result<Tok, String> {
        for &p in PUNCTUATION {
            if p.chars().enumerate().all(|(i, pc)| self.peek(i) == pc) {
                self.at += p.len();
                return Ok(Tok::Punct(p));
            }
        }
        self.error(format!("'{}' is not allowed here", self.peek(0)))
    }
}
