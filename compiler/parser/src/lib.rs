use aero_ast::*;
use aero_diagnostics::{AeroError, ErrorCategory, Span};
use aero_lexer::{Token, TokenKind};

pub struct Parser {
    file: String,
    tokens: Vec<Token>,
    pos: usize,
    errors: Vec<AeroError>,
}

impl Parser {
    pub fn new(file: impl Into<String>, tokens: Vec<Token>) -> Self {
        Self {
            file: file.into(),
            tokens,
            pos: 0,
            errors: Vec::new(),
        }
    }

    pub fn parse_program(mut self) -> Result<Program, Vec<AeroError>> {
        let mut items = Vec::new();

        while !self.is_eof() {
            if self.match_kind(&TokenKind::Semicolon) {
                continue;
            }
            match self.parse_item_multi() {
                Ok(mut parsed) => items.append(&mut parsed),
                Err(err) => {
                    self.errors.push(err);
                    self.synchronize();
                }
            }
        }

        if self.errors.is_empty() {
            Ok(Program {
                file: self.file,
                items,
            })
        } else {
            Err(self.errors)
        }
    }

    fn is_type_alias_ahead(&self) -> bool {
        matches!(self.tokens.get(self.pos).map(|t| &t.kind), Some(TokenKind::Ident(s)) if s == "type")
            && matches!(self.tokens.get(self.pos + 1).map(|t| &t.kind), Some(TokenKind::Ident(_)))
            && matches!(self.tokens.get(self.pos + 2).map(|t| &t.kind), Some(TokenKind::Eq))
    }

    fn parse_item_multi(&mut self) -> Result<Vec<Item>, AeroError> {
        match self.peek_kind() {
            TokenKind::Export => {
                let span = self.advance().span;
                match self.peek_kind() {
                    TokenKind::Function => Ok(vec![Item::Function(self.parse_function(true, false, false, false, false, span, None)?)]),
                    TokenKind::Kernel => {
                        self.advance();
                        Ok(vec![Item::Function(self.parse_function(true, false, true, false, false, span, None)?)])
                    }
                    TokenKind::Driver => {
                        self.advance();
                        Ok(vec![Item::Function(self.parse_function(true, false, false, true, false, span, None)?)])
                    }
                    TokenKind::Interrupt => {
                        self.advance();
                        Ok(vec![Item::Function(self.parse_function(true, false, false, false, true, span, None)?)])
                    }
                    TokenKind::Packed => {
                        self.advance();
                        Ok(vec![Item::Struct(self.parse_struct(true, true, span)?)])
                    }
                    TokenKind::Struct => Ok(vec![Item::Struct(self.parse_struct(true, false, span)?)]),
                    TokenKind::Enum => Ok(vec![Item::Enum(self.parse_enum(true, span)?)]),
                    TokenKind::Ident(s) if s == "type" && self.is_type_alias_ahead() => {
                        Ok(vec![Item::TypeAlias(self.parse_type_alias(true, span)?)])
                    }
                    _ => Err(AeroError::new(
                        "E201",
                        ErrorCategory::Parser,
                        self.peek().span.clone(),
                        "Expected 'function', 'fn', 'kernel', 'driver', 'packed', 'struct', 'enum', or 'type' after 'export'.",
                        "Example: export fn add(a: int32, b: int32) -> int32 => a + b",
                    )),
                }
            }
            TokenKind::Extern => {
                let span = self.advance().span;
                Ok(vec![Item::Function(self.parse_function(false, true, false, false, false, span, None)?)])
            }
            TokenKind::Kernel => {
                let span = self.advance().span;
                Ok(vec![Item::Function(self.parse_function(true, false, true, false, false, span, None)?)])
            }
            TokenKind::Driver => {
                let span = self.advance().span;
                Ok(vec![Item::Function(self.parse_function(true, false, false, true, false, span, None)?)])
            }
            TokenKind::Interrupt => {
                let span = self.advance().span;
                Ok(vec![Item::Function(self.parse_function(false, false, false, false, true, span, None)?)])
            }
            TokenKind::Packed => {
                let span = self.advance().span;
                Ok(vec![Item::Struct(self.parse_struct(false, true, span)?)])
            }
            TokenKind::Function => {
                let span = self.peek().span.clone();
                Ok(vec![Item::Function(self.parse_function(false, false, false, false, false, span, None)?)])
            }
            TokenKind::Impl => self.parse_impl_block(),
            TokenKind::Struct => {
                let span = self.peek().span.clone();
                Ok(vec![Item::Struct(self.parse_struct(false, false, span)?)])
            }
            TokenKind::Enum => {
                let span = self.peek().span.clone();
                Ok(vec![Item::Enum(self.parse_enum(false, span)?)])
            }
            TokenKind::Ident(s) if s == "type" && self.is_type_alias_ahead() => {
                let span = self.peek().span.clone();
                Ok(vec![Item::TypeAlias(self.parse_type_alias(false, span)?)])
            }
            TokenKind::Module => Ok(vec![Item::ModuleConnect(self.parse_module_connect()?)]),
            TokenKind::Use => self.parse_use_multi(),
            _ => Ok(vec![Item::TopLevelStmt(self.parse_stmt()?)]),
        }
    }

    fn parse_type_alias(&mut self, is_export: bool, start_span: Span) -> Result<TypeAliasDecl, AeroError> {
        let _ = self.expect_ident("Expected 'type'.")?;
        let (name, _) = self.expect_ident("Expected alias type name.")?;
        self.expect(&TokenKind::Eq, "Expected '=' in type alias.")?;
        let target = self.parse_type_expr()?;
        self.match_kind(&TokenKind::Semicolon);
        Ok(TypeAliasDecl {
            is_export,
            name,
            target,
            span: start_span,
        })
    }

    fn parse_impl_block(&mut self) -> Result<Vec<Item>, AeroError> {
        let impl_span = self.expect(&TokenKind::Impl, "Expected 'impl'.")?.span;
        let (struct_name, _) = self.expect_ident("Expected struct name after 'impl'.")?;
        let mut methods = Vec::new();
        if self.match_kind(&TokenKind::LBrace) {
            while !self.check(&TokenKind::RBrace) && !self.is_eof() {
                if self.match_kind(&TokenKind::Semicolon) {
                    continue;
                }
                let is_export = self.match_kind(&TokenKind::Export);
                let fn_span = self.peek().span.clone();
                let f = self.parse_function(is_export, false, false, false, false, fn_span, Some(struct_name.clone()))?;
                methods.push(Item::Function(f));
            }
            self.expect(&TokenKind::RBrace, "Expected '}' to close impl block.")?;
        } else {
            self.match_kind(&TokenKind::Colon);
            let hdr_line = self.prev_line();
            if self.is_eof() || self.peek().span.line <= hdr_line || self.peek().span.column <= impl_span.column {
                return Err(AeroError::new(
                    "E206",
                    ErrorCategory::Parser,
                    self.peek().span.clone(),
                    "Expected indented methods or '{ ... }' block after 'impl'.",
                    "Indent methods inside 'impl StructName:' or wrap with '{ ... }'.",
                ));
            }
            let block_col = self.peek().span.column;
            while !self.is_eof() {
                if self.match_kind(&TokenKind::Semicolon) {
                    continue;
                }
                let cur = self.peek();
                if cur.kind == TokenKind::RBrace || cur.span.column < block_col {
                    break;
                }
                let is_export = self.match_kind(&TokenKind::Export);
                let fn_span = self.peek().span.clone();
                let f = self.parse_function(is_export, false, false, false, false, fn_span, Some(struct_name.clone()))?;
                methods.push(Item::Function(f));
            }
        }
        Ok(methods)
    }

