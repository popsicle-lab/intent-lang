//! Clauses compiled against slots and evaluated on concrete values.

use std::collections::BTreeMap;

use intent_lang_syntax::ast::*;

use crate::analysis::expr_to_text;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Text(String),
    /// An enum value under its resolved name.
    Variant(String),
}

/// Slot types: what a leaf field can hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    Bool,
    Int,
    Text,
    /// Resolved enum name.
    Enum(String),
}

#[derive(Debug, Clone)]
pub enum Code {
    Const(Value),
    Pre(usize),
    Post(usize),
    Not(Box<Code>),
    Neg(Box<Code>),
    Bin(Box<Code>, BinOp, Box<Code>),
    Ite(Box<Code>, Box<Code>, Box<Code>),
}

/// Leaf paths of an operation's parameters → slots.
pub type Slots = BTreeMap<String, usize>;

/// The part of the language that can be executed.
pub fn compile(
    e: &Spanned<Expr>,
    slots: &Slots,
    variants: &dyn Fn(&str) -> bool,
) -> Result<Code, String> {
    let rec = |x: &Spanned<Expr>| compile(x, slots, variants).map(Box::new);
    let path = |x: &Spanned<Expr>| {
        let text = expr_to_text(x);
        let found = slots.get(&text).copied();
        found.ok_or_else(|| format!("`{text}` is not a field of a parameter with a simple type"))
    };
    Ok(match &e.node {
        Expr::IntLit(n) => Code::Const(Value::Int(*n)),
        Expr::BoolLit(b) => Code::Const(Value::Bool(*b)),
        Expr::StringLit(s) => Code::Const(Value::Text(s.clone())),
        Expr::Ident(n) if !slots.contains_key(n) && variants(n) => {
            Code::Const(Value::Variant(n.clone()))
        }
        Expr::Ident(_) | Expr::FieldAccess(..) => Code::Pre(path(e)?),
        Expr::Prime(inner) => Code::Post(path(inner)?),
        Expr::Paren(inner) => compile(inner, slots, variants)?,
        Expr::UnaryOp(UnaryOp::Not, x) => Code::Not(rec(x)?),
        Expr::UnaryOp(UnaryOp::Neg, x) => Code::Neg(rec(x)?),
        Expr::BinOp(l, op, r) => Code::Bin(rec(l)?, *op, rec(r)?),
        Expr::IfThenElse(c, t, f) => Code::Ite(rec(c)?, rec(t)?, rec(f)?),
        Expr::Forall(..) | Expr::Exists(..) => return Err("a quantifier".to_string()),
        Expr::Call(name, _) => return Err(format!("a call of `{name}`")),
        Expr::Index(..) => return Err("an indexed collection".to_string()),
    })
}

/// The values an operation runs on. `post` is `None` where the outcome is
/// not settled yet.
pub struct Env<'a> {
    pub pre: &'a [Value],
    pub post: &'a [Option<Value>],
}

impl Code {
    /// `Ok(None)` when it depends on something not settled yet.
    pub fn eval(&self, env: &Env) -> Result<Option<Value>, String> {
        Ok(match self {
            Code::Const(v) => Some(v.clone()),
            Code::Pre(s) => Some(env.pre[*s].clone()),
            Code::Post(s) => env.post[*s].clone(),
            Code::Not(x) => match x.eval(env)? {
                Some(Value::Bool(b)) => Some(Value::Bool(!b)),
                None => None,
                Some(v) => return Err(format!("`!` on {v:?}")),
            },
            Code::Neg(x) => match x.eval(env)? {
                Some(Value::Int(n)) => Some(Value::Int(n.checked_neg().ok_or(OVERFLOW)?)),
                None => None,
                Some(v) => return Err(format!("`-` on {v:?}")),
            },
            Code::Ite(c, t, f) => match c.eval(env)? {
                Some(Value::Bool(true)) => t.eval(env)?,
                Some(Value::Bool(false)) => f.eval(env)?,
                _ => None,
            },
            Code::Bin(l, op, r) => {
                let l = l.eval(env)?;
                let bool_of = |v: &Option<Value>| match v {
                    Some(Value::Bool(b)) => Some(*b),
                    _ => None,
                };
                // One side can settle a connective, and guards the other
                // (`n != 0 && k / n > 1`).
                match (op, bool_of(&l)) {
                    (BinOp::And, Some(false)) => return Ok(Some(Value::Bool(false))),
                    (BinOp::Or, Some(true)) | (BinOp::Implies, Some(false)) => {
                        return Ok(Some(Value::Bool(true)))
                    }
                    _ => {}
                }
                let r = r.eval(env)?;
                match (op, bool_of(&l), bool_of(&r)) {
                    (BinOp::And, _, Some(false)) => return Ok(Some(Value::Bool(false))),
                    (BinOp::Or | BinOp::Implies, _, Some(true)) => {
                        return Ok(Some(Value::Bool(true)))
                    }
                    (BinOp::And | BinOp::Or | BinOp::Implies, Some(_), Some(b)) => {
                        return Ok(Some(Value::Bool(b)))
                    }
                    (BinOp::And | BinOp::Or | BinOp::Implies, ..) => return Ok(None),
                    _ => {}
                }
                let (Some(l), Some(r)) = (l, r) else {
                    return Ok(None);
                };
                Some(binary(&l, *op, &r)?)
            }
        })
    }

    /// Evaluate where everything is settled.
    pub fn holds(&self, env: &Env) -> Result<bool, String> {
        match self.eval(env)? {
            Some(Value::Bool(b)) => Ok(b),
            v => Err(format!("a condition has the value {v:?}")),
        }
    }
}

const OVERFLOW: &str = "an integer overflow";

