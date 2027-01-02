//! Prove truth only for constant forms shared by the stock compiler.

use minijinja::machinery::ast::{self, BinOpKind, CompareOpKind, Expr, UnaryOpKind};
use minijinja::value::ValueKind;
use std::cmp::Ordering;

use super::{number::stock_float_spelling, string::Strings};

pub(super) struct Constants<'s> {
    pub(super) source: &'s str,
    pub(super) strings: Strings<'s>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unfolded {
    Runtime,
    Unproven,
}

pub(super) fn truth(node: &Expr<'_>, constants: &Constants<'_>) -> Result<bool, Unfolded> {
    match node {
        Expr::BinOp(node) => binary(node, constants),
        Expr::Call(_) | Expr::Var(_) => Err(Unfolded::Runtime),
        Expr::Compare(node) => comparison(node, constants),
        Expr::Const(node) => {
            verify_float(node, constants)?;
            if node.value.kind() == ValueKind::String {
                return constants
                    .strings
                    .get(node.span())
                    .map(|value| !value.is_empty())
                    .ok_or(Unfolded::Unproven);
            }
            Ok(node.value.is_true())
        }
        Expr::GetAttr(node) => lookup([&node.expr], constants),
        Expr::GetItem(node) => lookup([&node.expr, &node.subscript_expr], constants),
        Expr::List(node) => {
            // A nonempty list cannot be folded if a member needs runtime data.
            for item in &node.items {
                truth(item, constants)?;
            }
            Ok(!node.items.is_empty())
        }
        Expr::Map(node) if node.keys.is_empty() => Ok(false),
        Expr::UnaryOp(node) if matches!(node.op, UnaryOpKind::Not) => {
            truth(&node.expr, constants).map(|value| !value)
        }
        _ => Err(Unfolded::Unproven),
    }
}

fn lookup<'a, 'source: 'a, T>(
    inputs: impl IntoIterator<Item = &'a Expr<'source>>,
    constants: &Constants<'_>,
) -> Result<T, Unfolded> {
    if inputs
        .into_iter()
        .any(|input| truth(input, constants) == Err(Unfolded::Runtime))
    {
        Err(Unfolded::Runtime)
    } else {
        Err(Unfolded::Unproven)
    }
}

fn binary(node: &ast::BinOp<'_>, constants: &Constants<'_>) -> Result<bool, Unfolded> {
    if matches!(node.op, BinOpKind::ScAnd | BinOpKind::ScOr) {
        let left = truth(&node.left, constants)?;
        return if left == matches!(node.op, BinOpKind::ScOr) {
            Ok(left)
        } else {
            truth(&node.right, constants)
        };
    }
    let op = match node.op {
        BinOpKind::Add | BinOpKind::Sub | BinOpKind::Mul => {
            return integer_arithmetic(node, constants).map(|value| value != 0);
        }
        BinOpKind::Eq => CompareOpKind::Eq,
        BinOpKind::Gt => CompareOpKind::Gt,
        BinOpKind::Gte => CompareOpKind::Gte,
        BinOpKind::Lt => CompareOpKind::Lt,
        BinOpKind::Lte => CompareOpKind::Lte,
        BinOpKind::Ne => CompareOpKind::Ne,
        _ => return Err(Unfolded::Unproven),
    };
    compare(
        scalar(&node.left, constants)?,
        op,
        scalar(&node.right, constants)?,
    )
}

pub(super) fn comparison(
    node: &ast::Compare<'_>,
    constants: &Constants<'_>,
) -> Result<bool, Unfolded> {
    let mut left = scalar(&node.expr, constants)?;
    for op in &node.ops {
        let right = scalar(&op.expr, constants)?;
        if !compare(left, op.op, right)? {
            return Ok(false);
        }
        left = right;
    }
    Ok(true)
}

fn compare(left: Scalar<'_>, op: CompareOpKind, right: Scalar<'_>) -> Result<bool, Unfolded> {
    let order = left.order(&right);
    Ok(match op {
        CompareOpKind::Eq => order == Some(Ordering::Equal),
        CompareOpKind::Gt => order.ok_or(Unfolded::Unproven)?.is_gt(),
        CompareOpKind::Gte => order.ok_or(Unfolded::Unproven)?.is_ge(),
        CompareOpKind::In => return Err(Unfolded::Unproven),
        CompareOpKind::Lt => order.ok_or(Unfolded::Unproven)?.is_lt(),
        CompareOpKind::Lte => order.ok_or(Unfolded::Unproven)?.is_le(),
        CompareOpKind::Ne => order != Some(Ordering::Equal),
        CompareOpKind::NotIn => return Err(Unfolded::Unproven),
    })
}

