//! Validate stock syntax using parser structure and lexer tokens.

use minijinja::machinery::{self, ast, tokenize, Span, Token, WhitespaceConfig};
use minijinja::syntax::SyntaxConfig;
use minijinja::{Error, ErrorKind};
use std::fmt::{self, Write};

use super::{number, DraftValidationError, LexToken};

pub(super) struct Parsed<'a> {
    pub(super) source: &'a str,
    pub(super) tree: ast::Stmt<'a>,
}

pub(super) fn parse<'a>(
    source: &'a str,
    filename: &'a str,
    syntax: SyntaxConfig,
    whitespace: WhitespaceConfig,
) -> Result<Parsed<'a>, minijinja::Error> {
    let tree = machinery::parse(source, filename, syntax, whitespace)?;
    Ok(Parsed { source, tree })
}

pub(super) fn parse_error(
    source: &str,
    error: &Error,
    tokens: &[LexToken<'_>],
    check_grammar: impl Fn(&ast::Stmt<'_>) -> Result<(), DraftValidationError>,
) -> DraftValidationError {
    if error.kind() == ErrorKind::SyntaxError {
        // MiniJinja rejects these lists before it can return a call AST.
        // This exact parser detail only comes from parsing call arguments.
        if error.detail() == Some("non-keyword arg after keyword arg") {
            return invalid_call();
        }
        if number::is_number_lex_error(error) {
            if let Err(issue) = number::check(source, tokens) {
                return issue;
            }
        }
        if let Some(issue) = incomplete(source, check_grammar) {
            return issue;
        }
    }
    DraftValidationError::Unsupported(format!("unmapped template syntax diagnostic: {error}"))
}

fn invalid_call() -> DraftValidationError {
    DraftValidationError::Invalid(
        "invalid template (TemplateSyntaxError: invalid syntax for function call expression)"
            .into(),
    )
}

pub(super) fn check_call_arguments(args: &[ast::CallArg<'_>]) -> Result<(), DraftValidationError> {
    use ast::CallArg;
    enum Order {
        Positional,
        Named,
        PositionalUnpacked,
        MappingUnpacked,
    }
    use Order::*;

    let mut order = Positional;
    for arg in args {
        order = match (order, arg) {
            (Positional, CallArg::Pos(_)) => Positional,
            (Positional | Named, CallArg::Kwarg(..)) => Named,
            (PositionalUnpacked, CallArg::Kwarg(..)) => PositionalUnpacked,
            (Positional | Named, CallArg::PosSplat(_)) => PositionalUnpacked,
            (Positional | Named | PositionalUnpacked, CallArg::KwargSplat(_)) => MappingUnpacked,
            _ => return Err(invalid_call()),
        };
    }
    Ok(())
}

pub(super) fn grouped_target(source: &str, statement: Span, base: Span) -> Option<bool> {
    // The AST keeps the variable's span but erases the parentheses around it.
    let prefix = source.get(statement.start_offset as usize..base.start_offset as usize)?;
    let mut depth = 0_usize;
    for token in tokenize(prefix, true, Default::default(), Default::default()) {
        match token.ok()?.0 {
            Token::ParenClose => depth = depth.checked_sub(1)?,
            Token::ParenOpen => depth += 1,
            _ => {}
        }
    }
    Some(depth != 0)
}

#[derive(Clone, Copy)]
struct Frame {
    name: &'static str,
    close: &'static str,
    expected: &'static [&'static str],
}

impl Frame {
    fn open(tag: &str, assignment: bool) -> Option<Self> {
        let (name, close, expected): (_, _, &[_]) = match tag {
            "if" => ("if", "endif", &["elif", "else", "endif"]),
            "for" => ("for", "endfor", &["endfor", "else"]),
            "with" => ("with", "endwith", &["endwith"]),
            "filter" => ("filter", "endfilter", &["endfilter"]),
            "autoescape" => ("autoescape", "endautoescape", &["endautoescape"]),
            "set" if !assignment => ("set", "endset", &["endset"]),
            _ => return None,
        };
        Some(Self {
            name,
            close,
            expected,
        })
    }

    fn else_branch(&mut self) {
        self.expected = if self.name == "if" {
            &["endif"]
        } else {
            &["endfor"]
        };
    }
}

enum Incomplete {
    Print,
    PrintHole(PrintHole),
    OperandAtEof,
    Block {
        name: &'static str,
        expected: &'static [&'static str],
    },
}

#[derive(Clone, Copy)]
enum PrintHole {
    Expression,
    Operand,
    Name,
}

impl PrintHole {
    fn replacement(self) -> &'static str {
        match self {
            Self::Expression | Self::Operand => " 0 ",
            Self::Name => " draft_name ",
        }
    }
}

impl fmt::Display for Incomplete {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Block { name, expected } => {
                out.write_str("invalid template (TemplateSyntaxError: Unexpected end of template. Jinja was looking for the following tags: ")?;
                for (index, tag) in expected.iter().enumerate() {
                    if index > 0 {
                        out.write_str(" or ")?;
                    }
                    write!(out, "'{tag}'")?;
                }
                write!(out, ". The innermost block that needs to be closed is '{name}'.)")
            }
            Self::OperandAtEof => out.write_str(
                "invalid template (TemplateSyntaxError: unexpected 'end of template')",
            ),
            Self::Print => out.write_str(
                "invalid template (TemplateSyntaxError: unexpected end of template, expected 'end of print statement'.)",
            ),
            Self::PrintHole(PrintHole::Expression) => out.write_str(
                "invalid template (TemplateSyntaxError: Expected an expression, got 'end of print statement')",
            ),
            Self::PrintHole(PrintHole::Name) => out.write_str(
                "invalid template (TemplateSyntaxError: expected token 'name', got 'end of print statement')",
            ),
            Self::PrintHole(PrintHole::Operand) => out.write_str(
                "invalid template (TemplateSyntaxError: unexpected 'end of print statement')",
            ),
        }
    }
}

