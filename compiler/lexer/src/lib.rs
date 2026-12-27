use aero_diagnostics::{AeroError, ErrorCategory, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Keywords
    Set,
    Const,
    Function,
    Kernel,
    Driver,
    Interrupt,
    Packed,
    Asm,
    Impl,
    Export,
    Extern,
    Return,
    If,
    Else,
    Elif,
    Is,
    Guard,
    Defer,
    While,
    Until,
    Loop,
    For,
    In,
    Match,
    As,
    Break,
    Continue,
    Struct,
    Enum,
    Module,
    Use,
    True,
    False,
    Null,
    Unsafe,

    // Identifiers & Literals
    Ident(String),
    IntLit(i64),
    FloatLit(f64),
    StringLit(String),
    InterpString(String),
    CharLit(char),

    // Operators
    Plus,
    PlusPlus,
    Minus,
    MinusMinus,
    Star,
    StarStar,
    Slash,
    Percent,
    Tilde,
    Eq,
    EqEq,
    Bang,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AndAnd,
    OrOr,
    Amp,
    Pipe,
    PipeGt,           // |>
    Caret,
    Shl,
    Shr,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    AmpEq,
    PipeEq,
    CaretEq,
    ShlEq,
    ShrEq,
    Arrow,            // ->
    FatArrow,         // =>
    DotDot,           // ..
    DotDotEq,         // ..=
    QuestionQuestion, // ??

    // Punctuation
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    ColonColon,
    Semicolon,
    Dot,
    Question,

    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

pub struct Lexer<'a> {
    file: String,
    chars: Vec<char>,
    pos: usize,
    line: usize,
    column: usize,
    _src: &'a str,
}

impl<'a> Lexer<'a> {
    pub fn new(file: impl Into<String>, src: &'a str) -> Self {
        let clean = src.strip_prefix('\u{FEFF}').unwrap_or(src);
        Self {
            file: file.into(),
            chars: clean.chars().collect(),
            pos: 0,
            line: 1,
            column: 1,
            _src: clean,
        }
    }

