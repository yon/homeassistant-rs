//! Side effect free validation of a Home Assistant template draft.

use minijinja::machinery::{ast, Span, Token};
use minijinja::value::ValueKind;
use thiserror::Error;

use self::constant::{truth, Unfolded};

mod catalog;
mod constant;
mod keywords;
mod number;
mod source_grammar;
pub(crate) mod string;
mod syntax;

#[derive(Debug, PartialEq, Eq, Error)]
pub enum DraftValidationError {
    /// Stock rejects the template and can try another schema alternative.
    #[error("{0}")]
    Invalid(String),
    /// A stock compiler failure that escapes schema alternatives.
    #[error("{0}")]
    Compiler(String),
    /// The Rust draft validator cannot establish this form or diagnostic.
    #[error("{0}")]
    Unsupported(String),
}

pub(crate) type LexToken<'s> = Result<(Token<'s>, Span), minijinja::Error>;

pub(crate) enum StringIssue {
    Lexer(DraftValidationError),
    Stock(DraftValidationError),
}

fn competing_syntax() -> DraftValidationError {
    DraftValidationError::Unsupported("template string escape with competing syntax errors".into())
}

/// Check template grammar and the supported compile-time decisions.
///
/// This leaves runtime lookups, including function calls, unresolved. It never
/// renders, instantiates a rendering environment, or loads other templates.
pub(crate) fn validate_draft(
    source: &str,
    strings: string::Strings<'_>,
    tokens: Vec<LexToken<'_>>,
    string_issue: Option<StringIssue>,
) -> Result<(), DraftValidationError> {
    let constants = constant::Constants { source, strings };
    let walk = Walk {
        frame: Frame::CallSyntax,
        constants: &constants,
        grammar_source: source,
        loop_body: false,
    };
    let parsed = match syntax::parse(source, "<string>", Default::default(), Default::default()) {
        Ok(parsed) => parsed,
        Err(error) => {
            return Err(match string_issue {
                Some(StringIssue::Lexer(issue))
                    if error.kind() == minijinja::ErrorKind::BadEscape =>
                {
                    issue
                }
                Some(_) => competing_syntax(),
                None => syntax::parse_error(source, &error, &tokens, |parsed, original| {
                    let count = if original.len() == source.len() {
                        tokens.len()
                    } else {
                        tokens.partition_point(|token| {
                            matches!(token, Ok((_, span)) if (span.start_offset as usize) < original.len())
                        })
                    };
                    number::check(original, &tokens[..count])?;
                    Walk {
                        grammar_source: parsed.source,
                        ..walk
                    }
                    .statement(&parsed.tree)
                }),
            })
        }
    };
    if let Err(error) = number::check(parsed.source, &tokens) {
        return Err(if string_issue.is_some() {
            competing_syntax()
        } else {
            error
        });
    }
    if let Some(StringIssue::Stock(issue) | StringIssue::Lexer(issue)) = string_issue {
        return Err(issue);
    }
    // The public draft entry bounds syntax before parsing. Check source grammar
    // on the whole AST before compiler checks can skip a branch.
    walk.statement(&parsed.tree)?;
    Walk {
        frame: Frame::Required,
        ..walk
    }
    .statement(&parsed.tree)?;
    // Only the calls that reach code generation can raise Python SyntaxError.
    Walk {
        frame: Frame::Keywords { uncertain: false },
        ..walk
    }
    .statement(&parsed.tree)
}

enum Namespace {
    Filter,
    Test,
}

#[derive(Clone, Copy)]
enum Frame {
    CallSyntax,
    Required,
    Deferred,
    Keywords { uncertain: bool },
}

#[derive(Clone, Copy)]
struct Walk<'a> {
    frame: Frame,
    constants: &'a constant::Constants<'a>,
    grammar_source: &'a str,
    loop_body: bool,
}

