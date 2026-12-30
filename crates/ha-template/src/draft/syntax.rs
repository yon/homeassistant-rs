//! Derive a stock EOF diagnostic from lexer tokens, never from error text.

use minijinja::machinery::{parse, tokenize, Span, Token};
use std::fmt::{self, Write};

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

pub(super) enum Incomplete {
    Print,
    Block {
        name: &'static str,
        expected: &'static [&'static str],
    },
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
            Self::Print => out.write_str(
                "invalid template (TemplateSyntaxError: unexpected end of template, expected 'end of print statement'.)",
            ),
        }
    }
}

pub(super) fn incomplete(source: &str) -> Option<Incomplete> {
    let mut tokens = tokenize(source, false, Default::default(), Default::default());
    let mut blocks: Vec<Frame> = Vec::new();
    let mut print = false;
    while let Some(token) = tokens.next() {
        match token.ok()?.0 {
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
            Token::VariableEnd => print = false,
            Token::VariableStart => print = true,
            _ => {}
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

    // A closing suffix must repair the parse. This prevents misreporting bad
    // expressions or malformed earlier statements as missing closing tokens.
    let mut completed = source.to_owned();
    if print {
        completed.push_str(" }}");
    }
    for frame in blocks.iter().rev() {
        write!(completed, "{{% {} %}}", frame.close).ok()?;
    }
    parse(
        &completed,
        "<string>",
        Default::default(),
        Default::default(),
    )
    .ok()?;
    Some(issue)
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