    pub fn tokenize(mut self) -> Result<Vec<Token>, Vec<AeroError>> {
        let mut tokens = Vec::new();
        let mut errors = Vec::new();

        loop {
            self.skip_whitespace_and_comments(&mut errors);
            let line = self.line;
            let col = self.column;

            let Some(ch) = self.peek() else {
                tokens.push(Token {
                    kind: TokenKind::Eof,
                    span: Span::new(&self.file, line, col, 0),
                });
                break;
            };

            if ch.is_ascii_alphabetic() || ch == '_' {
                tokens.push(self.lex_ident(line, col));
                continue;
            }

            if ch.is_ascii_digit() {
                match self.lex_number(line, col) {
                    Ok(tok) => tokens.push(tok),
                    Err(e) => errors.push(e),
                }
                continue;
            }

            if ch == '!' && self.peek_next() == Some('"') {
                self.advance(); // consume '!'
                let res = if self.peek_next() == Some('"') && self.chars.get(self.pos + 2) == Some(&'"') {
                    self.lex_multiline_string(line, col)
                } else {
                    self.lex_string(line, col)
                };
                match res {
                    Ok(mut tok) => {
                        if let TokenKind::StringLit(raw) = tok.kind {
                            tok.kind = TokenKind::InterpString(raw);
                        }
                        tokens.push(tok);
                    }
                    Err(e) => errors.push(e),
                }
                continue;
            }

            if ch == '$' && self.peek_next() == Some('"') {
                self.advance(); // consume '$'
                errors.push(AeroError::new(
                    "E107",
                    ErrorCategory::Lexer,
                    Span::new(&self.file, line, col, 2),
                    "The '$' string interpolation prefix has been removed from AERO.",
                    "Use '!' instead, e.g. !\"Hello !name\" or !\"Value: {expr}\".",
                ));
                let _ = self.lex_string(line, col);
                continue;
            }

            if ch == '"' {
                if self.peek_next() == Some('"') && self.chars.get(self.pos + 2) == Some(&'"') {
                    match self.lex_multiline_string(line, col) {
                        Ok(tok) => tokens.push(tok),
                        Err(e) => errors.push(e),
                    }
                } else {
                    match self.lex_string(line, col) {
                        Ok(tok) => tokens.push(tok),
                        Err(e) => errors.push(e),
                    }
                }
                continue;
            }

            if ch == '\'' {
                match self.lex_char(line, col) {
                    Ok(tok) => tokens.push(tok),
                    Err(e) => errors.push(e),
                }
                continue;
            }

            self.advance();
            let kind = match ch {
                '+' => {
                    if self.match_char('=') {
                        TokenKind::PlusEq
                    } else if self.match_char('+') {
                        TokenKind::PlusPlus
                    } else {
                        TokenKind::Plus
                    }
                }
                '-' => {
                    if self.match_char('>') {
                        TokenKind::Arrow
                    } else if self.match_char('=') {
                        TokenKind::MinusEq
                    } else if self.match_char('-') {
                        TokenKind::MinusMinus
                    } else {
                        TokenKind::Minus
                    }
                }
                '*' => {
                    if self.match_char('=') {
                        TokenKind::StarEq
                    } else if self.match_char('*') {
                        TokenKind::StarStar
                    } else {
                        TokenKind::Star
                    }
                }
                '/' => {
                    if self.match_char('=') {
                        TokenKind::SlashEq
                    } else {
                        TokenKind::Slash
                    }
                }
                '%' => {
                    if self.match_char('=') {
                        TokenKind::PercentEq
                    } else {
                        TokenKind::Percent
                    }
                }
                '~' => TokenKind::Tilde,
                '=' => {
                    if self.match_char('=') {
                        TokenKind::EqEq
                    } else if self.match_char('>') {
                        TokenKind::FatArrow
                    } else {
                        TokenKind::Eq
                    }
                }
                '!' => {
                    if self.match_char('=') {
                        TokenKind::BangEq
                    } else {
                        TokenKind::Bang
                    }
                }
                '<' => {
                    if self.match_char('=') {
                        TokenKind::LtEq
                    } else if self.match_char('<') {
                        if self.match_char('=') {
                            TokenKind::ShlEq
                        } else {
                            TokenKind::Shl
                        }
                    } else {
                        TokenKind::Lt
                    }
                }
                '>' => {
                    if self.match_char('=') {
                        TokenKind::GtEq
                    } else if self.match_char('>') {
                        if self.match_char('=') {
                            TokenKind::ShrEq
                        } else {
                            TokenKind::Shr
                        }
                    } else {
                        TokenKind::Gt
                    }
                }
                '&' => {
                    if self.match_char('&') {
                        TokenKind::AndAnd
                    } else if self.match_char('=') {
                        TokenKind::AmpEq
                    } else {
                        TokenKind::Amp
                    }
                }
                '|' => {
                    if self.match_char('|') {
                        TokenKind::OrOr
                    } else if self.match_char('>') {
                        TokenKind::PipeGt
                    } else if self.match_char('=') {
                        TokenKind::PipeEq
                    } else {
                        TokenKind::Pipe
                    }
                }
                '^' => {
                    if self.match_char('=') {
                        TokenKind::CaretEq
                    } else {
                        TokenKind::Caret
                    }
                }
                '(' => TokenKind::LParen,
                ')' => TokenKind::RParen,
                '{' => TokenKind::LBrace,
                '}' => TokenKind::RBrace,
                '[' => TokenKind::LBracket,
                ']' => TokenKind::RBracket,
                ',' => TokenKind::Comma,
                ':' => {
                    if self.match_char(':') {
                        TokenKind::ColonColon
                    } else {
                        TokenKind::Colon
                    }
                }
                ';' => TokenKind::Semicolon,
                '.' => {
                    if self.match_char('.') {
                        if self.match_char('=') {
                            TokenKind::DotDotEq
                        } else {
                            TokenKind::DotDot
                        }
                    } else {
                        TokenKind::Dot
                    }
                }
                '?' => {
                    if self.match_char('?') {
                        TokenKind::QuestionQuestion
                    } else {
                        TokenKind::Question
                    }
                }
                other => {
                    errors.push(AeroError::new(
                        "E101",
                        ErrorCategory::Lexer,
                        Span::new(&self.file, line, col, 1),
                        format!("Unexpected character '{}'.", other),
                        "Remove or escape the unsupported character.",
                    ));
                    continue;
                }
            };

            let len = self.column.saturating_sub(col).max(1);
            tokens.push(Token {
                kind,
                span: Span::new(&self.file, line, col, len),
            });
        }

        if errors.is_empty() {
            Ok(tokens)
        } else {
            Err(errors)
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<char> {
        self.chars.get(self.pos + 1).copied()
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        if ch == '\n' {
            self.line += 1;
            self.column = 1;
        } else if ch == '\t' {
            self.column += 4;
        } else {
            self.column += 1;
        }
        Some(ch)
    }

    fn match_char(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn skip_whitespace_and_comments(&mut self, errors: &mut Vec<AeroError>) {
        loop {
            while let Some(c) = self.peek() {
                if c.is_whitespace() {
                    self.advance();
                } else {
                    break;
                }
            }

            if self.peek() == Some('/') && self.peek_next() == Some('/') {
                while let Some(c) = self.advance() {
                    if c == '\n' {
                        break;
                    }
                }
                continue;
            }

            if self.peek() == Some('/') && self.peek_next() == Some('*') {
                let start_line = self.line;
                let start_col = self.column;
                self.advance();
                self.advance();
                let mut closed = false;
                while let Some(c) = self.advance() {
                    if c == '*' && self.peek() == Some('/') {
                        self.advance();
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    errors.push(AeroError::new(
                        "E102",
                        ErrorCategory::Lexer,
                        Span::new(&self.file, start_line, start_col, 2),
                        "Unterminated block comment.",
                        "Close the comment with '*/'.",
                    ));
                }
                continue;
            }

            break;
        }
    }

    fn lex_ident(&mut self, line: usize, col: usize) -> Token {
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == '_' {
                s.push(c);
                self.advance();
            } else {
                break;
            }
        }
        let len = s.len();
        let kind = match s.as_str() {
            "set" => TokenKind::Set,
            "const" => TokenKind::Const,
            "function" | "fn" => TokenKind::Function,
            "kernel" => TokenKind::Kernel,
            "driver" => TokenKind::Driver,
            "interrupt" => TokenKind::Interrupt,
            "packed" => TokenKind::Packed,
            "asm" => TokenKind::Asm,
            "impl" => TokenKind::Impl,
            "export" => TokenKind::Export,
            "extern" => TokenKind::Extern,
            "return" => TokenKind::Return,
            "if" => TokenKind::If,
            "else" => TokenKind::Else,
            "elif" => TokenKind::Elif,
            "is" => TokenKind::Is,
            "guard" => TokenKind::Guard,
            "defer" => TokenKind::Defer,
            "while" => TokenKind::While,
            "until" => TokenKind::Until,
            "loop" => TokenKind::Loop,
            "for" => TokenKind::For,
            "in" => TokenKind::In,
            "match" => TokenKind::Match,
            "as" => TokenKind::As,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "struct" => TokenKind::Struct,
            "enum" => TokenKind::Enum,
            "module" => TokenKind::Module,
            "use" => TokenKind::Use,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "null" => TokenKind::Null,
            "unsafe" => TokenKind::Unsafe,
            "and" => TokenKind::AndAnd,
            "or" => TokenKind::OrOr,
            "not" => TokenKind::Bang,
            _ => TokenKind::Ident(s),
        };
        Token {
            kind,
            span: Span::new(&self.file, line, col, len),
        }
    }

    fn lex_number(&mut self, line: usize, col: usize) -> Result<Token, AeroError> {
        let mut s = String::new();
        let mut is_float = false;

        // Hex literal support: 0x...
        if self.peek() == Some('0') && matches!(self.peek_next(), Some('x') | Some('X')) {
            self.advance();
            self.advance();
            let mut hex = String::new();
            while let Some(c) = self.peek() {
                if c.is_ascii_hexdigit() || c == '_' {
                    if c != '_' {
                        hex.push(c);
                    }
                    self.advance();
                } else if c.is_ascii_alphanumeric() {
                    return Err(AeroError::new(
                        "E103",
                        ErrorCategory::Lexer,
                        Span::new(&self.file, line, col, hex.len() + 3),
                        format!("Invalid digit '{}' in hexadecimal literal '0x{}{}'.", c, hex, c),
                        "Use only hex digits (0-9, a-f, A-F).",
                    ));
                } else {
                    break;
                }
            }
            let uval = u64::from_str_radix(&hex, 16).map_err(|_| {
                AeroError::new(
                    "E103",
                    ErrorCategory::Lexer,
                    Span::new(&self.file, line, col, hex.len() + 2),
                    format!("Invalid hexadecimal literal '0x{}'.", hex),
                    "Ensure the literal contains valid hex digits (0-9, a-f).",
                )
            })?;
            return Ok(Token {
                kind: TokenKind::IntLit(uval as i64),
                span: Span::new(&self.file, line, col, hex.len() + 2),
            });
        }

        // Binary literal support: 0b1010_1100
        if self.peek() == Some('0') && matches!(self.peek_next(), Some('b') | Some('B')) {
            self.advance();
            self.advance();
            let mut bin = String::new();
            while let Some(c) = self.peek() {
                if c == '0' || c == '1' || c == '_' {
                    if c != '_' {
                        bin.push(c);
                    }
                    self.advance();
                } else if c.is_ascii_alphanumeric() {
                    return Err(AeroError::new(
                        "E103",
                        ErrorCategory::Lexer,
                        Span::new(&self.file, line, col, bin.len() + 3),
                        format!("Invalid digit '{}' in binary literal '0b{}{}'.", c, bin, c),
                        "Use only binary digits (0, 1).",
                    ));
                } else {
                    break;
                }
            }
            let uval = u64::from_str_radix(&bin, 2).map_err(|_| {
                AeroError::new(
                    "E103",
                    ErrorCategory::Lexer,
                    Span::new(&self.file, line, col, bin.len() + 2),
                    format!("Invalid binary literal '0b{}'.", bin),
                    "Ensure the literal contains valid binary digits (0, 1).",
                )
            })?;
            return Ok(Token {
                kind: TokenKind::IntLit(uval as i64),
                span: Span::new(&self.file, line, col, bin.len() + 2),
            });
        }

        // Octal literal support: 0o755
        if self.peek() == Some('0') && matches!(self.peek_next(), Some('o') | Some('O')) {
            self.advance();
            self.advance();
            let mut oct = String::new();
            while let Some(c) = self.peek() {
                if ('0'..='7').contains(&c) || c == '_' {
                    if c != '_' {
                        oct.push(c);
                    }
                    self.advance();
                } else if c.is_ascii_alphanumeric() {
                    return Err(AeroError::new(
                        "E103",
                        ErrorCategory::Lexer,
                        Span::new(&self.file, line, col, oct.len() + 3),
                        format!("Invalid digit '{}' in octal literal '0o{}{}'.", c, oct, c),
                        "Use only octal digits (0-7).",
                    ));
                } else {
                    break;
                }
            }
            let uval = u64::from_str_radix(&oct, 8).map_err(|_| {
                AeroError::new(
                    "E103",
                    ErrorCategory::Lexer,
                    Span::new(&self.file, line, col, oct.len() + 2),
                    format!("Invalid octal literal '0o{}'.", oct),
                    "Ensure the literal contains valid octal digits (0-7).",
                )
            })?;
            return Ok(Token {
                kind: TokenKind::IntLit(uval as i64),
                span: Span::new(&self.file, line, col, oct.len() + 2),
            });
        }

        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                s.push(c);
                self.advance();
            } else if c == '_' {
                self.advance();
            } else if c == '.' && !is_float && self.peek_next().is_some_and(|n| n.is_ascii_digit())
            {
                is_float = true;
                s.push(c);
                self.advance();
            } else if (c == 'e' || c == 'E') && !s.contains('e') && !s.contains('E') {
                is_float = true;
                s.push(c);
                self.advance();
                if matches!(self.peek(), Some('+') | Some('-')) {
                    if let Some(sign) = self.advance() {
                        s.push(sign);
                    }
                }
            } else {
                break;
            }
        }

        let len = s.len();
        if is_float {
            let val: f64 = s.parse().map_err(|_| {
                AeroError::new(
                    "E104",
                    ErrorCategory::Lexer,
                    Span::new(&self.file, line, col, len),
                    format!("Invalid floating-point literal '{}'.", s),
                    "Check the numeric literal formatting.",
                )
            })?;
            Ok(Token {
                kind: TokenKind::FloatLit(val),
                span: Span::new(&self.file, line, col, len),
            })
        } else {
            let val: i64 = s.parse().map_err(|_| {
                AeroError::new(
                    "E103",
                    ErrorCategory::Lexer,
                    Span::new(&self.file, line, col, len),
                    format!("Integer literal '{}' is out of 64-bit signed range.", s),
                    "Use a smaller integer value.",
                )
            })?;
            Ok(Token {
                kind: TokenKind::IntLit(val),
                span: Span::new(&self.file, line, col, len),
            })
        }
    }

    fn lex_multiline_string(&mut self, line: usize, col: usize) -> Result<Token, AeroError> {
        self.advance();
        self.advance();
        self.advance(); // opening '"""'
        // Skip optional leading newline right after opening """
        if self.peek() == Some('\r') && self.peek_next() == Some('\n') {
            self.advance();
            self.advance();
        } else if self.peek() == Some('\n') {
            self.advance();
        }
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if c == '"' && self.peek_next() == Some('"') && self.chars.get(self.pos + 2) == Some(&'"') {
                self.advance();
                self.advance();
                self.advance();
                return Ok(Token {
                    kind: TokenKind::StringLit(s.clone()),
                    span: Span::new(&self.file, line, col, s.len() + 6),
                });
            }
            self.advance();
            s.push(c);
        }
        Err(AeroError::new(
            "E105",
            ErrorCategory::Lexer,
            Span::new(&self.file, line, col, 3),
            "Unterminated multi-line string literal.",
            "Close the multi-line string with '\"\"\"'.",
        ))
    }

