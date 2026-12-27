use aero_diagnostics::{AeroError, ErrorCategory, Span};
use arc_lexer::{ArcToken, ArcTokenKind};

#[derive(Debug, Clone)]
pub enum ArcValue {
    Str(String),
    Bool(bool),
    List(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct ArcEntry {
    pub key: String,
    pub key_span: Span,
    pub value: ArcValue,
    pub value_span: Span,
}

#[derive(Debug, Clone)]
pub struct ArcDocument {
    pub file: String,
    pub entries: Vec<ArcEntry>,
}

pub struct ArcParser {
    file: String,
    tokens: Vec<ArcToken>,
    pos: usize,
}

impl ArcParser {
    pub fn new(file: impl Into<String>, mut tokens: Vec<ArcToken>) -> Self {
        let file = file.into();
        if tokens.last().map(|t| &t.kind) != Some(&ArcTokenKind::Eof) {
            tokens.push(ArcToken {
                kind: ArcTokenKind::Eof,
                span: Span::synthetic(file.clone()),
            });
        }
        Self {
            file,
            tokens,
            pos: 0,
        }
    }

    pub fn parse(mut self) -> Result<ArcDocument, Vec<AeroError>> {
        let mut entries = Vec::new();
        let mut errors = Vec::new();

        while !self.is_eof() {
            match self.parse_entry() {
                Ok(entry) => entries.push(entry),
                Err(e) => {
                    errors.push(e);
                    self.advance();
                }
            }
        }

        if errors.is_empty() {
            Ok(ArcDocument {
                file: self.file,
                entries,
            })
        } else {
            Err(errors)
        }
    }

    fn parse_entry(&mut self) -> Result<ArcEntry, AeroError> {
        let key_tok = self.advance();
        let key = match key_tok.kind {
            ArcTokenKind::Ident(s) => s,
            other => {
                return Err(AeroError::new(
                    "E803",
                    ErrorCategory::Build,
                    key_tok.span,
                    format!("Expected ARC setting key name, found {:?}.", other),
                    "Example: source = \"src/main.ar\"",
                ));
            }
        };

        let eq_tok = self.advance();
        if eq_tok.kind != ArcTokenKind::Eq {
            return Err(AeroError::new(
                "E804",
                ErrorCategory::Build,
                eq_tok.span,
                format!("Expected '=' after ARC key '{}'.", key),
                format!("Write: {} = \"...\"", key),
            ));
        }

        let val_tok = self.advance();
        let value_span = val_tok.span.clone();
        let value = match val_tok.kind {
            ArcTokenKind::StringLit(s) => ArcValue::Str(s),
            ArcTokenKind::BoolLit(b) => ArcValue::Bool(b),
            ArcTokenKind::LBracket => {
                let mut list = Vec::new();
                while self.peek().kind != ArcTokenKind::RBracket && !self.is_eof() {
                    let elem = self.advance();
                    match elem.kind {
                        ArcTokenKind::StringLit(s) => list.push(s),
                        other => {
                            return Err(AeroError::new(
                                "E805",
                                ErrorCategory::Build,
                                elem.span,
                                format!("Expected string element in ARC list, found {:?}.", other),
                                "List items must be quoted strings, e.g. [\"user32.lib\"].",
                            ));
                        }
                    }
                    if self.peek().kind == ArcTokenKind::Comma {
                        self.advance();
                    } else {
                        break;
                    }
                }
                let close = self.advance();
                if close.kind != ArcTokenKind::RBracket {
                    return Err(AeroError::new(
                        "E806",
                        ErrorCategory::Build,
                        close.span,
                        "Expected ']' to close ARC list.",
                        "Add a closing ']' bracket.",
                    ));
                }
                ArcValue::List(list)
            }
            other => {
                return Err(AeroError::new(
                    "E807",
                    ErrorCategory::Build,
                    val_tok.span,
                    format!("Invalid ARC value {:?} for key '{}'.", other, key),
                    "Use a quoted string, boolean (true/false), or list of strings.",
                ));
            }
        };

        Ok(ArcEntry {
            key,
            key_span: key_tok.span,
            value,
            value_span,
        })
    }

    fn peek(&self) -> &ArcToken {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn advance(&mut self) -> ArcToken {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn is_eof(&self) -> bool {
        self.peek().kind == ArcTokenKind::Eof
    }
}