impl Walk<'_> {
    fn with_frame(self, frame: Frame) -> Self {
        if matches!(self.frame, Frame::CallSyntax | Frame::Keywords { .. }) {
            self
        } else {
            Self { frame, ..self }
        }
    }

    fn uncertain_emission(self) -> Self {
        Self {
            frame: Frame::Keywords { uncertain: true },
            ..self
        }
    }

    fn compiler_scope(self, loop_body: bool) -> Self {
        Self { loop_body, ..self }
    }

    fn reference(self, namespace: Namespace, name: &str) -> Result<(), DraftValidationError> {
        if !matches!(self.frame, Frame::Required) {
            return Ok(());
        }
        let (kind, names) = match namespace {
            Namespace::Filter => ("filter", catalog::FILTERS),
            Namespace::Test => ("test", catalog::TESTS),
        };
        if names.binary_search(&name).is_ok() {
            return Ok(());
        }
        Err(DraftValidationError::Invalid(format!(
            "invalid template (TemplateAssertionError: No {kind} named '{name}'.)"
        )))
    }

    fn statements(self, nodes: &[ast::Stmt<'_>]) -> Result<(), DraftValidationError> {
        nodes.iter().try_for_each(|node| self.statement(node))
    }

    fn statement(self, node: &ast::Stmt<'_>) -> Result<(), DraftValidationError> {
        use ast::Stmt;
        const INHERITANCE: &str = "template inheritance, include or import";
        const MACRO: &str = "template macro or call block";
        match node {
            Stmt::AutoEscape(node) => {
                let frame = self.with_frame(Frame::Required).compiler_scope(false);
                frame.expression(&node.enabled)?;
                if matches!(frame.frame, Frame::Keywords { .. })
                    && truth(&node.enabled, self.constants).is_err()
                {
                    // A dynamic evaluation context changes where stock can fold.
                    frame.uncertain_emission().statements(&node.body)
                } else {
                    frame.statements(&node.body)
                }
            }
            Stmt::Block(node) => self.syntax_only(INHERITANCE, || self.statements(&node.body)),
            Stmt::CallBlock(node) => self.syntax_only(MACRO, || {
                self.call(&node.call)?;
                self.macro_body(&node.macro_decl)
            }),
            Stmt::Do(node) => self.call(&node.call),
            Stmt::EmitExpr(node) => self.expression(&node.expr),
            Stmt::EmitRaw(_) => Ok(()),
            Stmt::Extends(node) => self.syntax_only(INHERITANCE, || self.expression(&node.name)),
            Stmt::FilterBlock(node) => {
                let frame = self.with_frame(Frame::Required).compiler_scope(false);
                frame.statements(&node.body)?;
                frame.expression(&node.filter)
            }
            Stmt::ForLoop(node) => {
                if matches!(self.frame, Frame::CallSyntax) {
                    source_grammar::loop_target(self.grammar_source, node.span(), &node.target)?;
                }
                self.expression(&node.iter)?;
                // Loops create fresh compiler frames even inside an if.
                let frame = self.with_frame(Frame::Required).compiler_scope(false);
                frame.expressions(&node.filter_expr)?;
                frame.compiler_scope(true).statements(&node.body)?;
                frame.statements(&node.else_body)
            }
            Stmt::FromImport(node) => self.syntax_only(INHERITANCE, || self.expression(&node.expr)),
            Stmt::IfCond(node) => {
                let frame = self.with_frame(Frame::Deferred);
                frame.expression(&node.expr)?;
                frame.statements(&node.true_body)?;
                frame.statements(&node.false_body)
            }
            Stmt::Import(node) => self.syntax_only(INHERITANCE, || self.expression(&node.expr)),
            Stmt::Include(node) => self.syntax_only(INHERITANCE, || self.expression(&node.name)),
            Stmt::Macro(node) => self.syntax_only(MACRO, || self.macro_body(node)),
            Stmt::Set(node) => {
                if !matches!(self.frame, Frame::CallSyntax) {
                    assignment_target(&node.target, self.constants.source, node.span(), false)?;
                }
                self.expression(&node.expr)
            }
            Stmt::SetBlock(node) => {
                if matches!(self.frame, Frame::CallSyntax) {
                    source_grammar::capture_target(self.grammar_source, node.span(), &node.target)?;
                } else {
                    assignment_target(&node.target, self.constants.source, node.span(), false)?;
                }
                let frame = self.with_frame(Frame::Required).compiler_scope(false);
                frame.statements(&node.body)?;
                frame.expressions(&node.filter)
            }
            Stmt::Template(node) => self.statements(&node.children),
            Stmt::WithBlock(node) => {
                self.expressions(node.assignments.iter().map(|(_, value)| value))?;
                self.with_frame(Frame::Required)
                    .compiler_scope(false)
                    .statements(&node.body)
            }
        }
    }

    fn syntax_only(
        self,
        feature: &str,
        visit: impl FnOnce() -> Result<(), DraftValidationError>,
    ) -> Result<(), DraftValidationError> {
        if matches!(self.frame, Frame::CallSyntax) {
            visit()
        } else {
            Err(DraftValidationError::Unsupported(feature.into()))
        }
    }

    fn macro_body(self, node: &ast::Macro<'_>) -> Result<(), DraftValidationError> {
        self.expressions(&node.defaults)?;
        self.statements(&node.body)
    }

    fn expressions<'a, 's: 'a>(
        self,
        nodes: impl IntoIterator<Item = &'a ast::Expr<'s>>,
    ) -> Result<(), DraftValidationError> {
        nodes.into_iter().try_for_each(|node| self.expression(node))
    }

    fn expression(self, node: &ast::Expr<'_>) -> Result<(), DraftValidationError> {
        use ast::Expr;
        match node {
            Expr::BinOp(node) => self.binary(node),
            Expr::Call(node) => self.call(node),
            Expr::Compare(node) => {
                let frame = if matches!(self.frame, Frame::Keywords { uncertain: false }) {
                    match constant::comparison(node, self.constants) {
                        Ok(_) => return Ok(()),
                        Err(Unfolded::Unproven) if node.ops.len() > 1 => self.uncertain_emission(),
                        Err(_) => self,
                    }
                } else {
                    self
                };
                frame.expression(&node.expr)?;
                frame.expressions(node.ops.iter().map(|op| &op.expr))
            }
            Expr::Const(node)
                if matches!(self.frame, Frame::CallSyntax)
                    && node.value.kind() == ValueKind::String
                    && self.constants.strings.get(node.span()).is_none() =>
            {
                Err(string::unverified())
            }
            Expr::Const(_) | Expr::Var(_) => Ok(()),
            Expr::Filter(node) => {
                self.reference(Namespace::Filter, node.name)?;
                self.expressions(&node.expr)?;
                self.arguments(&node.args, None, || {
                    self.filter_is_emitted(node.expr.as_ref(), &node.args)
                })
            }
            Expr::GetAttr(node) => self.expression(&node.expr),
            Expr::GetItem(node) => self.expressions([&node.expr, &node.subscript_expr]),
            Expr::IfExpr(node) => self.if_expression(node),
            Expr::List(node) => self.expressions(&node.items),
            Expr::Map(node) => self.expressions(
                node.keys
                    .iter()
                    .zip(&node.values)
                    .flat_map(|(key, value)| [key, value]),
            ),
            Expr::Slice(node) => {
                self.expression(&node.expr)?;
                self.expressions([&node.start, &node.stop, &node.step].into_iter().flatten())
            }
            Expr::Test(node) => {
                self.reference(Namespace::Test, node.name)?;
                self.expression(&node.expr)?;
                if matches!(self.frame, Frame::CallSyntax) {
                    source_grammar::test_tail(self.grammar_source, node)?;
                }
                self.arguments(&node.args, None, || {
                    self.filter_is_emitted(Some(&node.expr), &node.args)
                })
            }
            Expr::UnaryOp(node) => self.expression(&node.expr),
        }
    }

    fn binary(self, node: &ast::BinOp<'_>) -> Result<(), DraftValidationError> {
        if matches!(
            self.frame,
            Frame::CallSyntax | Frame::Keywords { uncertain: true }
        ) {
            return self.expressions([&node.left, &node.right]);
        }
        let short_circuit = match node.op {
            ast::BinOpKind::ScAnd => false,
            ast::BinOpKind::ScOr => true,
            _ => return self.expressions([&node.left, &node.right]),
        };
        let left = truth(&node.left, self.constants);
        if left == Ok(short_circuit) {
            return Ok(());
        }
        if left.is_err() {
            self.expression(&node.left)?;
        }
        if left == Err(Unfolded::Unproven) && matches!(self.frame, Frame::Keywords { .. }) {
            return self.uncertain_emission().expression(&node.right);
        }
        let right = self.expression(&node.right);
        if left == Err(Unfolded::Unproven) && matches!(right, Err(DraftValidationError::Invalid(_)))
        {
            return Err(DraftValidationError::Unsupported(
                "compile-time short circuit depends on an unverified constant form".into(),
            ));
        }
        right
    }

    fn if_expression(self, node: &ast::IfExpr<'_>) -> Result<(), DraftValidationError> {
        let mut frame = self.with_frame(Frame::Deferred);
        if matches!(self.frame, Frame::Keywords { uncertain: false }) {
            let value = match truth(&node.test_expr, self.constants) {
                Ok(true) => truth(&node.true_expr, self.constants),
                Ok(false) => node
                    .false_expr
                    .as_ref()
                    .map_or(Err(Unfolded::Runtime), |expr| truth(expr, self.constants)),
                Err(reason) => Err(reason),
            };
            match value {
                Ok(_) => return Ok(()),
                Err(Unfolded::Unproven) => frame = frame.uncertain_emission(),
                Err(Unfolded::Runtime) => {}
            }
        }
        frame.expressions(
            [&node.true_expr, &node.test_expr]
                .into_iter()
                .chain(&node.false_expr),
        )
    }

    fn filter_is_emitted(self, input: Option<&ast::Expr<'_>>, args: &[ast::CallArg<'_>]) -> bool {
        // Stock may evaluate a filter or test with constant inputs. Do not run
        // it here or guess whether the optimizer can compute the result.
        input.map_or(true, |expr| {
            truth(expr, self.constants) == Err(Unfolded::Runtime)
        }) || args
            .iter()
            .any(|arg| truth(arg_expression(arg), self.constants) == Err(Unfolded::Runtime))
    }

    fn call(self, call: &ast::Call<'_>) -> Result<(), DraftValidationError> {
        self.expression(&call.expr)?;
        // Stock emits an additional keyword on calls in the loop frame.
        self.arguments(&call.args, self.loop_body.then_some("_loop_vars"), || true)
    }

    fn arguments(
        self,
        args: &[ast::CallArg<'_>],
        implicit_name: Option<&'static str>,
        definitely_emitted: impl FnOnce() -> bool,
    ) -> Result<(), DraftValidationError> {
        match self.frame {
            Frame::CallSyntax => syntax::check_call_arguments(args)?,
            Frame::Keywords { uncertain } => {
                keywords::check(args, implicit_name, || !uncertain && definitely_emitted())?;
            }
            Frame::Required | Frame::Deferred => {}
        }
        self.expressions(args.iter().map(arg_expression))
    }
}