#[derive(Clone, Copy)]
enum Scalar<'a> {
    Integer(i128),
    Float(f64),
    String(&'a str),
    None,
}

impl Scalar<'_> {
    fn order(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => Some(a.cmp(b)),
            (Self::Float(a), Self::Float(b)) => a.partial_cmp(b),
            (Self::Integer(a), Self::Float(b)) => integer_float_order(*a, *b),
            (Self::Float(a), Self::Integer(b)) => {
                integer_float_order(*b, *a).map(Ordering::reverse)
            }
            (Self::String(a), Self::String(b)) => Some(a.cmp(b)),
            (Self::None, Self::None) => Some(Ordering::Equal),
            _ => None,
        }
    }
}

fn scalar<'a>(node: &Expr<'_>, constants: &'a Constants<'_>) -> Result<Scalar<'a>, Unfolded> {
    let node = match node {
        Expr::BinOp(node) => return integer_arithmetic(node, constants).map(Scalar::Integer),
        Expr::Call(_) | Expr::Var(_) => return Err(Unfolded::Runtime),
        Expr::Const(node) => {
            verify_float(node, constants)?;
            node
        }
        Expr::GetAttr(node) => return lookup([&node.expr], constants),
        Expr::GetItem(node) => return lookup([&node.expr, &node.subscript_expr], constants),
        Expr::UnaryOp(node) if matches!(node.op, UnaryOpKind::Neg) => {
            return negate(scalar(&node.expr, constants)?);
        }
        _ => return Err(Unfolded::Unproven),
    };
    let value = &node.value;
    match value.kind() {
        ValueKind::Number if !value.is_integer() => f64::try_from(value.clone())
            .map(Scalar::Float)
            .map_err(|_| Unfolded::Unproven),
        ValueKind::Number | ValueKind::Bool => i128::try_from(value.clone())
            .map(Scalar::Integer)
            .map_err(|_| Unfolded::Unproven),
        ValueKind::String => constants
            .strings
            .get(node.span())
            .map(Scalar::String)
            .ok_or(Unfolded::Unproven),
        ValueKind::None => Ok(Scalar::None),
        _ => Err(Unfolded::Unproven),
    }
}

fn verify_float(
    node: &ast::Spanned<ast::Const>,
    constants: &Constants<'_>,
) -> Result<(), Unfolded> {
    if node.value.kind() == ValueKind::Number
        && !node.value.is_integer()
        && !stock_float_spelling(constants.source, node.span())
    {
        return Err(Unfolded::Unproven);
    }
    Ok(())
}

fn integer_arithmetic(node: &ast::BinOp<'_>, constants: &Constants<'_>) -> Result<i128, Unfolded> {
    // Stock uses arbitrary precision integers. Only prove the result when
    // both operands and the result are exact in the bounded integer domain.
    let op = match node.op {
        BinOpKind::Add => i128::checked_add,
        BinOpKind::Mul => i128::checked_mul,
        BinOpKind::Sub => i128::checked_sub,
        _ => return Err(Unfolded::Unproven),
    };
    let (Scalar::Integer(left), Scalar::Integer(right)) = (
        scalar(&node.left, constants)?,
        scalar(&node.right, constants)?,
    ) else {
        return Err(Unfolded::Unproven);
    };
    op(left, right).ok_or(Unfolded::Unproven)
}

fn negate(value: Scalar<'_>) -> Result<Scalar<'_>, Unfolded> {
    match value {
        Scalar::Float(n) => Ok(Scalar::Float(-n)),
        Scalar::Integer(n) => n
            .checked_neg()
            .map(Scalar::Integer)
            .ok_or(Unfolded::Unproven),
        _ => Err(Unfolded::Unproven),
    }
}

fn integer_float_order(integer: i128, float: f64) -> Option<Ordering> {
    // Do not round the integer through f64. Cast the float only after checking
    // that its integral part fits, then use its fractional part to break ties.
    let min = i128::MIN as f64;
    if float.is_nan() {
        return None;
    }
    if float >= -min {
        return Some(Ordering::Less);
    }
    if float < min {
        return Some(Ordering::Greater);
    }
    Some(integer.cmp(&(float as i128)).then_with(|| {
        float
            .fract()
            .partial_cmp(&0.0)
            .unwrap_or(Ordering::Equal)
            .reverse()
    }))
}
