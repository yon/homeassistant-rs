//! Validate stock syntax using parser structure and lexer tokens.

use minijinja::machinery::{self, ast, tokenize, Span, Token, WhitespaceConfig};
use minijinja::syntax::SyntaxConfig;
use minijinja::{Error, ErrorKind};
use std::fmt::{self, Write};

use super::DraftValidationError;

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

pub(super) fn parse_error(source: &str, error: &Error) -> DraftValidationError {
    if error.kind() == ErrorKind::SyntaxError {
        // MiniJinja rejects these lists before it can return a call AST.
        // This exact parser detail only comes from parsing call arguments.
        if error.detail() == Some("non-keyword arg after keyword arg") {
            return invalid_call();
        }
        if let Some(issue) = incomplete(source) {
            return DraftValidationError::Invalid(issue.to_string());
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

pub(super) fn check_number_tokens(source: &str) -> Result<(), DraftValidationError> {
    let unverified = || DraftValidationError::Unsupported("unverified numeric token".into());
    let mut tokens = tokenize(source, false, Default::default(), Default::default()).peekable();
    while let Some(token) = tokens.next() {
        let (token, span) = token.map_err(|_| unverified())?;
        if !matches!(token, Token::Float(_) | Token::Int(_) | Token::Int128(_)) {
            continue;
        }
        let spelling = source
            .get(span.start_offset as usize..span.end_offset as usize)
            .ok_or_else(unverified)?;
        match token {
            Token::Float(_) if spelling.ends_with('.') => {
                // Stock treats a dot with no fractional digits as a postfix
                // operator. A following name or integer could be its operand.
                if matches!(
                    tokens.peek(),
                    Some(Ok((Token::Ident(_) | Token::Int(_) | Token::Int128(_), _)) | Err(_))
                ) {
                    return Err(unverified());
                }
                return Err(DraftValidationError::Invalid(
                    "invalid template (TemplateSyntaxError: expected name or number)".into(),
                ));
            }
            // The MiniJinja lexer can consume these spellings as one integer,
            // while stock splits them. Do not prove arithmetic from that value.
            Token::Int(_) | Token::Int128(_) if !stock_integer_spelling(spelling) => {
                return Err(unverified());
            }
            _ => {}
        }
    }
    Ok(())
}

fn stock_integer_spelling(spelling: &str) -> bool {
    let decimal = |byte: u8| byte.is_ascii_digit() || byte == b'_';
    !spelling.as_bytes().windows(2).any(|pair| pair == b"__")
        && !(spelling.starts_with('0')
            && spelling.bytes().all(decimal)
            && spelling.bytes().any(|byte| matches!(byte, b'1'..=b'9')))
}

pub(super) fn stock_float_spelling(source: &str, span: Span) -> bool {
    let Some(spelling) = source.get(span.start_offset as usize..span.end_offset as usize) else {
        return false;
    };
    let bytes = spelling.as_bytes();
    // MiniJinja also accepts a decimal point with no fraction before the
    // exponent, and separators outside a run of digits.
    bytes.iter().enumerate().all(|(index, byte)| match byte {
        b'.' => bytes.get(index + 1).is_some_and(u8::is_ascii_digit),
        b'_' => {
            index > 0
                && bytes[index - 1].is_ascii_digit()
                && bytes.get(index + 1).is_some_and(u8::is_ascii_digit)
        }
        _ => true,
    })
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

fn incomplete(source: &str) -> Option<Incomplete> {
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
            if parses_with_closers(repaired, print, &blocks) {
                return Some(Incomplete::PrintHole(hole));
            }
        }
    }
    if print
        && matches!(tail, Some(PrintHole::Operand))
        && parses_with_closers(format!("{source} 0"), true, &blocks)
    {
        return Some(Incomplete::OperandAtEof);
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

    // A closing suffix must repair the parse. This prevents misreporting bad
    // expressions or malformed earlier statements as missing closing tokens.
    parses_with_closers(source.to_owned(), print, &blocks).then_some(issue)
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

fn parses_with_closers(mut completed: String, print: bool, blocks: &[Frame]) -> bool {
    if print {
        completed.push_str(" }}");
    }
    for frame in blocks.iter().rev() {
        if write!(completed, "{{% {} %}}", frame.close).is_err() {
            return false;
        }
    }
    machinery::parse(
        &completed,
        "<string>",
        Default::default(),
        Default::default(),
    )
    .is_ok()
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