fn arg_expression<'a, 's>(arg: &'a ast::CallArg<'s>) -> &'a ast::Expr<'s> {
    use ast::CallArg;
    match arg {
        CallArg::Pos(expr)
        | CallArg::Kwarg(_, expr)
        | CallArg::PosSplat(expr)
        | CallArg::KwargSplat(expr) => expr,
    }
}

fn assignment_target(
    target: &ast::Expr<'_>,
    source: &str,
    statement: Span,
    tuple_member: bool,
) -> Result<(), DraftValidationError> {
    use ast::Expr;
    match target {
        Expr::GetAttr(attr) => {
            let mut base = &attr.expr;
            while let Expr::GetAttr(parent) = base {
                base = &parent.expr;
            }
            // Inside parentheses stock parses an expression, not a namespace
            // target. Only a standalone attribute proves the target diagnostic.
            let grouped = syntax::grouped_target(source, statement, base.span());
            if grouped == Some(true) && !tuple_member {
                Err(DraftValidationError::Invalid(
                    "invalid template (TemplateSyntaxError: can't assign to 'getattr')".into(),
                ))
            } else if grouped != Some(false) {
                Err(DraftValidationError::Unsupported(
                    "grouped namespace assignment target".into(),
                ))
            } else if matches!(attr.expr, Expr::Var(_)) {
                Ok(())
            } else {
                Err(DraftValidationError::Invalid(
                    "invalid template (TemplateSyntaxError: expected token 'end of statement block', got '.')".into(),
                ))
            }
        }
        Expr::List(list) => list
            .items
            .iter()
            .try_for_each(|item| assignment_target(item, source, statement, true)),
        Expr::Var(_) => Ok(()),
        _ => Err(DraftValidationError::Unsupported(
            "unverified assignment target".into(),
        )),
    }
}
