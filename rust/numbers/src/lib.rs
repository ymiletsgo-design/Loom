#![forbid(unsafe_code)]

use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Number {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Double(f64),
}

use Number::{Bool, Double, Int, Null};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Coalesce,
}

impl BinaryOp {
    pub const ALL: [Self; 14] = {
        use BinaryOp::*;
        [Add, Sub, Mul, Div, Mod, Eq, Ne, Lt, Le, Gt, Ge, And, Or, Coalesce]
    };

    #[inline]
    pub fn accepts(self, order: Option<Ordering>) -> bool {
        order.is_some_and(|order| match self {
            Self::Lt => order.is_lt(),
            Self::Le => order.is_le(),
            Self::Gt => order.is_gt(),
            Self::Ge => order.is_ge(),
            _ => false,
        })
    }
}

impl Number {
    #[inline]
    fn double(self) -> Option<f64> {
        match self {
            Null => None,
            Bool(b) => Some(f64::from(u8::from(b))),
            Int(i) => Some(i as f64),
            Double(d) => Some(d),
        }
    }

    #[inline]
    fn truth(self) -> bool {
        self.double().is_some_and(|d| d != 0.0)
    }
}

#[inline]
pub fn exact(d: f64) -> Option<i64> {
    (d.trunc() == d && (-9223372036854775808.0..9223372036854775808.0).contains(&d)).then_some(d as i64)
}

#[inline]
fn whole(d: f64) -> Number {
    if d.abs() < 9.2e18 { Int(d as i64) } else { Double(d) }
}

#[inline]
pub fn equal(a: Number, b: Number) -> bool {
    match (a, b) {
        (Int(i), Double(d)) | (Double(d), Int(i)) => exact(d) == Some(i),
        _ => a == b,
    }
}

#[inline]
pub fn order(a: Number, b: Number) -> Option<Ordering> {
    match (a, b) {
        (Int(x), Int(y)) => Some(x.cmp(&y)),
        (Int(i), Double(d)) => Some(mixed_order(i, d)),
        (Double(d), Int(i)) => Some(mixed_order(i, d).reverse()),
        _ => Some(a.double()?.partial_cmp(&b.double()?).unwrap_or(Ordering::Equal)),
    }
}

#[inline]
fn mixed_order(i: i64, d: f64) -> Ordering {
    let rounded = i as f64;
    if rounded != d {
        return rounded.partial_cmp(&d).unwrap_or(Ordering::Equal);
    }
    exact(d).map_or(Ordering::Less, |exact| i.cmp(&exact))
}

#[inline]
pub fn negated(a: Number) -> Number {
    match a {
        Int(i) if i != i64::MIN => Int(-i),
        _ => Double(-a.double().unwrap_or(0.0)),
    }
}

#[inline]
pub fn binary(op: BinaryOp, a: Number, b: Number) -> Number {
    match (a, b) {
        (Int(x), Int(y)) => integers(op, x, y),
        (Double(x), Double(y)) => doubles(op, x, y),
        _ => mixed(op, a, b),
    }
}

#[inline]
pub fn integers(op: BinaryOp, x: i64, y: i64) -> Number {
    use BinaryOp::*;
    let exact = match op {
        Add => x.checked_add(y),
        Sub => x.checked_sub(y),
        Mul => x.checked_mul(y),
        Div if x.checked_rem(y) == Some(0) => Some(x / y),
        Div => None,
        Mod => return x.checked_rem(y).map_or(Null, Int),
        Eq => return Bool(x == y),
        Ne => return Bool(x != y),
        Lt => return Bool(x < y),
        Le => return Bool(x <= y),
        Gt => return Bool(x > y),
        Ge => return Bool(x >= y),
        And => return Int(if x != 0 { y } else { x }),
        Or => return Int(if x != 0 { x } else { y }),
        Coalesce => return Int(x),
    };
    exact.map_or_else(|| doubles(op, x as f64, y as f64), Int)
}