    fn parse_function(
        &mut self,
        is_export: bool,
        is_extern: bool,
        is_kernel: bool,
        is_driver: bool,
        is_interrupt: bool,
        start_span: Span,
        impl_owner: Option<String>,
    ) -> Result<FunctionDecl, AeroError> {
        self.expect(&TokenKind::Function, "Expected 'function' or 'fn' keyword.")?;
        let (first_name, _) = self.expect_ident("Expected function name.")?;
        let (owner_struct, name) = if let Some(owner) = impl_owner {
            (Some(owner.clone()), format!("{}__{}", owner, first_name))
        } else if self.match_kind(&TokenKind::Dot) {
            let (method_name, _) = self.expect_ident("Expected method name after '.'.")?;
            (Some(first_name.clone()), format!("{}__{}", first_name, method_name))
        } else {
            (None, first_name)
        };
        let type_params = self.parse_optional_type_params()?;
        self.expect(&TokenKind::LParen, "Expected '(' after function name.")?;

        let mut params = Vec::new();
        if !self.check(&TokenKind::RParen) {
            loop {
                let (pname, pspan) = self.expect_ident("Expected parameter name.")?;
                let pty = if pname == "self" && !self.check(&TokenKind::Colon) {
                    if let Some(ref owner) = owner_struct {
                        TypeExpr::Named(owner.clone())
                    } else {
                        return Err(AeroError::new(
                            "E204",
                            ErrorCategory::Parser,
                            pspan,
                            "'self' without a type annotation is only valid in struct methods.",
                            "Example: impl Player { fn heal(self, amount: int32) { ... } }",
                        ));
                    }
                } else {
                    self.expect(&TokenKind::Colon, "Expected ':' after parameter name.")?;
                    self.parse_type_expr()?
                };
                let default = if self.match_kind(&TokenKind::Eq) {
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                params.push(Param {
                    name: pname,
                    ty: pty,
                    default,
                    span: pspan,
                });
                if !self.match_kind(&TokenKind::Comma) {
                    break;
                }
                if self.check(&TokenKind::RParen) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen, "Expected ')' after parameter list.")?;

        let return_type = if self.match_kind(&TokenKind::Arrow) {
            Some(self.parse_type_expr()?)
        } else {
            None
        };

        let body = if is_extern {
            self.match_kind(&TokenKind::Semicolon);
            Vec::new()
        } else if self.match_kind(&TokenKind::FatArrow) {
            let expr = self.parse_expr()?;
            let espan = expr.span();
            self.match_kind(&TokenKind::Semicolon);
            vec![Stmt::Return {
                value: Some(expr),
                span: espan,
            }]
        } else {
            self.parse_block_for(start_span.column)?.0
        };

        Ok(FunctionDecl {
            is_export,
            is_extern,
            is_kernel,
            is_driver,
            is_interrupt,
            name,
            type_params,
            params,
            return_type,
            body,
            span: start_span,
        })
    }

    fn parse_struct(&mut self, is_export: bool, is_packed: bool, start_span: Span) -> Result<StructDecl, AeroError> {
        self.expect(&TokenKind::Struct, "Expected 'struct' keyword.")?;
        let (name, _) = self.expect_ident("Expected struct name.")?;
        let type_params = self.parse_optional_type_params()?;

        let mut fields = Vec::new();
        if self.match_kind(&TokenKind::LBrace) {
            while !self.check(&TokenKind::RBrace) && !self.is_eof() {
                if self.match_kind(&TokenKind::Comma) || self.match_kind(&TokenKind::Semicolon) {
                    continue;
                }
                let (fname, fspan) = self.expect_ident("Expected struct field name.")?;
                self.expect(&TokenKind::Colon, "Expected ':' after field name.")?;
                let fty = self.parse_type_expr()?;
                fields.push(StructField {
                    name: fname,
                    ty: fty,
                    span: fspan,
                });
                self.match_kind(&TokenKind::Comma);
                self.match_kind(&TokenKind::Semicolon);
            }
            self.expect(&TokenKind::RBrace, "Expected '}' after struct fields.")?;
        } else {
            self.match_kind(&TokenKind::Colon);
            let hdr_line = self.prev_line();
            if self.is_eof() || self.peek().span.line <= hdr_line || self.peek().span.column <= start_span.column {
                return Err(AeroError::new(
                    "E206",
                    ErrorCategory::Parser,
                    self.peek().span.clone(),
                    "Expected indented struct fields or '{ ... }' after struct name.",
                    "Example:\nstruct Player:\n    name: string\n    health: int32",
                ));
            }
            let block_col = self.peek().span.column;
            while !self.is_eof() {
                if self.match_kind(&TokenKind::Comma) || self.match_kind(&TokenKind::Semicolon) {
                    continue;
                }
                let cur = self.peek();
                if cur.kind == TokenKind::RBrace || cur.span.column < block_col {
                    break;
                }
                let (fname, fspan) = self.expect_ident("Expected struct field name.")?;
                self.expect(&TokenKind::Colon, "Expected ':' after field name.")?;
                let fty = self.parse_type_expr()?;
                fields.push(StructField {
                    name: fname,
                    ty: fty,
                    span: fspan,
                });
                self.match_kind(&TokenKind::Comma);
                self.match_kind(&TokenKind::Semicolon);
            }
        }

        Ok(StructDecl {
            is_export,
            is_packed,
            name,
            type_params,
            fields,
            span: start_span,
        })
    }

    fn parse_optional_type_params(&mut self) -> Result<Vec<String>, AeroError> {
        let mut params = Vec::new();
        if self.match_kind(&TokenKind::Lt) {
            loop {
                let (tp, _) = self.expect_ident("Expected generic type parameter name.")?;
                params.push(tp);
                if !self.match_kind(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::Gt, "Expected '>' after generic type parameters.")?;
        }
        Ok(params)
    }

    fn parse_enum(&mut self, is_export: bool, start_span: Span) -> Result<EnumDecl, AeroError> {
        self.expect(&TokenKind::Enum, "Expected 'enum' keyword.")?;
        let (name, _) = self.expect_ident("Expected enum name.")?;

        let mut variants = Vec::new();
        if self.match_kind(&TokenKind::LBrace) {
            while !self.check(&TokenKind::RBrace) && !self.is_eof() {
                let (vname, _) = self.expect_ident("Expected enum variant name.")?;
                variants.push(vname);
                if !self.match_kind(&TokenKind::Comma) {
                    self.match_kind(&TokenKind::Semicolon);
                }
            }
            self.expect(&TokenKind::RBrace, "Expected '}' after enum variants.")?;
        } else {
            self.match_kind(&TokenKind::Colon);
            let hdr_line = self.prev_line();
            if self.is_eof() || self.peek().span.line <= hdr_line || self.peek().span.column <= start_span.column {
                return Err(AeroError::new(
                    "E206",
                    ErrorCategory::Parser,
                    self.peek().span.clone(),
                    "Expected indented enum variants or '{ ... }' after enum name.",
                    "Example:\nenum Status:\n    Active\n    Idle",
                ));
            }
            let block_col = self.peek().span.column;
            while !self.is_eof() {
                if self.match_kind(&TokenKind::Comma) || self.match_kind(&TokenKind::Semicolon) {
                    continue;
                }
                let cur = self.peek();
                if cur.kind == TokenKind::RBrace || cur.span.column < block_col {
                    break;
                }
                let (vname, _) = self.expect_ident("Expected enum variant name.")?;
                variants.push(vname);
                self.match_kind(&TokenKind::Comma);
                self.match_kind(&TokenKind::Semicolon);
            }
        }

        Ok(EnumDecl {
            is_export,
            name,
            variants,
            span: start_span,
        })
    }

    fn parse_module_connect(&mut self) -> Result<ModuleConnectDecl, AeroError> {
        let span = self.expect(&TokenKind::Module, "Expected 'module'.")?.span;
        let (alias, _) = self.expect_ident("Expected module alias name.")?;
        self.expect(&TokenKind::Eq, "Expected '=' after module alias.")?;
        let (kw, kw_span) = self.expect_ident("Expected 'connect' after '='.")?;
        if kw != "connect" {
            return Err(AeroError::new(
                "E202",
                ErrorCategory::Parser,
                kw_span,
                format!("Expected 'connect' after '=', found '{}'.", kw),
                "Example: module calculator = connect(\"modules/calculator.ar\")",
            ));
        }
        self.expect(&TokenKind::LParen, "Expected '(' after 'connect'.")?;
        let path = match self.advance().kind {
            TokenKind::StringLit(s) => s,
            _ => {
                return Err(AeroError::new(
                    "E202",
                    ErrorCategory::Parser,
                    self.peek().span.clone(),
                    "Expected module file path string inside connect(...).",
                    "Example: module calculator = connect(\"modules/calculator.ar\")",
                ));
            }
        };
        self.expect(&TokenKind::RParen, "Expected ')' after module path.")?;
        self.match_kind(&TokenKind::Semicolon);

        Ok(ModuleConnectDecl { alias, path, span })
    }

    fn parse_use_multi(&mut self) -> Result<Vec<Item>, AeroError> {
        let span = self.expect(&TokenKind::Use, "Expected 'use'.")?.span;
        let mut uses = Vec::new();
        loop {
            let (namespace, nspan) = self.expect_ident("Expected standard library namespace name.")?;
            uses.push(Item::Use(UseDecl {
                namespace,
                span: if uses.is_empty() { span.clone() } else { nspan },
            }));
            if !self.match_kind(&TokenKind::Comma) {
                break;
            }
        }
        self.match_kind(&TokenKind::Semicolon);
        Ok(uses)
    }

    fn prev_line(&self) -> usize {
        if self.pos > 0 {
            self.tokens[self.pos - 1].span.line
        } else {
            0
        }
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, AeroError> {
        self.expect(&TokenKind::LBrace, "Expected '{' to start block.")?;
        let mut stmts = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            if self.match_kind(&TokenKind::Semicolon) {
                continue;
            }
            stmts.push(self.parse_stmt()?);
        }
        self.expect(&TokenKind::RBrace, "Expected '}' to close block.")?;
        Ok(stmts)
    }

    /// Parses either a `{ ... }` block, a single-line `: stmt`, or an indented brace-free block (with optional `:`).
    /// Returns `(statements, was_braced)`.
    fn parse_block_for(&mut self, header_col: usize) -> Result<(Vec<Stmt>, bool), AeroError> {
        if self.check(&TokenKind::LBrace) {
            return Ok((self.parse_block()?, true));
        }

        let has_colon = self.match_kind(&TokenKind::Colon);
        let hdr_end_line = self.prev_line();

        // Single-line body right after ':' (e.g. `if x > 5: print("ok")`)
        if has_colon && !self.is_eof() && self.peek().span.line == hdr_end_line && !self.check(&TokenKind::RBrace) {
            let stmt = self.parse_stmt()?;
            return Ok((vec![stmt], false));
        }

        // Indented multi-statement block on subsequent lines (with or without ':')
        if !self.is_eof()
            && self.peek().span.line > hdr_end_line
            && self.peek().span.column > header_col
            && !self.check(&TokenKind::RBrace)
        {
            let block_col = self.peek().span.column;
            let mut stmts = Vec::new();
            while !self.is_eof() {
                if self.match_kind(&TokenKind::Semicolon) {
                    continue;
                }
                let cur = self.peek();
                if cur.kind == TokenKind::RBrace || cur.span.column < block_col {
                    break;
                }
                stmts.push(self.parse_stmt()?);
            }
            return Ok((stmts, false));
        }

        Err(AeroError::new(
            "E206",
            ErrorCategory::Parser,
            self.peek().span.clone(),
            format!("Expected an indented block (with optional ':') or '{{ ... }}'. Found {:?}.", self.peek_kind()),
            "Indent the next line after ':' (or wrap statements in '{ ... }').",
        ))
    }

    fn is_repeat_stmt_ahead(&self) -> bool {
        if !matches!(self.tokens.get(self.pos).map(|t| &t.kind), Some(TokenKind::Ident(s)) if s == "repeat") {
            return false;
        }
        !matches!(
            self.tokens.get(self.pos + 1).map(|t| &t.kind),
            Some(TokenKind::Eq)
                | Some(TokenKind::PlusEq)
                | Some(TokenKind::MinusEq)
                | Some(TokenKind::Dot)
                | Some(TokenKind::LBracket)
                | Some(TokenKind::Comma)
                | Some(TokenKind::RParen)
                | Some(TokenKind::RBrace)
                | Some(TokenKind::Semicolon)
                | Some(TokenKind::Eof)
                | None
        )
    }

    fn parse_stmt(&mut self) -> Result<Stmt, AeroError> {
        match self.peek_kind() {
            TokenKind::Set => self.parse_set_decl(false),
            TokenKind::Const => self.parse_set_decl(true),
            TokenKind::If => self.parse_if(),
            TokenKind::Guard => self.parse_guard(),
            TokenKind::Defer => self.parse_defer(),
            TokenKind::Loop => self.parse_loop(),
            TokenKind::While => self.parse_while(),
            TokenKind::Until => self.parse_until(),
            TokenKind::For => self.parse_for(),
            TokenKind::Match => self.parse_match(),
            TokenKind::Return => self.parse_return(),
            TokenKind::Break => {
                let sp = self.advance().span;
                self.match_kind(&TokenKind::Semicolon);
                Ok(Stmt::Break(sp))
            }
            TokenKind::Continue => {
                let sp = self.advance().span;
                self.match_kind(&TokenKind::Semicolon);
                Ok(Stmt::Continue(sp))
            }
            TokenKind::Unsafe => {
                let sp = self.advance().span;
                let (body, _) = self.parse_block_for(sp.column)?;
                Ok(Stmt::UnsafeBlock { body, span: sp })
            }
            TokenKind::Asm => {
                let sp = self.advance().span;
                self.expect(&TokenKind::LParen, "Expected '(' after 'asm'.")?;
                let template = match self.advance().kind {
                    TokenKind::StringLit(s) => s,
                    _ => {
                        return Err(AeroError::new(
                            "E204",
                            ErrorCategory::Parser,
                            sp,
                            "Expected assembly instruction string inside asm(\"...\").",
                            "Example: asm(\"cli\") or asm(\"hlt\")",
                        ));
                    }
                };
                self.expect(&TokenKind::RParen, "Expected ')' after asm string.")?;
                self.match_kind(&TokenKind::Semicolon);
                Ok(Stmt::InlineAsm { template, span: sp })
            }
            TokenKind::Ident(s) if s == "add" && self.is_add_file_ahead() => self.parse_add_file(),
            TokenKind::Ident(s) if s == "repeat" && self.is_repeat_stmt_ahead() => self.parse_repeat(),
            _ => {
                let expr = self.parse_expr()?;
                let span = expr.span();

                // Check for UI block syntax: ui.window("Title"): ... / ui.window("Title") { ... }
                let has_ui_block_start = self.check(&TokenKind::LBrace)
                    || self.check(&TokenKind::Colon)
                    || (!self.is_eof()
                        && self.peek().span.line > self.prev_line()
                        && self.peek().span.column > span.column);
                if has_ui_block_start {
                    let is_ui_block_call = match &expr {
                        Expr::Call { callee, args, .. } if args.len() == 1 => match callee.as_ref() {
                            Expr::FieldAccess { object, field, .. } => {
                                matches!(object.as_ref(), Expr::Ident(obj, _) if obj == "ui" && (field == "window" || field == "button"))
                            }
                            _ => false,
                        },
                        _ => false,
                    };
                    if is_ui_block_call {
                        if let Expr::Call {
                            callee,
                            type_args: _,
                            mut args,
                            span: cspan,
                        } = expr
                        {
                            if let Expr::FieldAccess { field, .. } = *callee {
                                let (body, _) = self.parse_block_for(cspan.column)?;
                                if field == "window" {
                                    return Ok(Stmt::UiWindow {
                                        title: args.remove(0),
                                        body,
                                        span: cspan,
                                    });
                                } else {
                                    return Ok(Stmt::UiButton {
                                        label: args.remove(0),
                                        on_click: body,
                                        span: cspan,
                                    });
                                }
                            }
                            unreachable!();
                        }
                    } else if self.check(&TokenKind::LBrace) && matches!(expr, Expr::Call { .. }) {
                        return Err(AeroError::new(
                            "E203",
                            ErrorCategory::Parser,
                            self.peek().span.clone(),
                            "Unexpected '{' after function call.",
                            "Trailing blocks are supported for ui.window(\"...\") and ui.button(\"...\").",
                        ));
                    }
                }

                // Increment / Decrement statements: x++ / x-- (same line only)
                if self.peek().span.line == self.prev_line() && self.match_kind(&TokenKind::PlusPlus) {
                    self.match_kind(&TokenKind::Semicolon);
                    return Ok(Stmt::Assign {
                        target: expr,
                        op: AssignOp::AddAssign,
                        value: Expr::IntLit(1, span.clone()),
                        span,
                    });
                }
                if self.peek().span.line == self.prev_line() && self.match_kind(&TokenKind::MinusMinus) {
                    self.match_kind(&TokenKind::Semicolon);
                    return Ok(Stmt::Assign {
                        target: expr,
                        op: AssignOp::SubAssign,
                        value: Expr::IntLit(1, span.clone()),
                        span,
                    });
                }

                // Check for assignment operators
                let assign_op = match self.peek_kind() {
                    TokenKind::Eq => Some(AssignOp::Assign),
                    TokenKind::PlusEq => Some(AssignOp::AddAssign),
                    TokenKind::MinusEq => Some(AssignOp::SubAssign),
                    TokenKind::StarEq => Some(AssignOp::MulAssign),
                    TokenKind::SlashEq => Some(AssignOp::DivAssign),
                    TokenKind::PercentEq => Some(AssignOp::ModAssign),
                    TokenKind::AmpEq => Some(AssignOp::BitAndAssign),
                    TokenKind::PipeEq => Some(AssignOp::BitOrAssign),
                    TokenKind::CaretEq => Some(AssignOp::BitXorAssign),
                    TokenKind::ShlEq => Some(AssignOp::ShlAssign),
                    TokenKind::ShrEq => Some(AssignOp::ShrAssign),
                    _ => None,
                };

                if let Some(op) = assign_op {
                    self.advance();
                    let value = self.parse_expr()?;
                    self.match_kind(&TokenKind::Semicolon);
                    return Ok(Stmt::Assign {
                        target: expr,
                        op,
                        value,
                        span,
                    });
                }

                self.match_kind(&TokenKind::Semicolon);
                Ok(Stmt::ExprStmt(expr, span))
            }
        }
    }

    fn parse_set_decl(&mut self, is_const: bool) -> Result<Stmt, AeroError> {
        let span = if is_const {
            self.expect(&TokenKind::Const, "Expected 'const'.")?.span
        } else {
            self.expect(&TokenKind::Set, "Expected 'set'.")?.span
        };
        let (name, _) = self.expect_ident("Expected variable name.")?;
        let ty = if self.match_kind(&TokenKind::Colon) {
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "Expected '=' in variable declaration.")?;
        let value = self.parse_expr()?;
        self.match_kind(&TokenKind::Semicolon);
        Ok(Stmt::SetDecl {
            name,
            is_const,
            ty,
            value,
            span,
        })
    }

    fn parse_if(&mut self) -> Result<Stmt, AeroError> {
        let span = self.expect(&TokenKind::If, "Expected 'if'.")?.span;
        let cond = self.parse_expr()?;
        let (then_body, mut prev_braced) = self.parse_block_for(span.column)?;
        let mut else_ifs = Vec::new();
        let mut else_body = None;

        loop {
            let can_attach = prev_braced
                || self.peek().span.column >= span.column
                || self.peek().span.line == self.prev_line();
            if !can_attach {
                break;
            }
            if self.check(&TokenKind::Elif) {
                let ec = self.advance().span.column;
                let c = self.parse_expr()?;
                let (b, br) = self.parse_block_for(ec)?;
                prev_braced = br;
                else_ifs.push((c, b));
            } else if self.check(&TokenKind::Else) {
                let ec = self.advance().span.column;
                if self.match_kind(&TokenKind::If) {
                    let c = self.parse_expr()?;
                    let (b, br) = self.parse_block_for(ec)?;
                    prev_braced = br;
                    else_ifs.push((c, b));
                } else {
                    let (b, _) = self.parse_block_for(ec)?;
                    else_body = Some(b);
                    break;
                }
            } else {
                break;
            }
        }

        Ok(Stmt::If {
            cond,
            then_body,
            else_ifs,
            else_body,
            span,
        })
    }

    fn parse_guard(&mut self) -> Result<Stmt, AeroError> {
        let span = self.expect(&TokenKind::Guard, "Expected 'guard'.")?.span;
        let cond = self.parse_expr()?;
        self.expect(&TokenKind::Else, "Expected 'else' after guard condition.")?;
        let (else_body, _) = self.parse_block_for(span.column)?;
        Ok(Stmt::If {
            cond: Expr::Unary {
                op: UnaryOp::Not,
                expr: Box::new(cond),
                span: span.clone(),
            },
            then_body: else_body,
            else_ifs: Vec::new(),
            else_body: None,
            span,
        })
    }

    fn parse_defer(&mut self) -> Result<Stmt, AeroError> {
        let span = self.expect(&TokenKind::Defer, "Expected 'defer'.")?.span;
        let body = if self.check(&TokenKind::LBrace)
            || self.check(&TokenKind::Colon)
            || (!self.is_eof() && self.peek().span.line > span.line && self.peek().span.column > span.column)
        {
            self.parse_block_for(span.column)?.0
        } else {
            vec![self.parse_stmt()?]
        };
        Ok(Stmt::Defer { body, span })
    }

    fn parse_repeat(&mut self) -> Result<Stmt, AeroError> {
        let (_, span) = self.expect_ident("Expected 'repeat'.")?;
        let count = self.parse_expr()?;
        let var_name = if self.match_kind(&TokenKind::As) {
            let (name, _) = self.expect_ident("Expected loop variable name after 'as'.")?;
            Some(name)
        } else {
            None
        };
        let (body, _) = self.parse_block_for(span.column)?;
        Ok(Stmt::Loop {
            count,
            var_name,
            body,
            span,
        })
    }

    fn parse_until(&mut self) -> Result<Stmt, AeroError> {
        let span = self.expect(&TokenKind::Until, "Expected 'until'.")?.span;
        let cond = self.parse_expr()?;
        let (body, _) = self.parse_block_for(span.column)?;
        Ok(Stmt::While {
            cond: Expr::Unary {
                op: UnaryOp::Not,
                expr: Box::new(cond),
                span: span.clone(),
            },
            body,
            span,
        })
    }

    fn parse_loop(&mut self) -> Result<Stmt, AeroError> {
        let span = self.expect(&TokenKind::Loop, "Expected 'loop'.")?.span;
        // Infinite loop shorthand: `loop:` / `loop { ... }` / indented `loop`
        if self.check(&TokenKind::LBrace)
            || self.check(&TokenKind::Colon)
            || (!self.is_eof() && self.peek().span.line > span.line && self.peek().span.column > span.column)
        {
            let (body, _) = self.parse_block_for(span.column)?;
            return Ok(Stmt::While {
                cond: Expr::BoolLit(true, span.clone()),
                body,
                span,
            });
        }
        self.expect(&TokenKind::LParen, "Expected '(', ':', or '{' after 'loop'.")?;
        let count = self.parse_expr()?;
        self.expect(&TokenKind::RParen, "Expected ')' after loop count.")?;
        let var_name = if self.match_kind(&TokenKind::As) {
            let (name, _) = self.expect_ident("Expected loop variable name after 'as'.")?;
            Some(name)
        } else {
            None
        };
        let (body, _) = self.parse_block_for(span.column)?;
        Ok(Stmt::Loop {
            count,
            var_name,
            body,
            span,
        })
    }

    fn parse_while(&mut self) -> Result<Stmt, AeroError> {
        let span = self.expect(&TokenKind::While, "Expected 'while'.")?.span;
        let cond = self.parse_expr()?;
        let (body, _) = self.parse_block_for(span.column)?;
        Ok(Stmt::While { cond, body, span })
    }

    fn parse_for(&mut self) -> Result<Stmt, AeroError> {
        let span = self.expect(&TokenKind::For, "Expected 'for'.")?.span;
        let (var_name, _) = self.expect_ident("Expected loop variable name after 'for'.")?;
        self.expect(&TokenKind::In, "Expected 'in' after loop variable.")?;
        let first = self.parse_expr()?;
        let is_inclusive = self.match_kind(&TokenKind::DotDotEq);
        if is_inclusive || self.match_kind(&TokenKind::DotDot) {
            let end = self.parse_expr()?;
            let step = if matches!(self.peek_kind(), TokenKind::Ident(s) if s == "step") {
                self.advance();
                Some(self.parse_expr()?)
            } else {
                None
            };
            let (body, _) = self.parse_block_for(span.column)?;
            Ok(Stmt::ForRange {
                var_name,
                start: first,
                end,
                inclusive: is_inclusive,
                step,
                body,
                span,
            })
        } else {
            let (body, _) = self.parse_block_for(span.column)?;
            Ok(Stmt::ForEach {
                var_name,
                iterable: first,
                body,
                span,
            })
        }
    }

    fn parse_single_match_pattern(&mut self, arm_span: &Span) -> Result<MatchPattern, AeroError> {
        let parse_signed_int = |this: &mut Self| -> Result<i64, AeroError> {
            if this.match_kind(&TokenKind::Minus) {
                if let TokenKind::IntLit(v) = this.advance().kind {
                    Ok(-v)
                } else {
                    Err(AeroError::new(
                        "E204",
                        ErrorCategory::Parser,
                        arm_span.clone(),
                        "Expected integer after '-' in match pattern.",
                        "Provide a negative integer literal pattern.",
                    ))
                }
            } else if let TokenKind::IntLit(v) = this.peek_kind().clone() {
                this.advance();
                Ok(v)
            } else {
                Err(AeroError::new(
                    "E204",
                    ErrorCategory::Parser,
                    arm_span.clone(),
                    "Expected integer in range match pattern.",
                    "Example: 1..=5 => print(\"low\")",
                ))
            }
        };

        match self.peek_kind().clone() {
            TokenKind::Ident(s) if s == "_" => {
                self.advance();
                Ok(MatchPattern::Wildcard)
            }
            TokenKind::IntLit(_) | TokenKind::Minus => {
                let start = parse_signed_int(self)?;
                if self.match_kind(&TokenKind::DotDotEq) {
                    let end = parse_signed_int(self)?;
                    Ok(MatchPattern::Range(start, end, true))
                } else if self.match_kind(&TokenKind::DotDot) {
                    let end = parse_signed_int(self)?;
                    Ok(MatchPattern::Range(start, end, false))
                } else {
                    Ok(MatchPattern::Int(start))
                }
            }
            TokenKind::True => {
                self.advance();
                Ok(MatchPattern::Bool(true))
            }
            TokenKind::False => {
                self.advance();
                Ok(MatchPattern::Bool(false))
            }
            TokenKind::StringLit(s) => {
                self.advance();
                Ok(MatchPattern::String(s))
            }
            TokenKind::Ident(en) => {
                self.advance();
                self.expect(&TokenKind::Dot, "Expected '.' in enum match pattern.")?;
                let (var, _) = self.expect_ident("Expected enum variant name.")?;
                Ok(MatchPattern::EnumVariant(en, var))
            }
            other => Err(AeroError::new(
                "E204",
                ErrorCategory::Parser,
                arm_span.clone(),
                format!("Invalid match pattern {:?}.", other),
                "Use an integer, range (1..=5), bool, string, Enum.Variant, or '_' wildcard.",
            )),
        }
    }

    fn parse_match(&mut self) -> Result<Stmt, AeroError> {
        let span = self.expect(&TokenKind::Match, "Expected 'match'.")?.span;
        let expr = self.parse_expr()?;
        let mut arms = Vec::new();
        let braced = self.match_kind(&TokenKind::LBrace);
        let block_col = if braced {
            0
        } else {
            self.match_kind(&TokenKind::Colon);
            let hdr_line = self.prev_line();
            if self.is_eof() || self.peek().span.line <= hdr_line || self.peek().span.column <= span.column {
                return Err(AeroError::new(
                    "E206",
                    ErrorCategory::Parser,
                    self.peek().span.clone(),
                    "Expected indented match arms or '{ ... }' after match expression.",
                    "Example:\nmatch x:\n    1 => print(\"one\")\n    _ => print(\"other\")",
                ));
            }
            self.peek().span.column
        };

        while !self.is_eof() {
            if braced && self.check(&TokenKind::RBrace) {
                break;
            }
            if self.match_kind(&TokenKind::Comma) || self.match_kind(&TokenKind::Semicolon) {
                continue;
            }
            if !braced && (self.check(&TokenKind::RBrace) || self.peek().span.column < block_col) {
                break;
            }
            let arm_span = self.peek().span.clone();
            let first = self.parse_single_match_pattern(&arm_span)?;
            let pattern = if self.check(&TokenKind::Pipe) {
                let mut pats = vec![first];
                while self.match_kind(&TokenKind::Pipe) {
                    pats.push(self.parse_single_match_pattern(&arm_span)?);
                }
                MatchPattern::Or(pats)
            } else {
                first
            };
            self.expect(&TokenKind::FatArrow, "Expected '=>' after match pattern.")?;
            let arrow_line = self.prev_line();
            let body = if self.check(&TokenKind::LBrace)
                || (!self.is_eof() && self.peek().span.line > arrow_line && self.peek().span.column > arm_span.column)
            {
                self.parse_block_for(arm_span.column)?.0
            } else {
                vec![self.parse_stmt()?]
            };
            self.match_kind(&TokenKind::Comma);
            arms.push(MatchArm {
                pattern,
                body,
                span: arm_span,
            });
        }
        if braced {
            self.expect(&TokenKind::RBrace, "Expected '}' to close match block.")?;
        }
        Ok(Stmt::Match { expr, arms, span })
    }

    fn parse_return(&mut self) -> Result<Stmt, AeroError> {
        let span = self.expect(&TokenKind::Return, "Expected 'return'.")?.span;
        let value = if self.check(&TokenKind::RBrace)
            || self.check(&TokenKind::Semicolon)
            || self.is_eof()
        {
            None
        } else {
            // Check if return value starts on the same line
            if self.peek().span.line == span.line {
                Some(self.parse_expr()?)
            } else {
                None
            }
        };
        self.match_kind(&TokenKind::Semicolon);
        Ok(Stmt::Return { value, span })
    }

    fn is_add_file_ahead(&self) -> bool {
        matches!(self.tokens.get(self.pos).map(|t| &t.kind), Some(TokenKind::Ident(s)) if s == "add")
            && matches!(self.tokens.get(self.pos + 1).map(|t| &t.kind), Some(TokenKind::Ident(s)) if s == "file")
            && matches!(self.tokens.get(self.pos + 2).map(|t| &t.kind), Some(TokenKind::Ident(s)) if s == "to")
    }

    fn parse_add_file(&mut self) -> Result<Stmt, AeroError> {
        let (_, span) = self.expect_ident("Expected 'add'.")?;
        let _ = self.expect_ident("Expected 'file' after 'add'.")?;
        let _ = self.expect_ident("Expected 'to' after 'add file'.")?;
        self.expect(&TokenKind::Colon, "Expected ':' after 'add file to'.")?;
        self.expect(&TokenKind::LParen, "Expected '(' after 'add file to:'.")?;
        let path = self.parse_expr()?;
        self.expect(&TokenKind::RParen, "Expected ')' after file path.")?;
        self.match_kind(&TokenKind::Semicolon);
        Ok(Stmt::AddFile { path, span })
    }

    fn parse_type_expr(&mut self) -> Result<TypeExpr, AeroError> {
        let mut base = if self.match_kind(&TokenKind::Star) {
            TypeExpr::Pointer(Box::new(self.parse_type_expr()?))
        } else if self.match_kind(&TokenKind::Amp) {
            TypeExpr::Reference(Box::new(self.parse_type_expr()?))
        } else if self.match_kind(&TokenKind::Function) {
            self.expect(&TokenKind::LParen, "Expected '(' in function type.")?;
            let mut params = Vec::new();
            if !self.check(&TokenKind::RParen) {
                loop {
                    params.push(self.parse_type_expr()?);
                    if !self.match_kind(&TokenKind::Comma) {
                        break;
                    }
                }
            }
            self.expect(&TokenKind::RParen, "Expected ')' in function type.")?;
            let ret = if self.match_kind(&TokenKind::Arrow) {
                self.parse_type_expr()?
            } else {
                TypeExpr::Named("void".to_string())
            };
            TypeExpr::Function {
                params,
                ret: Box::new(ret),
            }
        } else {
            let (name, _) = self.expect_ident("Expected type name.")?;
            if self.match_kind(&TokenKind::Lt) {
                let mut args = Vec::new();
                loop {
                    args.push(self.parse_type_expr()?);
                    if !self.match_kind(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect_gt("Expected '>' after generic type arguments.")?;
                TypeExpr::Generic(name, args)
            } else {
                TypeExpr::Named(name)
            }
        };

        loop {
            if self.match_kind(&TokenKind::LBracket) {
                self.expect(&TokenKind::RBracket, "Expected ']' in array type.")?;
                base = TypeExpr::Array(Box::new(base));
            } else if self.match_kind(&TokenKind::Question) {
                base = TypeExpr::Optional(Box::new(base));
            } else {
                break;
            }
        }
        Ok(base)
    }

    // Pratt Expression Parser
    fn parse_expr(&mut self) -> Result<Expr, AeroError> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Result<Expr, AeroError> {
        let cond = self.parse_null_coalesce()?;
        if self.match_kind(&TokenKind::Question) {
            let then_expr = self.parse_expr()?;
            self.expect(&TokenKind::Colon, "Expected ':' in ternary expression (cond ? a : b).")?;
            let else_expr = self.parse_expr()?;
            let span = cond.span();
            Ok(Expr::Ternary {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
                span,
            })
        } else {
            Ok(cond)
        }
    }

    fn parse_pipe(&mut self) -> Result<Expr, AeroError> {
        let mut left = self.parse_comparison()?;
        while self.match_kind(&TokenKind::PipeGt) {
            let rhs = self.parse_comparison()?;
            let span = left.span();
            left = match rhs {
                Expr::Call { callee, type_args, mut args, .. } => {
                    args.insert(0, left);
                    Expr::Call { callee, type_args, args, span }
                }
                other => Expr::Call {
                    callee: Box::new(other),
                    type_args: Vec::new(),
                    args: vec![left],
                    span,
                },
            };
        }
        Ok(left)
    }

    fn parse_null_coalesce(&mut self) -> Result<Expr, AeroError> {
        let mut left = self.parse_or()?;
        while self.match_kind(&TokenKind::QuestionQuestion) {
            let right = self.parse_or()?;
            let span = left.span();
            left = Expr::NullCoalesce {
                expr: Box::new(left),
                fallback: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_or(&mut self) -> Result<Expr, AeroError> {
        let mut left = self.parse_and()?;
        while self.match_kind(&TokenKind::OrOr) {
            let right = self.parse_and()?;
            let span = left.span();
            left = Expr::Binary {
                op: BinaryOp::Or,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, AeroError> {
        let mut left = self.parse_bitor()?;
        while self.match_kind(&TokenKind::AndAnd) {
            let right = self.parse_bitor()?;
            let span = left.span();
            left = Expr::Binary {
                op: BinaryOp::And,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_bitor(&mut self) -> Result<Expr, AeroError> {
        let mut left = self.parse_bitxor()?;
        while self.match_kind(&TokenKind::Pipe) {
            let right = self.parse_bitxor()?;
            let span = left.span();
            left = Expr::Binary {
                op: BinaryOp::BitOr,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_bitxor(&mut self) -> Result<Expr, AeroError> {
        let mut left = self.parse_bitand()?;
        while self.match_kind(&TokenKind::Caret) {
            let right = self.parse_bitand()?;
            let span = left.span();
            left = Expr::Binary {
                op: BinaryOp::BitXor,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_bitand(&mut self) -> Result<Expr, AeroError> {
        let mut left = self.parse_equality()?;
        while self.match_kind(&TokenKind::Amp) {
            let right = self.parse_equality()?;
            let span = left.span();
            left = Expr::Binary {
                op: BinaryOp::BitAnd,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, AeroError> {
        if self.check(&TokenKind::Is) {
            return self.parse_is_query();
        }
        let mut left = self.parse_pipe()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::EqEq => BinaryOp::Eq,
                TokenKind::BangEq => BinaryOp::Neq,
                _ => break,
            };
            self.advance();
            let right = self.parse_pipe()?;
            let span = left.span();
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_is_query(&mut self) -> Result<Expr, AeroError> {
        let span = self.expect(&TokenKind::Is, "Expected 'is'.")?.span;
        // Parse subject (may be a comparison like `10 > 5`, arithmetic like `2 * 2`, or parenthesized `(task)`)
        let mut subject = self.parse_comparison()?;
        while matches!(self.peek_kind(), TokenKind::EqEq | TokenKind::BangEq) {
            let op = if matches!(self.peek_kind(), TokenKind::EqEq) {
                BinaryOp::Eq
            } else {
                BinaryOp::Neq
            };
            self.advance();
            let right = self.parse_comparison()?;
            let sp = subject.span();
            subject = Expr::Binary {
                op,
                left: Box::new(subject),
                right: Box::new(right),
                span: sp,
            };
        }

        let same_line = self.peek().span.line == span.line;
        if same_line {
            // Form 1: `is 2 * 2 = 4`
            if self.match_kind(&TokenKind::Eq) {
                let rhs = self.parse_comparison()?;
                return Ok(Expr::IsQuery {
                    kind: IsQueryKind::Equal(Box::new(subject), Box::new(rhs)),
                    negated: false,
                    span,
                });
            }

            // Optional `not` before `=` or predicate: `is (task) not alive`, `is 2*2 not = 5`
            let negated = self.match_kind(&TokenKind::Bang);
            if negated && self.match_kind(&TokenKind::Eq) {
                let rhs = self.parse_comparison()?;
                return Ok(Expr::IsQuery {
                    kind: IsQueryKind::Equal(Box::new(subject), Box::new(rhs)),
                    negated: true,
                    span,
                });
            }

            // Form 2: `is (task) alive`, `is (x) null`, `is (x) even`, `is (flag) true`
            let pred_name = match self.peek_kind().clone() {
                TokenKind::Ident(p) => {
                    self.advance();
                    Some(p)
                }
                TokenKind::Null => {
                    self.advance();
                    Some("null".to_string())
                }
                TokenKind::True => {
                    self.advance();
                    Some("true".to_string())
                }
                TokenKind::False => {
                    self.advance();
                    Some("false".to_string())
                }
                _ => None,
            };

            if let Some(predicate) = pred_name {
                return Ok(Expr::IsQuery {
                    kind: IsQueryKind::Predicate {
                        subject: Box::new(subject),
                        predicate,
                    },
                    negated,
                    span,
                });
            }

            if negated {
                return Err(AeroError::new(
                    "E204",
                    ErrorCategory::Parser,
                    self.peek().span.clone(),
                    "Expected a predicate (e.g. alive, empty, null, even) or '=' after 'not' in 'is' query.",
                    "Example: is (task) not alive  or  is 2 * 2 not = 5",
                ));
            }
        }

        // Form 3: `is 10 > 5`, `is a == b`, `is ready`
        Ok(Expr::IsQuery {
            kind: IsQueryKind::Truth(Box::new(subject)),
            negated: false,
            span,
        })
    }

    fn parse_comparison(&mut self) -> Result<Expr, AeroError> {
        let mut left = self.parse_shift()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Lt => BinaryOp::Lt,
                TokenKind::LtEq => BinaryOp::LtEq,
                TokenKind::Gt => BinaryOp::Gt,
                TokenKind::GtEq => BinaryOp::GtEq,
                _ => break,
            };
            self.advance();
            let right = self.parse_shift()?;
            let span = left.span();
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_shift(&mut self) -> Result<Expr, AeroError> {
        let mut left = self.parse_term()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Shl => BinaryOp::Shl,
                TokenKind::Shr => BinaryOp::Shr,
                _ => break,
            };
            self.advance();
            let right = self.parse_term()?;
            let span = left.span();
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_term(&mut self) -> Result<Expr, AeroError> {
        let mut left = self.parse_factor()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_factor()?;
            let span = left.span();
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_factor(&mut self) -> Result<Expr, AeroError> {
        let mut left = self.parse_power()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                TokenKind::Percent => BinaryOp::Mod,
                _ => break,
            };
            self.advance();
            let right = self.parse_power()?;
            let span = left.span();
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
        Ok(left)
    }

    fn parse_power(&mut self) -> Result<Expr, AeroError> {
        let left = self.parse_cast()?;
        if self.match_kind(&TokenKind::StarStar) {
            // Right-associative: 2 ** 3 ** 2 == 2 ** 9 == 512
            let right = self.parse_power()?;
            let span = left.span();
            Ok(Expr::Binary {
                op: BinaryOp::Pow,
                left: Box::new(left),
                right: Box::new(right),
                span,
            })
        } else {
            Ok(left)
        }
    }

    fn parse_cast(&mut self) -> Result<Expr, AeroError> {
        let mut expr = self.parse_unary()?;
        while self.match_kind(&TokenKind::As) {
            let target = self.parse_type_expr()?;
            let span = expr.span();
            expr = Expr::Cast {
                expr: Box::new(expr),
                target,
                span,
            };
        }
        Ok(expr)
    }

    fn parse_unary(&mut self) -> Result<Expr, AeroError> {
        let sp = self.peek().span.clone();
        match self.peek_kind() {
            TokenKind::Minus => {
                self.advance();
                let e = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(e),
                    span: sp,
                })
            }
            TokenKind::Bang => {
                self.advance();
                let e = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(e),
                    span: sp,
                })
            }
            TokenKind::Tilde => {
                self.advance();
                let e = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::BitNot,
                    expr: Box::new(e),
                    span: sp,
                })
            }
            TokenKind::Amp => {
                self.advance();
                let e = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::AddrOf,
                    expr: Box::new(e),
                    span: sp,
                })
            }
            TokenKind::Star => {
                self.advance();
                let e = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Deref,
                    expr: Box::new(e),
                    span: sp,
                })
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, AeroError> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.check(&TokenKind::Lt) && self.is_generic_call_ahead() {
                let type_args = self.parse_generic_type_args()?;
                self.expect(&TokenKind::LParen, "Expected '(' after generic type arguments.")?;
                let mut args = Vec::new();
                if !self.check(&TokenKind::RParen) {
                    loop {
                        args.push(self.parse_expr()?);
                        if !self.match_kind(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RParen) {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RParen, "Expected ')' after call arguments.")?;
                let span = expr.span();
                expr = Expr::Call {
                    callee: Box::new(expr),
                    type_args,
                    args,
                    span,
                };
            } else if self.peek().span.line == self.prev_line() && self.match_kind(&TokenKind::LParen) {
                let mut args = Vec::new();
                if !self.check(&TokenKind::RParen) {
                    loop {
                        args.push(self.parse_expr()?);
                        if !self.match_kind(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RParen) {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RParen, "Expected ')' after call arguments.")?;
                let span = expr.span();
                expr = Expr::Call {
                    callee: Box::new(expr),
                    type_args: Vec::new(),
                    args,
                    span,
                };
            } else if self.match_kind(&TokenKind::Dot) {
                let (field, _) = self.expect_field_name()?;
                let span = expr.span();
                expr = Expr::FieldAccess {
                    object: Box::new(expr),
                    field,
                    span,
                };
            } else if self.peek().span.line == self.prev_line() && self.match_kind(&TokenKind::LBracket) {
                let index = self.parse_expr()?;
                self.expect(&TokenKind::RBracket, "Expected ']' after array index.")?;
                let span = expr.span();
                expr = Expr::Index {
                    object: Box::new(expr),
                    index: Box::new(index),
                    span,
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, AeroError> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::IntLit(v) => {
                self.advance();
                Ok(Expr::IntLit(v, tok.span))
            }
            TokenKind::FloatLit(v) => {
                self.advance();
                Ok(Expr::FloatLit(v, tok.span))
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr::BoolLit(true, tok.span))
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr::BoolLit(false, tok.span))
            }
            TokenKind::CharLit(c) => {
                self.advance();
                Ok(Expr::CharLit(c, tok.span))
            }
            TokenKind::StringLit(s) => {
                self.advance();
                Ok(Expr::StringLit(s, tok.span))
            }
            TokenKind::InterpString(raw) => {
                self.advance();
                self.parse_interp_string(&raw, tok.span)
            }
            TokenKind::If => {
                // Inline `if cond { a } elif cond2 { b } else { c }` expression!
                self.parse_if_expr()
            }
            TokenKind::Null => {
                self.advance();
                Ok(Expr::NullLit(tok.span))
            }
            TokenKind::Ident(name) => {
                self.advance();
                if name == "sizeof" && self.match_kind(&TokenKind::LParen) {
                    let ty = self.parse_type_expr()?;
                    self.expect(&TokenKind::RParen, "Expected ')' after sizeof(type).")?;
                    return Ok(Expr::SizeOf { ty, span: tok.span });
                }
                // Check for generic Struct Literal: Box<int64> { value: 10 }
                if name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    && self.check(&TokenKind::Lt)
                    && self.is_generic_struct_literal_ahead()
                {
                    let type_args = self.parse_generic_type_args()?;
                    self.expect(&TokenKind::LBrace, "Expected '{' for generic struct literal.")?;
                    let mut fields = Vec::new();
                    while !self.check(&TokenKind::RBrace) && !self.is_eof() {
                        let (fname, _) = self.expect_field_name()?;
                        self.expect(&TokenKind::Colon, "Expected ':' after struct field name.")?;
                        let fval = self.parse_expr()?;
                        fields.push((fname, fval));
                        if !self.match_kind(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RBrace, "Expected '}' after struct literal.")?;
                    return Ok(Expr::StructLit {
                        name,
                        type_args,
                        fields,
                        span: tok.span,
                    });
                }
                // Check for Struct Literal: TypeName { field: expr, ... }
                if name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    && self.is_struct_literal_ahead()
                {
                    self.advance(); // '{'
                    let mut fields = Vec::new();
                    while !self.check(&TokenKind::RBrace) && !self.is_eof() {
                        let (fname, _) = self.expect_field_name()?;
                        self.expect(&TokenKind::Colon, "Expected ':' after struct field name.")?;
                        let fval = self.parse_expr()?;
                        fields.push((fname, fval));
                        if !self.match_kind(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RBrace, "Expected '}' after struct literal.")?;
                    return Ok(Expr::StructLit {
                        name,
                        type_args: Vec::new(),
                        fields,
                        span: tok.span,
                    });
                }
                Ok(Expr::Ident(name, tok.span))
            }
            TokenKind::LParen => {
                self.advance();
                let inner = self.parse_expr()?;
                self.expect(&TokenKind::RParen, "Expected ')' after expression.")?;
                Ok(inner)
            }
            TokenKind::LBracket => {
                self.advance();
                let mut elements = Vec::new();
                if !self.check(&TokenKind::RBracket) {
                    loop {
                        elements.push(self.parse_expr()?);
                        if !self.match_kind(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RBracket) {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RBracket, "Expected ']' after array literal.")?;
                Ok(Expr::ArrayLit {
                    elements,
                    span: tok.span,
                })
            }
            TokenKind::LBrace => {
                self.advance();
                let mut entries = Vec::new();
                while !self.check(&TokenKind::RBrace) && !self.is_eof() {
                    let key = match self.peek_kind().clone() {
                        TokenKind::StringLit(s) => {
                            self.advance();
                            s
                        }
                        _ => self.expect_field_name()?.0,
                    };
                    self.expect(&TokenKind::Colon, "Expected ':' after map key.")?;
                    let val = self.parse_expr()?;
                    entries.push((key, val));
                    if !self.match_kind(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace, "Expected '}' after map literal.")?;
                Ok(Expr::MapLit {
                    entries,
                    span: tok.span,
                })
            }
            _ => Err(AeroError::new(
                "E204",
                ErrorCategory::Parser,
                tok.span,
                format!("Unexpected token {:?} in expression.", tok.kind),
                "Expected a literal, identifier, array, map, or parenthesized expression.",
            )),
        }
    }

    fn parse_if_expr_branch(&mut self) -> Result<Expr, AeroError> {
        if self.match_kind(&TokenKind::LBrace) {
            let e = self.parse_expr()?;
            self.match_kind(&TokenKind::Semicolon);
            self.expect(&TokenKind::RBrace, "Expected '}' in if expression.")?;
            Ok(e)
        } else {
            self.expect(&TokenKind::Colon, "Expected ':' or '{' in if expression.")?;
            self.parse_expr()
        }
    }

    fn parse_if_expr(&mut self) -> Result<Expr, AeroError> {
        let span = self.expect(&TokenKind::If, "Expected 'if'.")?.span;
        let cond = self.parse_expr()?;
        let then_expr = self.parse_if_expr_branch()?;

        let mut branches = vec![(cond, then_expr, span)];
        loop {
            if self.match_kind(&TokenKind::Elif) {
                let cspan = self.peek().span.clone();
                let c = self.parse_expr()?;
                let e = self.parse_if_expr_branch()?;
                branches.push((c, e, cspan));
            } else if self.match_kind(&TokenKind::Else) {
                if self.match_kind(&TokenKind::If) {
                    let cspan = self.peek().span.clone();
                    let c = self.parse_expr()?;
                    let e = self.parse_if_expr_branch()?;
                    branches.push((c, e, cspan));
                } else {
                    let mut acc = self.parse_if_expr_branch()?;
                    for (c, t, sp) in branches.into_iter().rev() {
                        acc = Expr::Ternary {
                            cond: Box::new(c),
                            then_expr: Box::new(t),
                            else_expr: Box::new(acc),
                            span: sp,
                        };
                    }
                    return Ok(acc);
                }
            } else {
                return Err(AeroError::new(
                    "E204",
                    ErrorCategory::Parser,
                    self.peek().span.clone(),
                    "An 'if' expression must have an 'else' branch.",
                    "Example: set label = if score >= 50: \"Gecti\" else: \"Kaldi\"",
                ));
            }
        }
    }

    fn parse_generic_type_args(&mut self) -> Result<Vec<TypeExpr>, AeroError> {
        self.expect(&TokenKind::Lt, "Expected '<'.")?;
        let mut args = Vec::new();
        loop {
            args.push(self.parse_type_expr()?);
            if !self.match_kind(&TokenKind::Comma) {
                break;
            }
        }
        self.expect_gt("Expected '>'.")?;
        Ok(args)
    }

    fn expect_gt(&mut self, msg: &str) -> Result<(), AeroError> {
        if self.match_kind(&TokenKind::Gt) {
            return Ok(());
        }
        // Split `>>` (TokenKind::Shr) into two `>` tokens for nested generics like `Box<Box<int>>`
        if self.check(&TokenKind::Shr) {
            let sp = self.peek().span.clone();
            self.tokens[self.pos] = Token {
                kind: TokenKind::Gt,
                span: Span::new(&sp.file, sp.line, sp.column + 1, 1),
            };
            return Ok(());
        }
        Err(AeroError::new(
            "E206",
            ErrorCategory::Parser,
            self.peek().span.clone(),
            format!("{} Found {:?}.", msg, self.peek_kind()),
            "Check generic angle brackets '<...>'.",
        ))
    }

    fn scan_matching_gt(&self) -> Option<usize> {
        if !self.check(&TokenKind::Lt) {
            return None;
        }
        let mut depth = 0usize;
        let mut i = self.pos;
        while i < self.tokens.len() {
            match &self.tokens[i].kind {
                TokenKind::Lt => depth += 1,
                TokenKind::Gt => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(i);
                    }
                }
                TokenKind::Shr => {
                    if depth <= 2 {
                        return Some(i);
                    }
                    depth -= 2;
                }
                TokenKind::Ident(_)
                | TokenKind::Comma
                | TokenKind::LBracket
                | TokenKind::RBracket
                | TokenKind::Star
                | TokenKind::Amp
                | TokenKind::Question
                | TokenKind::Function
                | TokenKind::LParen
                | TokenKind::RParen
                | TokenKind::Arrow => {}
                _ => return None,
            }
            i += 1;
        }
        None
    }

    fn is_generic_call_ahead(&self) -> bool {
        if let Some(gt_idx) = self.scan_matching_gt() {
            matches!(self.tokens.get(gt_idx + 1).map(|t| &t.kind), Some(TokenKind::LParen))
        } else {
            false
        }
    }

    fn is_generic_struct_literal_ahead(&self) -> bool {
        if let Some(gt_idx) = self.scan_matching_gt() {
            matches!(self.tokens.get(gt_idx + 1).map(|t| &t.kind), Some(TokenKind::LBrace))
        } else {
            false
        }
    }

    fn parse_interp_string(&self, raw: &str, span: Span) -> Result<Expr, AeroError> {
        let mut parts = Vec::new();
        let chars: Vec<char> = raw.chars().collect();
        let mut i = 0;
        let mut lit = String::new();

        while i < chars.len() {
            // Brace-free interpolation: `!!` -> literal `!`, `!var` / `!obj.field` -> variable/field expr!
            if chars[i] == '!' {
                if i + 1 < chars.len() && chars[i + 1] == '!' {
                    lit.push('!');
                    i += 2;
                    continue;
                }
                if i + 1 < chars.len() && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_') {
                    if !lit.is_empty() {
                        parts.push(Expr::StringLit(std::mem::take(&mut lit), span.clone()));
                    }
                    i += 1; // consume '!'
                    let mut expr_src = String::new();
                    while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                        expr_src.push(chars[i]);
                        i += 1;
                    }
                    // Allow chained field access like `!player.health`
                    while i + 1 < chars.len()
                        && chars[i] == '.'
                        && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_')
                    {
                        expr_src.push('.');
                        i += 1;
                        while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                            expr_src.push(chars[i]);
                            i += 1;
                        }
                    }
                    let sub_toks = aero_lexer::Lexer::new(&self.file, &expr_src)
                        .tokenize()
                        .map_err(|mut errs| errs.remove(0))?;
                    let mut sub_parser = Parser::new(&self.file, sub_toks);
                    parts.push(sub_parser.parse_expr()?);
                    continue;
                }
                lit.push('!');
                i += 1;
                continue;
            }

            if chars[i] == '{' {
                if i + 1 < chars.len() && chars[i + 1] == '{' {
                    lit.push('{');
                    i += 2;
                    continue;
                }
                if !lit.is_empty() {
                    parts.push(Expr::StringLit(std::mem::take(&mut lit), span.clone()));
                }
                i += 1;
                let mut depth = 1usize;
                let mut in_str = false;
                let mut escaped = false;
                let mut expr_src = String::new();
                while i < chars.len() && depth > 0 {
                    let ch = chars[i];
                    if in_str {
                        expr_src.push(ch);
                        if escaped {
                            escaped = false;
                        } else if ch == '\\' {
                            escaped = true;
                        } else if ch == '"' {
                            in_str = false;
                        }
                    } else if ch == '"' {
                        in_str = true;
                        expr_src.push(ch);
                    } else if ch == '{' {
                        depth += 1;
                        expr_src.push(ch);
                    } else if ch == '}' {
                        depth -= 1;
                        if depth > 0 {
                            expr_src.push(ch);
                        }
                    } else {
                        expr_src.push(ch);
                    }
                    i += 1;
                }
                if depth != 0 {
                    return Err(AeroError::new(
                        "E204",
                        ErrorCategory::Parser,
                        span.clone(),
                        "Unclosed '{' in interpolated string.".to_string(),
                        "Close the interpolation with '}' or use '{{' for a literal '{'.",
                    ));
                }
                let sub_toks = aero_lexer::Lexer::new(&self.file, &expr_src)
                    .tokenize()
                    .map_err(|mut errs| errs.remove(0))?;
                let mut sub_parser = Parser::new(&self.file, sub_toks);
                parts.push(sub_parser.parse_expr()?);
                if !sub_parser.is_eof() {
                    return Err(AeroError::new(
                        "E204",
                        ErrorCategory::Parser,
                        span.clone(),
                        format!("Unexpected trailing token {:?} inside string interpolation.", sub_parser.peek_kind()),
                        "Place a single valid expression inside '{...}'.",
                    ));
                }
            } else {
                lit.push(chars[i]);
                i += 1;
            }
        }
        if !lit.is_empty() || parts.is_empty() {
            parts.push(Expr::StringLit(lit, span.clone()));
        }
        Ok(Expr::InterpString { parts, span })
    }

    fn is_struct_literal_ahead(&self) -> bool {
        if !self.check(&TokenKind::LBrace) {
            return false;
        }
        match self.tokens.get(self.pos + 1).map(|t| &t.kind) {
            Some(TokenKind::RBrace) => true,
            Some(TokenKind::Ident(_)) => {
                matches!(
                    self.tokens.get(self.pos + 2).map(|t| &t.kind),
                    Some(TokenKind::Colon)
                )
            }
            _ => false,
        }
    }

    fn expect_field_name(&mut self) -> Result<(String, Span), AeroError> {
        let tok = self.peek().clone();
        let name = match tok.kind {
            TokenKind::Ident(s) => s,
            TokenKind::Set => "set".to_string(),
            TokenKind::Is => "is".to_string(),
            TokenKind::Kernel => "kernel".to_string(),
            TokenKind::Driver => "driver".to_string(),
            TokenKind::Packed => "packed".to_string(),
            TokenKind::Interrupt => "interrupt".to_string(),
            _ => {
                return Err(AeroError::new(
                    "E205",
                    ErrorCategory::Parser,
                    tok.span,
                    format!("Expected identifier, found {:?}.", tok.kind),
                    "Provide a valid identifier name.",
                ));
            }
        };
        self.advance();
        Ok((name, tok.span))
    }

    fn expect_ident(&mut self, msg: &str) -> Result<(String, Span), AeroError> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Ident(s) => {
                self.advance();
                Ok((s, tok.span))
            }
            _ => Err(AeroError::new(
                "E205",
                ErrorCategory::Parser,
                tok.span,
                msg,
                "Provide a valid identifier name.",
            )),
        }
    }

    fn expect(&mut self, expected: &TokenKind, msg: &str) -> Result<Token, AeroError> {
        if self.check(expected) {
            Ok(self.advance())
        } else {
            Err(AeroError::new(
                "E206",
                ErrorCategory::Parser,
                self.peek().span.clone(),
                format!("{} Found {:?}.", msg, self.peek_kind()),
                "Check syntax around this token.",
            ))
        }
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("tokens must end with Eof"))
    }

    fn peek_kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn check(&self, kind: &TokenKind) -> bool {
        self.peek_kind() == kind
    }

    fn match_kind(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn is_eof(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Eof)
    }

    fn synchronize(&mut self) {
        self.advance();
        while !self.is_eof() {
            match self.peek_kind() {
                TokenKind::Function
                | TokenKind::Impl
                | TokenKind::Export
                | TokenKind::Struct
                | TokenKind::Enum
                | TokenKind::Set
                | TokenKind::Const
                | TokenKind::If
                | TokenKind::Guard
                | TokenKind::Defer
                | TokenKind::While
                | TokenKind::Until
                | TokenKind::Loop
                | TokenKind::Return
                | TokenKind::Module
                | TokenKind::Use => return,
                _ => {
                    self.advance();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aero_lexer::Lexer;

    #[test]
    fn parses_functions_loops_structs_and_ui() {
        let src = r#"
            use ui
            module calc = connect("calc.ar")

            struct Player {
                name: string
                health: int32
            }

            export function add(a: int32, b: int32) -> int32 {
                return a + b
            }

            function main() {
                set p = Player { name: "Alex", health: 100 }
                loop (5) as i {
                    print(i)
                }
            }
        "#;
        let toks = Lexer::new("test.ar", src).tokenize().unwrap();
        let prog = Parser::new("test.ar", toks).parse_program().unwrap();
        assert_eq!(prog.items.len(), 5);
    }

    #[test]
    fn parses_brace_free_indentation_and_bang_interpolation() {
        let src = r#"
struct Oyuncu:
    ad: string
    can: int32

enum Durum:
    Acik
    Kapali

function selam(ad: string):
    print(!"Merhaba !ad! (can=100)")

set x = 10
if x > 5:
    if x > 8:
        print(!"Buyuk !x")
else:
    print("Kucuk")

set etiket = if x >= 10: "Tam" else: "Eksik"
loop (3) as i:
    print(!"Tur !i | Toplam: {i + 1}")
"#;
        let toks = Lexer::new("clean.ar", src).tokenize().unwrap();
        let prog = Parser::new("clean.ar", toks).parse_program().unwrap();
        assert_eq!(prog.items.len(), 7);
    }
}
