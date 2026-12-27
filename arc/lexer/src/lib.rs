use aero_diagnostics::{AeroError, ErrorCategory, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArcTokenKind {
    Ident(String),
    StringLit(String),
    BoolLit(bool),
    Eq,
    LBracket,
    RBracket,
    Comma,
    Eof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcToken {
    pub kind: ArcTokenKind,
    pub span: Span,
}

pub struct ArcLexer {
    file: String,
    chars: Vec<char>,
    pos: usize,
    line: usize,
    col: usize,
}

impl ArcLexer {
    pub fn new(file: impl Into<String>, src: &str) -> Self {
        Self {
            file: file.into(),
            chars: src.chars().collect(),
            pos: 0,
            line: 1,
            col: 1,
        }
    }

    pub fn tokenize(mut self) -> Result<Vec<ArcToken>, Vec<AeroError>> {
        let mut tokens = Vec::new();
        let mut errors = Vec::new();

        loop {
            self.skip_ws_and_comments();
            let line = self.line;
            let col = self.col;

            let Some(ch) = self.peek() else {
                tokens.push(ArcToken {
                    kind: ArcTokenKind::Eof,
                    span: Span::new(&self.file, line, col, 0),
                });
                break;
            };

            if ch == '"' {
                match self.lex_string(line, col) {
                    Ok(tok) => tokens.push(tok),
                    Err(e) => errors.push(e),
                }
                continue;
            }

            if ch.is_ascii_alphabetic() || ch == '_' {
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
                    "true" => ArcTokenKind::BoolLit(true),
                    "false" => ArcTokenKind::BoolLit(false),
                    _ => ArcTokenKind::Ident(s),
                };
                tokens.push(ArcToken {
                    kind,
                    span: Span::new(&self.file, line, col, len),
                });
                continue;
            }

            self.advance();
            let kind = match ch {
                '=' => ArcTokenKind::Eq,
                '[' => ArcTokenKind::LBracket,
                ']' => ArcTokenKind::RBracket,
                ',' => ArcTokenKind::Comma,
                other => {
                    errors.push(AeroError::new(
                        "E801",
                        ErrorCategory::Build,
                        Span::new(&self.file, line, col, 1),
                        format!("Unexpected character '{}' in ARC build file.", other),
                        "ARC files use 'key = \"value\"' assignments.",
                    ));
                    continue;
                }
            };
            tokens.push(ArcToken {
                kind,
                span: Span::new(&self.file, line, col, 1),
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
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            while let Some(c) = self.peek() {
                if c.is_whitespace() {
                    self.advance();
                } else {
                    break;
                }
            }
            if self.peek() == Some('#') || (self.peek() == Some('/') && self.peek_next() == Some('/')) {
                while let Some(c) = self.advance() {
                    if c == '\n' {
                        break;
                    }
                }
                continue;
            }
            break;
        }
    }

    fn lex_string(&mut self, line: usize, col: usize) -> Result<ArcToken, AeroError> {
        self.advance(); // '"'
        let mut s = String::new();
        while let Some(c) = self.advance() {
            match c {
                '"' => {
                    return Ok(ArcToken {
                        kind: ArcTokenKind::StringLit(s.clone()),
                        span: Span::new(&self.file, line, col, s.len() + 2),
                    });
                }
                '\\' => {
                    if let Some(esc) = self.advance() {
                        match esc {
                            '\\' => s.push('\\'),
                            '"' => s.push('"'),
                            other => {
                                s.push('\\');
                                s.push(other);
                            }
                        }
                    }
                }
                '\n' => {
                    return Err(AeroError::new(
                        "E802",
                        ErrorCategory::Build,
                        Span::new(&self.file, line, col, s.len() + 1),
                        "Unterminated string literal in ARC file.",
                        "Close the string value with '\"'.",
                    ));
                }
                other => s.push(other),
            }
        }
        Err(AeroError::new(
            "E802",
            ErrorCategory::Build,
            Span::new(&self.file, line, col, s.len() + 1),
            "Unterminated string literal at end of ARC file.",
            "Close the string value with '\"'.",
        ))
    }
}