#[inline]
pub fn doubles(op: BinaryOp, x: f64, y: f64) -> Number {
    use BinaryOp::*;
    match op {
        Add => Double(x + y),
        Sub => Double(x - y),
        Mul => Double(x * y),
        Div if y != 0.0 => Double(x / y),
        Mod if y != 0.0 => Double(x % y),
        Div | Mod => Null,
        Eq => Bool(x == y),
        Ne => Bool(x != y),
        Lt => Bool(x < y),
        Le => Bool(x.partial_cmp(&y) != Some(Ordering::Greater)),
        Gt => Bool(x > y),
        Ge => Bool(x.partial_cmp(&y) != Some(Ordering::Less)),
        And => Double(if x != 0.0 { y } else { x }),
        Or => Double(if x != 0.0 { x } else { y }),
        Coalesce => Double(x),
    }
}

#[inline]
fn mixed(op: BinaryOp, a: Number, b: Number) -> Number {
    use BinaryOp::*;
    match op {
        And if a.truth() => b,
        Or if !a.truth() => b,
        Coalesce if a == Null => b,
        And | Or | Coalesce => a,
        Eq => Bool(equal(a, b)),
        Ne => Bool(!equal(a, b)),
        Lt | Le | Gt | Ge => Bool(op.accepts(order(a, b))),
        Add | Sub | Mul | Div | Mod => match (a.double(), b.double()) {
            (Some(x), Some(y)) => doubles(op, x, y),
            _ => Null,
        },
    }
}

#[inline]
pub fn abs(a: Number) -> Number {
    match a {
        Int(i) if i != i64::MIN => Int(i.abs()),
        _ => real(a, f64::abs),
    }
}

#[inline]
pub fn round(a: Number) -> Number {
    rounded(a, f64::round)
}

#[inline]
pub fn floor(a: Number) -> Number {
    rounded(a, f64::floor)
}

#[inline]
pub fn ceil(a: Number) -> Number {
    rounded(a, f64::ceil)
}

#[inline]
pub fn sin(a: Number) -> Number {
    real(a, f64::sin)
}

#[inline]
pub fn cos(a: Number) -> Number {
    real(a, f64::cos)
}

#[inline]
pub fn tan(a: Number) -> Number {
    real(a, f64::tan)
}

#[inline]
pub fn atan2(a: Number, b: Number) -> Number {
    match (a.double(), b.double()) {
        (Some(y), Some(x)) => Double(y.atan2(x)),
        _ => Null,
    }
}

#[inline]
pub fn sqrt(a: Number) -> Number {
    match a.double() {
        Some(x) if x >= 0.0 => Double(x.sqrt()),
        _ => Null,
    }
}

#[inline]
pub fn pow(a: Number, b: Number) -> Number {
    if let (Int(base), Int(exponent)) = (a, b)
        && let Some(power) = integer_power(base, exponent)
    {
        return Int(power);
    }
    match (a.double(), b.double()) {
        (Some(x), Some(y)) => Some(x.powf(y)).filter(|d| d.is_finite()).map_or(Null, Double),
        _ => Null,
    }
}

#[inline]
fn real(a: Number, function: impl Fn(f64) -> f64) -> Number {
    a.double().map_or(Null, |x| Double(function(x)))
}

#[inline]
fn rounded(a: Number, function: impl Fn(f64) -> f64) -> Number {
    match a {
        Int(_) => a,
        _ => a.double().map_or(Null, |x| whole(function(x))),
    }
}

#[inline]
fn integer_power(base: i64, exponent: i64) -> Option<i64> {
    match (base, u32::try_from(exponent)) {
        (_, Ok(exponent)) => base.checked_pow(exponent),
        (0 | 1, Err(_)) if exponent > 0 => Some(base),
        (-1, Err(_)) if exponent > 0 => Some(if exponent % 2 == 0 { 1 } else { -1 }),
        _ => None,
    }
}

mod format;
pub use format::description;
