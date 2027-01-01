//! Prove truth only for constant forms shared by the stock compiler.

use minijinja::machinery::ast::{self, BinOpKind, CompareOpKind, Expr, UnaryOpKind};
use minijinja::value::ValueKind;
use std::cmp::Ordering;

use super::number::stock_float_spelling;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unfolded {
    Runtime,
    Unproven,
}

pub(super) fn truth(node: &Expr<'_>, source: &str) -> Result<bool, Unfolded> {
    match node {
        Expr::BinOp(node) => binary(node, source),
        Expr::Call(_) | Expr::Var(_) => Err(Unfolded::Runtime),
        Expr::Compare(node) => comparison(node, source),
        Expr::Const(node) => {
            verify_float(node, source)?;
            Ok(node.value.is_true())
        }
        Expr::GetAttr(node) => lookup([&node.expr], source),
        Expr::GetItem(node) => lookup([&node.expr, &node.subscript_expr], source),
        Expr::List(node) => {
            // A nonempty list cannot be folded if a member needs runtime data.
            for item in &node.items {
                truth(item, source)?;
            }
            Ok(!node.items.is_empty())
        }
        Expr::Map(node) if node.keys.is_empty() => Ok(false),
        Expr::UnaryOp(node) if matches!(node.op, UnaryOpKind::Not) => {
            truth(&node.expr, source).map(|value| !value)
        }
        _ => Err(Unfolded::Unproven),
    }
}

fn lookup<'a, 'source: 'a, T>(
    inputs: impl IntoIterator<Item = &'a Expr<'source>>,
    source: &str,
) -> Result<T, Unfolded> {
    if inputs
        .into_iter()
        .any(|input| truth(input, source) == Err(Unfolded::Runtime))
    {
        Err(Unfolded::Runtime)
    } else {
        Err(Unfolded::Unproven)
    }
}

fn binary(node: &ast::BinOp<'_>, source: &str) -> Result<bool, Unfolded> {
    if matches!(node.op, BinOpKind::ScAnd | BinOpKind::ScOr) {
        let left = truth(&node.left, source)?;
        return if left == matches!(node.op, BinOpKind::ScOr) {
            Ok(left)
        } else {
            truth(&node.right, source)
        };
    }
    let op = match node.op {
        BinOpKind::Add | BinOpKind::Sub | BinOpKind::Mul => {
            return integer_arithmetic(node, source).map(|value| value != 0);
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
        scalar(&node.left, source)?,
        op,
        scalar(&node.right, source)?,
    )
}

pub(super) fn comparison(node: &ast::Compare<'_>, source: &str) -> Result<bool, Unfolded> {
    let mut left = scalar(&node.expr, source)?;
    for op in &node.ops {
        let right = scalar(&op.expr, source)?;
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

fn scalar<'a>(node: &'a Expr<'_>, source: &str) -> Result<Scalar<'a>, Unfolded> {
    let value = match node {
        Expr::BinOp(node) => return integer_arithmetic(node, source).map(Scalar::Integer),
        Expr::Call(_) | Expr::Var(_) => return Err(Unfolded::Runtime),
        Expr::Const(node) => {
            verify_float(node, source)?;
            &node.value
        }
        Expr::GetAttr(node) => return lookup([&node.expr], source),
        Expr::GetItem(node) => return lookup([&node.expr, &node.subscript_expr], source),
        Expr::UnaryOp(node) if matches!(node.op, UnaryOpKind::Neg) => {
            return negate(scalar(&node.expr, source)?);
        }
        _ => return Err(Unfolded::Unproven),
    };
    match value.kind() {
        ValueKind::Number if !value.is_integer() => f64::try_from(value.clone())
            .map(Scalar::Float)
            .map_err(|_| Unfolded::Unproven),
        ValueKind::Number | ValueKind::Bool => i128::try_from(value.clone())
            .map(Scalar::Integer)
            .map_err(|_| Unfolded::Unproven),
        ValueKind::String => value.as_str().map(Scalar::String).ok_or(Unfolded::Unproven),
        ValueKind::None => Ok(Scalar::None),
        _ => Err(Unfolded::Unproven),
    }
}

fn verify_float(node: &ast::Spanned<ast::Const>, source: &str) -> Result<(), Unfolded> {
    if node.value.kind() == ValueKind::Number
        && !node.value.is_integer()
        && !stock_float_spelling(source, node.span())
    {
        return Err(Unfolded::Unproven);
    }
    Ok(())
}

fn integer_arithmetic(node: &ast::BinOp<'_>, source: &str) -> Result<i128, Unfolded> {
    // Stock uses arbitrary precision integers. Only prove the result when
    // both operands and the result are exact in the bounded integer domain.
    let op = match node.op {
        BinOpKind::Add => i128::checked_add,
        BinOpKind::Mul => i128::checked_mul,
        BinOpKind::Sub => i128::checked_sub,
        _ => return Err(Unfolded::Unproven),
    };
    let (Scalar::Integer(left), Scalar::Integer(right)) =
        (scalar(&node.left, source)?, scalar(&node.right, source)?)
    else {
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
