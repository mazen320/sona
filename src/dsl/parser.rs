//! Recursive-descent parser for `.sona` scripts.

use crate::dsl::ast::{Arg, BinOp, Directive, Expr, ParamDef, Program, Span, Stmt, Unit};
use crate::dsl::lexer::{Token, TokenKind, tokenize};

const MAX_PARSE_DEPTH: usize = 64;

pub fn parse(src: &str) -> Result<Program, String> {
    let tokens = tokenize(src)?;
    let mut p = Parser {
        tokens,
        pos: 0,
        depth: 0,
    };
    p.parse_program()
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn cur(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek(&self, offset: usize) -> &Token {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) -> Token {
        let tok = self.cur().clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        tok
    }

    fn eat_semis(&mut self) {
        while matches!(self.cur().kind, TokenKind::Semi) {
            self.advance();
        }
    }

    fn parse_program(&mut self) -> Result<Program, String> {
        let mut directives = Vec::new();
        let mut params = Vec::new();
        let mut statements = Vec::new();

        self.eat_semis();
        while !matches!(self.cur().kind, TokenKind::Eof) {
            // Directives: `bpm 120`, `duration 2s`, `rate 48000`, `seed 42`
            if let TokenKind::Ident(ref kw) = self.cur().kind {
                if kw == "param" && !matches!(self.peek(1).kind, TokenKind::LParen | TokenKind::Eq) {
                    let span = self.advance().span;
                    let name = match self.advance().kind {
                        TokenKind::Ident(id) => id,
                        other => {
                            return Err(format!(
                                "Line {}, col {}: expected parameter name after 'param', found {:?}",
                                span.line, span.col, other
                            ));
                        }
                    };
                    if !matches!(self.cur().kind, TokenKind::Eq) {
                        return Err(format!(
                            "Line {}, col {}: expected '=' after 'param {}'",
                            self.cur().span.line,
                            self.cur().span.col,
                            name
                        ));
                    }
                    self.advance();
                    let (default_value, unit) = self.parse_signed_number("param")?;
                    let mut min = None;
                    let mut max = None;
                    if matches!(self.cur().kind, TokenKind::LParen) {
                        self.advance();
                        let (lo, lo_u) = self.parse_signed_number("param min")?;
                        if !matches!(self.cur().kind, TokenKind::DotDot) {
                            return Err(format!(
                                "Line {}, col {}: expected '..' inside param range",
                                self.cur().span.line,
                                self.cur().span.col
                            ));
                        }
                        self.advance();
                        let (hi, hi_u) = self.parse_signed_number("param max")?;
                        if !matches!(self.cur().kind, TokenKind::RParen) {
                            return Err(format!(
                                "Line {}, col {}: expected ')' to close param range",
                                self.cur().span.line,
                                self.cur().span.col
                            ));
                        }
                        self.advance();
                        min = Some(normalize_param_bound(lo, lo_u, unit));
                        max = Some(normalize_param_bound(hi, hi_u, unit));
                    }
                    params.push(ParamDef {
                        name,
                        default_value,
                        unit,
                        min,
                        max,
                        span,
                    });
                    self.eat_semis();
                    continue;
                }

                let is_directive = matches!(
                    kw.as_str(),
                    "bpm" | "duration" | "dur" | "rate" | "sample_rate" | "seed"
                ) && !matches!(self.peek(1).kind, TokenKind::LParen | TokenKind::Eq);

                if is_directive {
                    let kw = kw.clone();
                    let span = self.advance().span;
                    let (val, unit) = self.parse_directive_number(&kw)?;
                    match kw.as_str() {
                        "bpm" => directives.push(Directive::Bpm(val, span)),
                        "duration" | "dur" => directives.push(Directive::Duration(val, unit, span)),
                        "rate" | "sample_rate" => {
                            directives.push(Directive::SampleRate(val.round() as u32, span))
                        }
                        "seed" => directives.push(Directive::Seed(val.max(0.0) as u64, span)),
                        _ => unreachable!(),
                    }
                    self.eat_semis();
                    continue;
                }

                if kw == "let" {
                    let span = self.advance().span;
                    let name = match self.advance().kind {
                        TokenKind::Ident(id) => id,
                        other => {
                            return Err(format!(
                                "Line {}, col {}: expected variable name after 'let', found {:?}",
                                span.line, span.col, other
                            ));
                        }
                    };
                    if !matches!(self.cur().kind, TokenKind::Eq) {
                        return Err(format!(
                            "Line {}, col {}: expected '=' after 'let {}'",
                            self.cur().span.line,
                            self.cur().span.col,
                            name
                        ));
                    }
                    self.advance();
                    let value = self.parse_expr()?;
                    statements.push(Stmt::Let { name, value, span });
                    self.eat_semis();
                    continue;
                }
            }

            let expr = self.parse_expr()?;
            statements.push(Stmt::Expr(expr));
            self.eat_semis();
        }

        if statements.is_empty() {
            return Err("Empty .sona program: expected at least one audio expression".to_string());
        }

        Ok(Program {
            directives,
            params,
            statements,
        })
    }

    fn parse_signed_number(&mut self, ctx: &str) -> Result<(f64, Unit), String> {
        let neg = if matches!(self.cur().kind, TokenKind::Minus) {
            self.advance();
            true
        } else {
            false
        };
        let tok = self.advance();
        match tok.kind {
            TokenKind::Number(v, u) => Ok((if neg { -v } else { v }, u)),
            _ => Err(format!(
                "Line {}, col {}: '{}' expects a numeric value",
                tok.span.line, tok.span.col, ctx
            )),
        }
    }

    fn parse_directive_number(&mut self, kw: &str) -> Result<(f64, Unit), String> {
        let tok = self.advance();
        match tok.kind {
            TokenKind::Number(v, u) => Ok((v, u)),
            _ => Err(format!(
                "Line {}, col {}: directive '{}' expects a numeric value",
                tok.span.line, tok.span.col, kw
            )),
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(format!(
                "Line {}, col {}: expression nesting exceeded maximum depth ({})",
                self.cur().span.line,
                self.cur().span.col,
                MAX_PARSE_DEPTH
            ));
        }
        self.depth += 1;
        let res = self.parse_pipe();
        self.depth -= 1;
        res
    }

    fn parse_pipe(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_add()?;
        loop {
            match self.cur().kind {
                TokenKind::Pipe => {
                    self.advance();
                    let tok = self.advance();
                    let (stage_name, span) = match tok.kind {
                        TokenKind::Ident(id) => (id, tok.span),
                        _ => {
                            return Err(format!(
                                "Line {}, col {}: expected processor name after '|>'",
                                tok.span.line, tok.span.col
                            ));
                        }
                    };
                    let args = if matches!(self.cur().kind, TokenKind::LParen) {
                        self.parse_arg_list()?
                    } else {
                        Vec::new()
                    };
                    expr = Expr::Pipe {
                        input: Box::new(expr),
                        stage_name,
                        args,
                        span,
                    };
                }
                TokenKind::Plus | TokenKind::Minus => {
                    let tok = self.advance();
                    let op = match tok.kind {
                        TokenKind::Plus => BinOp::Add,
                        TokenKind::Minus => BinOp::Sub,
                        _ => unreachable!(),
                    };
                    let right = self.parse_mul()?;
                    expr = Expr::Binary {
                        op,
                        left: Box::new(expr),
                        right: Box::new(right),
                        span: tok.span,
                    };
                }
                TokenKind::Star | TokenKind::Slash => {
                    let tok = self.advance();
                    let op = match tok.kind {
                        TokenKind::Star => BinOp::Mul,
                        TokenKind::Slash => BinOp::Div,
                        _ => unreachable!(),
                    };
                    let right = self.parse_unary()?;
                    expr = Expr::Binary {
                        op,
                        left: Box::new(expr),
                        right: Box::new(right),
                        span: tok.span,
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_mul()?;
        while matches!(self.cur().kind, TokenKind::Plus | TokenKind::Minus) {
            let tok = self.advance();
            let op = match tok.kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => unreachable!(),
            };
            let right = self.parse_mul()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span: tok.span,
            };
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        while matches!(self.cur().kind, TokenKind::Star | TokenKind::Slash) {
            let tok = self.advance();
            let op = match tok.kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                _ => unreachable!(),
            };
            let right = self.parse_unary()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span: tok.span,
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if matches!(self.cur().kind, TokenKind::Minus) {
            let span = self.advance().span;
            let expr = self.parse_unary()?;
            return Ok(Expr::UnaryNeg {
                expr: Box::new(expr),
                span,
            });
        }
        if matches!(self.cur().kind, TokenKind::Plus) {
            self.advance();
            return self.parse_unary();
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        let tok = self.advance();
        match tok.kind {
            TokenKind::Number(value, unit) => Ok(Expr::Number {
                value,
                unit,
                span: tok.span,
            }),
            TokenKind::String(value) => Ok(Expr::String {
                value,
                span: tok.span,
            }),
            TokenKind::Ident(name) => {
                if name == "true" {
                    return Ok(Expr::Bool {
                        value: true,
                        span: tok.span,
                    });
                }
                if name == "false" {
                    return Ok(Expr::Bool {
                        value: false,
                        span: tok.span,
                    });
                }
                if matches!(self.cur().kind, TokenKind::LParen) {
                    let args = self.parse_arg_list()?;
                    Ok(Expr::Call {
                        name,
                        args,
                        span: tok.span,
                    })
                } else {
                    Ok(Expr::Ident {
                        name,
                        span: tok.span,
                    })
                }
            }
            TokenKind::LParen => {
                let inner = self.parse_expr()?;
                if !matches!(self.cur().kind, TokenKind::RParen) {
                    return Err(format!(
                        "Line {}, col {}: expected ')' to close expression",
                        self.cur().span.line,
                        self.cur().span.col
                    ));
                }
                self.advance();
                Ok(inner)
            }
            other => Err(format!(
                "Line {}, col {}: unexpected token {:?}",
                tok.span.line, tok.span.col, other
            )),
        }
    }

    fn parse_arg_list(&mut self) -> Result<Vec<Arg>, String> {
        let open = self.advance(); // '('
        let mut args = Vec::new();
        if matches!(self.cur().kind, TokenKind::RParen) {
            self.advance();
            return Ok(args);
        }
        loop {
            let span: Span = self.cur().span;
            // Named argument: `ident = expr`
            let name = if matches!(self.cur().kind, TokenKind::Ident(_))
                && matches!(self.peek(1).kind, TokenKind::Eq)
            {
                if let TokenKind::Ident(id) = self.advance().kind {
                    self.advance(); // '='
                    Some(id)
                } else {
                    None
                }
            } else {
                None
            };
            let value = self.parse_expr()?;
            args.push(Arg { name, value, span });

            match self.cur().kind {
                TokenKind::Comma => {
                    self.advance();
                    // Allow trailing comma before ')'
                    if matches!(self.cur().kind, TokenKind::RParen) {
                        self.advance();
                        break;
                    }
                }
                TokenKind::RParen => {
                    self.advance();
                    break;
                }
                _ => {
                    return Err(format!(
                        "Line {}, col {}: expected ',' or ')' in argument list (opened at line {})",
                        self.cur().span.line,
                        self.cur().span.col,
                        open.span.line
                    ));
                }
            }
        }
        Ok(args)
    }
}

fn normalize_param_bound(val: f64, from_unit: Unit, target_unit: Unit) -> f64 {
    match (from_unit, target_unit) {
        (Unit::KHz, Unit::Hz) => val * 1000.0,
        (Unit::Hz, Unit::KHz) => val * 0.001,
        (Unit::Sec, Unit::Ms) => val * 1000.0,
        (Unit::Ms, Unit::Sec) => val * 0.001,
        _ => val,
    }
}