fn binary(l: &Value, op: BinOp, r: &Value) -> Result<Value, String> {
    let ints = || match (l, r) {
        (Value::Int(a), Value::Int(b)) => Ok((*a, *b)),
        _ => Err(format!("`{op}` on {l:?} and {r:?}")),
    };
    let number = |v: Option<i64>| v.map(Value::Int).ok_or_else(|| OVERFLOW.to_string());
    Ok(match op {
        BinOp::Eq => Value::Bool(l == r),
        BinOp::Neq => Value::Bool(l != r),
        BinOp::Lt => Value::Bool(ints()?.0 < ints()?.1),
        BinOp::Le => Value::Bool(ints()?.0 <= ints()?.1),
        BinOp::Gt => Value::Bool(ints()?.0 > ints()?.1),
        BinOp::Ge => Value::Bool(ints()?.0 >= ints()?.1),
        BinOp::Add => number(ints()?.0.checked_add(ints()?.1))?,
        BinOp::Sub => number(ints()?.0.checked_sub(ints()?.1))?,
        BinOp::Mul => number(ints()?.0.checked_mul(ints()?.1))?,
        BinOp::Div | BinOp::Mod if ints()?.1 == 0 => return Err("a division by zero".to_string()),
        // As the solver defines them.
        BinOp::Div => number(ints()?.0.checked_div_euclid(ints()?.1))?,
        BinOp::Mod => number(ints()?.0.checked_rem_euclid(ints()?.1))?,
        BinOp::And | BinOp::Or | BinOp::Implies => unreachable!("handled by the caller"),
    })
}

/// Settle every value the clauses `ensures` determine, given what is settled
/// already. Returns whether anything changed.
pub fn settle(ensures: &[Code], pre: &[Value], post: &mut [Option<Value>]) -> Result<bool, String> {
    let mut changed = false;
    for e in ensures {
        changed |= assign(e, true, pre, post)?;
    }
    Ok(changed)
}

fn assign(
    code: &Code,
    truth: bool,
    pre: &[Value],
    post: &mut [Option<Value>],
) -> Result<bool, String> {
    let known = |c: &Code, post: &[Option<Value>]| match c.eval(&Env { pre, post })? {
        Some(Value::Bool(b)) => Ok::<_, String>(Some(b)),
        _ => Ok(None),
    };
    match code {
        Code::Post(s) if post[*s].is_none() => {
            post[*s] = Some(Value::Bool(truth));
            Ok(true)
        }
        Code::Not(x) => assign(x, !truth, pre, post),
        Code::Bin(l, BinOp::And, r) if truth => {
            Ok(assign(l, true, pre, post)? | assign(r, true, pre, post)?)
        }
        Code::Bin(l, BinOp::Or, r) if !truth => {
            Ok(assign(l, false, pre, post)? | assign(r, false, pre, post)?)
        }
        Code::Bin(l, BinOp::Or, r) => match (known(l, post)?, known(r, post)?) {
            (Some(false), None) => assign(r, true, pre, post),
            (None, Some(false)) => assign(l, true, pre, post),
            _ => Ok(false),
        },
        Code::Bin(l, BinOp::Implies, r) if truth => match (known(l, post)?, known(r, post)?) {
            (Some(true), None) => assign(r, true, pre, post),
            (None, Some(false)) => assign(l, false, pre, post),
            _ => Ok(false),
        },
        Code::Ite(c, t, f) => match known(c, post)? {
            Some(true) => assign(t, truth, pre, post),
            Some(false) => assign(f, truth, pre, post),
            None => Ok(false),
        },
        Code::Bin(l, BinOp::Eq, r) if truth => {
            let mut changed = false;
            for (target, value) in [(l, r), (r, l)] {
                if let Code::Post(s) = &**target {
                    if post[*s].is_none() {
                        if let Some(v) = value.eval(&Env { pre, post })? {
                            post[*s] = Some(v);
                            changed = true;
                        }
                    }
                }
            }
            Ok(changed)
        }
        _ => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(ensure: &str) -> Vec<Option<Value>> {
        let src = format!("intent I(a: Int, b: Bool, x: Int, y: Bool) {{ ensure {ensure} }}");
        let prog = intent_lang_syntax::parse(&src).unwrap();
        let Declaration::Intent(i) = &prog.declarations[0].node else {
            panic!()
        };
        let slots: Slots = ["a", "b", "x", "y"]
            .iter()
            .enumerate()
            .map(|(i, n)| (n.to_string(), i))
            .collect();
        let code = compile(&i.clauses[0].node.expr, &slots, &|_| false).unwrap();
        let pre = [
            Value::Int(3),
            Value::Bool(true),
            Value::Int(0),
            Value::Bool(false),
        ];
        let mut post = vec![Some(pre[0].clone()), Some(pre[1].clone()), None, None];
        while settle(std::slice::from_ref(&code), &pre, &mut post).unwrap() {}
        post[2..].to_vec()
    }

    #[test]
    fn ensures_settle_what_they_determine() {
        let int = |n| Some(Value::Int(n));
        let bool = |b| Some(Value::Bool(b));
        let cases = [
            ("x' == a + 1 && y'", vec![int(4), bool(true)]),
            ("a - 1 == x' && !y'", vec![int(2), bool(false)]),
            (
                "y' == (a > 5) && x' == (if y' then 1 else 2)",
                vec![int(2), bool(false)],
            ),
            ("b ==> x' == 7", vec![int(7), None]),
            ("!b ==> x' == 7", vec![None, None]),
            ("x' == 1 || !b", vec![int(1), None]),
            ("x' > a", vec![None, None]),
            ("x' == 1 && (y' ==> x' == 2)", vec![int(1), bool(false)]),
        ];
        for (ensure, expected) in cases {
            assert_eq!(outcome(ensure), expected, "{ensure}");
        }
    }
}
