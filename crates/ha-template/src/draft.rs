//! Side effect free validation of a Home Assistant template draft.

use minijinja::machinery::{ast, parse};
use minijinja::ErrorKind;
use thiserror::Error;

mod catalog;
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
    match parse(source, "<string>", Default::default(), Default::default()) {
        Ok(tree) => Frame::Required.statement(&tree),
        Err(error) => {
            if error.kind() == ErrorKind::SyntaxError {
                if let Some(issue) = syntax::incomplete(source) {
                    return Err(DraftValidationError::Invalid(issue.to_string()));
                }
            }
            Err(DraftValidationError::Unsupported(format!(
                "unmapped template syntax diagnostic: {error}"
            )))
        }
    }
}

enum Namespace {
    Filter,
    Test,
}

#[derive(Clone, Copy)]
enum Frame {
    Required,
    Deferred,
}

impl Frame {
    fn reference(self, namespace: Namespace, name: &str) -> Result<(), DraftValidationError> {
        let (kind, names) = match namespace {
            Namespace::Filter => ("filter", catalog::FILTERS),
            Namespace::Test => ("test", catalog::TESTS),
        };
        if matches!(self, Self::Deferred) || names.binary_search(&name).is_ok() {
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
        match node {
            Stmt::AutoEscape(node) => {
                let frame = Self::Required;
                frame.expression(&node.enabled)?;
                frame.statements(&node.body)
            }
            Stmt::Block(_)
            | Stmt::Import(_)
            | Stmt::FromImport(_)
            | Stmt::Extends(_)
            | Stmt::Include(_) => Err(DraftValidationError::Unsupported(
                "template inheritance, include or import".into(),
            )),
            Stmt::CallBlock(_) | Stmt::Macro(_) => Err(DraftValidationError::Unsupported(
                "template macro or call block".into(),
            )),
            Stmt::Do(node) => self.call(&node.call),
            Stmt::EmitExpr(node) => self.expression(&node.expr),
            Stmt::EmitRaw(_) => Ok(()),
            Stmt::FilterBlock(node) => {
                let frame = Self::Required;
                frame.statements(&node.body)?;
                frame.expression(&node.filter)
            }
            Stmt::ForLoop(node) => {
                self.expression(&node.iter)?;
                // Loops create fresh compiler frames even inside an if.
                let frame = Self::Required;
                frame.expressions(&node.filter_expr)?;
                frame.statements(&node.body)?;
                frame.statements(&node.else_body)
            }
            Stmt::IfCond(node) => {
                let frame = Self::Deferred;
                frame.expression(&node.expr)?;
                frame.statements(&node.true_body)?;
                frame.statements(&node.false_body)
            }
            Stmt::Set(node) => self.expression(&node.expr),
            Stmt::SetBlock(node) => {
                let frame = Self::Required;
                frame.statements(&node.body)?;
                frame.expressions(&node.filter)
            }
            Stmt::Template(node) => self.statements(&node.children),
            Stmt::WithBlock(node) => {
                self.expressions(node.assignments.iter().map(|(_, value)| value))?;
                Self::Required.statements(&node.body)
            }
        }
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
            Expr::BinOp(node) => {
                self.expression(&node.left)?;
                // Jinja can drop a boolean arm before resolving its references.
                // Only use syntactically known truth; never evaluate a lookup.
                match (node.op, literal_truth(&node.left)) {
                    (ast::BinOpKind::ScAnd, Some(false)) | (ast::BinOpKind::ScOr, Some(true)) => {
                        Ok(())
                    }
                    _ => self.expression(&node.right),
                }
            }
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
            Expr::IfExpr(node) => Self::Deferred.expressions(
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

    fn call(self, call: &ast::Call<'_>) -> Result<(), DraftValidationError> {
        self.expression(&call.expr)?;
        self.arguments(&call.args)
    }

    fn arguments(self, args: &[ast::CallArg<'_>]) -> Result<(), DraftValidationError> {
        use ast::CallArg;
        self.expressions(args.iter().map(|arg| match arg {
            CallArg::Pos(expr)
            | CallArg::Kwarg(_, expr)
            | CallArg::PosSplat(expr)
            | CallArg::KwargSplat(expr) => expr,
        }))
    }
}

fn literal_truth(node: &ast::Expr<'_>) -> Option<bool> {
    match node {
        ast::Expr::Const(value) => Some(value.value.is_true()),
        ast::Expr::UnaryOp(node) if matches!(node.op, ast::UnaryOpKind::Not) => {
            literal_truth(&node.expr).map(|truth| !truth)
        }
        _ => None,
    }
}