fn incomplete(
    source: &str,
    check_grammar: impl Fn(&ast::Stmt<'_>) -> Result<(), DraftValidationError>,
) -> Option<DraftValidationError> {
    let mut tokens = tokenize(source, false, Default::default(), Default::default());
    let mut blocks: Vec<Frame> = Vec::new();
    let mut print = false;
    let mut tail = None;
    let mut missing = None;
    while let Some(token) = tokens.next() {
        let (token, span) = token.ok()?;
        match token {
            Token::BlockStart => {
                let (tag, assignment) = block_header(&mut tokens)?;
                if let Some(frame) = Frame::open(tag, assignment) {
                    blocks.push(frame);
                } else if matches!(tag, "elif" | "else") {
                    let frame = blocks.last_mut()?;
                    if !frame.expected.contains(&tag) {
                        return None;
                    }
                    if tag == "else" {
                        frame.else_branch();
                    }
                } else if blocks.last().is_some_and(|frame| frame.close == tag) {
                    blocks.pop();
                } else if !matches!(tag, "set" | "do") {
                    return None;
                }
            }
            Token::VariableEnd => {
                if let Some(hole) = tail.take() {
                    missing.get_or_insert((span.start_offset as usize, hole));
                }
                print = false;
            }
            Token::VariableStart => {
                print = true;
                tail = Some(PrintHole::Expression);
            }
            _ => {
                if print {
                    tail = print_tail(tail, token);
                }
            }
        }
    }
    if let Some((at, hole)) = missing {
        // Supplying the indicated grammar item must repair the parse.
        if let (Some(left), Some(right)) = (source.get(..at), source.get(at..)) {
            let repaired = format!("{left}{}{right}", hole.replacement());
            // Inserting a token changes later offsets. Only suffix recovery
            // can reuse the original source spans in the grammar walk.
            if let Some(issue) = recover(
                repaired,
                print,
                &blocks,
                Incomplete::PrintHole(hole),
                |_| Ok(()),
            ) {
                return Some(issue);
            }
        }
    }
    if print && matches!(tail, Some(PrintHole::Operand)) {
        if let Some(issue) = recover(
            format!("{source} 0"),
            true,
            &blocks,
            Incomplete::OperandAtEof,
            &check_grammar,
        ) {
            return Some(issue);
        }
    }
    let issue = if print {
        Incomplete::Print
    } else {
        let frame = blocks.last()?;
        Incomplete::Block {
            name: frame.name,
            expected: frame.expected,
        }
    };

    recover(source.to_owned(), print, &blocks, issue, check_grammar)
}

fn print_tail(previous: Option<PrintHole>, token: Token<'_>) -> Option<PrintHole> {
    match token {
        Token::Ident("not") if matches!(previous, Some(PrintHole::Name)) => previous,
        Token::Ident("is") | Token::Pipe => Some(PrintHole::Name),
        _ if takes_operand(&token) => Some(PrintHole::Operand),
        _ => None,
    }
}

fn takes_operand(token: &Token<'_>) -> bool {
    matches!(
        token,
        Token::Plus
            | Token::Minus
            | Token::Mul
            | Token::Div
            | Token::FloorDiv
            | Token::Pow
            | Token::Mod
            | Token::Tilde
            | Token::Eq
            | Token::Ne
            | Token::Gt
            | Token::Gte
            | Token::Lt
            | Token::Lte
            | Token::Ident("and" | "or" | "in" | "not")
    )
}

fn recover(
    mut completed: String,
    print: bool,
    blocks: &[Frame],
    issue: Incomplete,
    check_grammar: impl FnOnce(&ast::Stmt<'_>) -> Result<(), DraftValidationError>,
) -> Option<DraftValidationError> {
    if print {
        completed.push_str(" }}");
    }
    for frame in blocks.iter().rev() {
        write!(completed, "{{% {} %}}", frame.close).ok()?;
    }
    let tree = machinery::parse(
        &completed,
        "<string>",
        Default::default(),
        Default::default(),
    )
    .ok()?;
    // Repairing MiniJinja's parse is necessary but does not prove stock would
    // reach EOF. An earlier error in the original grammar takes precedence.
    Some(
        check_grammar(&tree)
            .err()
            .unwrap_or_else(|| DraftValidationError::Invalid(issue.to_string())),
    )
}

fn block_header<'a>(
    tokens: &mut impl Iterator<Item = Result<(Token<'a>, Span), minijinja::Error>>,
) -> Option<(&'a str, bool)> {
    let Token::Ident(tag) = tokens.next()?.ok()?.0 else {
        return None;
    };
    let mut depth: usize = 0;
    let mut assignment = false;
    loop {
        match tokens.next()?.ok()?.0 {
            Token::Assign if depth == 0 => assignment = true,
            Token::BlockEnd => return Some((tag, assignment)),
            Token::BraceClose | Token::BracketClose | Token::ParenClose => {
                depth = depth.checked_sub(1)?;
            }
            Token::BraceOpen | Token::BracketOpen | Token::ParenOpen => depth += 1,
            _ => {}
        }
    }
}
