//! Side effect free validation of a Home Assistant template draft.

use minijinja::machinery::{ast, Span};
use thiserror::Error;

use self::constant::{truth, Unfolded};

mod catalog;
mod constant;
mod syntax;

#[derive(Debug, PartialEq, Eq, Error)]
pub enum DraftValidationError {
    /// The stock template compiler diagnoses this input.
    #[error("{0}")]
    Invalid(String),
    /// The Rust draft validator cannot establish this form or diagnostic.
    #[error("{0}")]
    Unsupported(String),
}

/// Check template grammar and compile-time filter and test references.
///
/// This leaves runtime lookups, including function calls, unresolved. It never
/// renders, instantiates a rendering environment, or loads other templates.
pub fn validate_draft(source: &str) -> Result<(), DraftValidationError> {
    let parsed = syntax::parse(source, "<string>", Default::default(), Default::default())
        .map_err(|error| syntax::parse_error(source, &error))?;
    syntax::check_number_tokens(parsed.source)?;
    // The public draft entry bounds syntax before parsing. Check call grammar
    // on the whole AST before compiler checks can skip a branch.
    let walk = Walk {
        frame: Frame::CallSyntax,
        source: parsed.source,
    };
    walk.statement(&parsed.tree)?;
    Walk {
        frame: Frame::Required,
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
}

#[derive(Clone, Copy)]
struct Walk<'a> {
    frame: Frame,
    source: &'a str,
}

impl Walk<'_> {
    fn with_frame(self, frame: Frame) -> Self {
        if matches!(self.frame, Frame::CallSyntax) {
            self
        } else {
            Self { frame, ..self }
        }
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
                let frame = self.with_frame(Frame::Required);
                frame.expression(&node.enabled)?;
                frame.statements(&node.body)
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
                let frame = self.with_frame(Frame::Required);
                frame.statements(&node.body)?;
                frame.expression(&node.filter)
            }
            Stmt::ForLoop(node) => {
                self.expression(&node.iter)?;
                // Loops create fresh compiler frames even inside an if.
                let frame = self.with_frame(Frame::Required);
                frame.expressions(&node.filter_expr)?;
                frame.statements(&node.body)?;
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
                    assignment_target(&node.target, self.source, node.span(), false)?;
                }
                self.expression(&node.expr)
            }
            Stmt::SetBlock(node) => {
                if !matches!(self.frame, Frame::CallSyntax) {
                    assignment_target(&node.target, self.source, node.span(), false)?;
                }
                let frame = self.with_frame(Frame::Required);
                frame.statements(&node.body)?;
                frame.expressions(&node.filter)
            }
            Stmt::Template(node) => self.statements(&node.children),
            Stmt::WithBlock(node) => {
                self.expressions(node.assignments.iter().map(|(_, value)| value))?;
                self.with_frame(Frame::Required).statements(&node.body)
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
                self.expression(&node.expr)?;
                self.expressions(node.ops.iter().map(|op| &op.expr))
            }
            Expr::Const(_) | Expr::Var(_) => Ok(()),
            Expr::Filter(node) => {
                self.reference(Namespace::Filter, node.name)?;
                self.expressions(&node.expr)?;
                self.arguments(&node.args)
            }
            Expr::GetAttr(node) => self.expression(&node.expr),
            Expr::GetItem(node) => self.expressions([&node.expr, &node.subscript_expr]),
            Expr::IfExpr(node) => self.with_frame(Frame::Deferred).expressions(
                [&node.true_expr, &node.test_expr]
                    .into_iter()
                    .chain(&node.false_expr),
            ),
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
                self.arguments(&node.args)
            }
            Expr::UnaryOp(node) => self.expression(&node.expr),
        }
    }

    fn binary(self, node: &ast::BinOp<'_>) -> Result<(), DraftValidationError> {
        if matches!(self.frame, Frame::CallSyntax) {
            return self.expressions([&node.left, &node.right]);
        }
        let short_circuit = match node.op {
            ast::BinOpKind::ScAnd => false,
            ast::BinOpKind::ScOr => true,
            _ => return self.expressions([&node.left, &node.right]),
        };
        let left = truth(&node.left, self.source);
        if left == Ok(short_circuit) {
            return Ok(());
        }
        if left.is_err() {
            self.expression(&node.left)?;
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

    fn call(self, call: &ast::Call<'_>) -> Result<(), DraftValidationError> {
        self.expression(&call.expr)?;
        self.arguments(&call.args)
    }

    fn arguments(self, args: &[ast::CallArg<'_>]) -> Result<(), DraftValidationError> {
        use ast::CallArg;
        if matches!(self.frame, Frame::CallSyntax) {
            syntax::check_call_arguments(args)?;
        }
        self.expressions(args.iter().map(|arg| match arg {
            CallArg::Pos(expr)
            | CallArg::Kwarg(_, expr)
            | CallArg::PosSplat(expr)
            | CallArg::KwargSplat(expr) => expr,
        }))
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