    fn lex_string(&mut self, line: usize, col: usize) -> Result<Token, AeroError> {
        self.advance(); // opening '"'
        let mut s = String::new();
        while let Some(c) = self.advance() {
            match c {
                '"' => {
                    return Ok(Token {
                        kind: TokenKind::StringLit(s.clone()),
                        span: Span::new(&self.file, line, col, s.len() + 2),
                    });
                }
                '\\' => {
                    let Some(esc) = self.advance() else {
                        break;
                    };
                    match esc {
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        'b' => s.push('\x08'),
                        '\\' => s.push('\\'),
                        '"' => s.push('"'),
                        '0' => s.push('\0'),
                        other => s.push(other),
                    }
                }
                '\n' => {
                    return Err(AeroError::new(
                        "E105",
                        ErrorCategory::Lexer,
                        Span::new(&self.file, line, col, s.len() + 1),
                        "Unterminated string literal.",
                        "Close the string with '\"' before the end of the line.",
                    ));
                }
                other => s.push(other),
            }
        }
        Err(AeroError::new(
            "E105",
            ErrorCategory::Lexer,
            Span::new(&self.file, line, col, s.len() + 1),
            "Unterminated string literal at end of file.",
            "Add a closing '\"' quote.",
        ))
    }

    fn lex_char(&mut self, line: usize, col: usize) -> Result<Token, AeroError> {
        self.advance(); // opening '\''
        let Some(c) = self.advance() else {
            return Err(AeroError::new(
                "E106",
                ErrorCategory::Lexer,
                Span::new(&self.file, line, col, 1),
                "Unterminated character literal.",
                "Provide a character followed by closing \"'\".",
            ));
        };
        let value = if c == '\\' {
            match self.advance() {
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some('\\') => '\\',
                Some('\'') => '\'',
                Some('0') => '\0',
                Some(o) => o,
                None => '\0',
            }
        } else {
            c
        };
        if !self.match_char('\'') {
            return Err(AeroError::new(
                "E106",
                ErrorCategory::Lexer,
                Span::new(&self.file, line, col, 3),
                "Character literal must contain a single character and end with \"'\".",
                "Use double quotes \"...\" for multi-character strings.",
            ));
        }
        Ok(Token {
            kind: TokenKind::CharLit(value),
            span: Span::new(&self.file, line, col, 3),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_basic_aero_program() {
        let src = r#"
            function main() {
                set x: int32 = 42
                print("Hello AERO!")
            }
        "#;
        let toks = Lexer::new("test.ar", src).tokenize().expect("lex ok");
        assert!(matches!(toks[0].kind, TokenKind::Function));
        assert!(matches!(toks[1].kind, TokenKind::Ident(ref s) if s == "main"));
    }

    #[test]
    fn lexes_bang_interp_and_rejects_dollar_interp() {
        let toks = Lexer::new("t.ar", r#"print(!"Ad: !ad", !flag, a != b)"#).tokenize().expect("lex ok");
        assert!(toks.iter().any(|t| matches!(&t.kind, TokenKind::InterpString(s) if s == "Ad: !ad")));
        assert!(toks.iter().any(|t| matches!(t.kind, TokenKind::Bang)));
        assert!(toks.iter().any(|t| matches!(t.kind, TokenKind::BangEq)));

        let errs = Lexer::new("t.ar", r#"print($"old")"#).tokenize().unwrap_err();
        assert!(errs.iter().any(|e| e.code == "E107"));
    }
}
