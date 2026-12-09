//! `BigInt` semantics: conversions, operators, comparison and the `BigInt` builtin's natives.
//!
//! The arithmetic itself lives in `crate::bigint`; this module is the glue that applies the
//! language rules (no mixing with numbers, `RangeError` on division by zero or an oversized
//! result, no unsigned shift, exact comparison against numbers and strings).

use super::*;
use crate::BigInt;

const MIX: &str = "Cannot mix BigInt and other types, use explicit conversions";
const TOO_BIG: &str = "Maximum BigInt size exceeded";

/// True for the operators that need two numbers or two BigInts (everything arithmetic or
/// bitwise; `+` only when neither side is a string, which the caller has already excluded).
fn is_arithmetic(op: Binary) -> bool {
    matches!(
        op,
        Binary::Add
            | Binary::Subtract
            | Binary::Multiply
            | Binary::Divide
            | Binary::Remainder
            | Binary::Exponent
            | Binary::BitAnd
            | Binary::BitOr
            | Binary::BitXor
            | Binary::LeftShift
            | Binary::RightShift
            | Binary::UnsignedRightShift
    )
}

/// Applies an arithmetic or bitwise operator to two BigInts, or rejects a BigInt mixed with
/// something else. Returns `None` when neither operand is a BigInt or `op` is not arithmetic.
pub(super) fn bigint_binary(
    op: Binary,
    left: &Value,
    right: &Value,
) -> Result<Option<Value>, Error> {
    if !is_arithmetic(op) {
        return Ok(None);
    }
    let (a, b) = match (left, right) {
        (Value::BigInt(a), Value::BigInt(b)) => (a, b),
        (Value::BigInt(_), _) | (_, Value::BigInt(_)) => return Err(Error::type_error(MIX)),
        _ => return Ok(None),
    };
    let sized = |value: Option<BigInt>| {
        value
            .map(|value| Value::BigInt(Rc::new(value)))
            .ok_or_else(|| Error::range(TOO_BIG))
    };
    let plain = |value: BigInt| Value::BigInt(Rc::new(value));
    Ok(Some(match op {
        Binary::Add => sized(a.add(b))?,
        Binary::Subtract => sized(a.subtract(b))?,
        Binary::Multiply => sized(a.multiply(b))?,
        Binary::Divide | Binary::Remainder => {
            let (quotient, remainder) = a
                .divide(b)
                .ok_or_else(|| Error::range("Division by zero"))?;
            plain(if op == Binary::Divide {
                quotient
            } else {
                remainder
            })
        }
        Binary::Exponent => {
            if b.is_negative() {
                return Err(Error::range("Exponent must be non-negative"));
            }
            // An exponent beyond 32 bits only matters for the bases whose power stays small
            // (0, 1, -1), and there only its parity does.
            let exponent = if b.bit_length() <= 32 {
                b.to_u64_wrapping() as u32
            } else if b.is_odd() {
                u32::MAX
            } else {
                u32::MAX - 1
            };
            sized(a.power(exponent))?
        }
        Binary::BitAnd => plain(a.bit_and(b)),
        Binary::BitOr => plain(a.bit_or(b)),
        Binary::BitXor => plain(a.bit_xor(b)),
        Binary::LeftShift => sized(a.shift_left(shift_count(b)))?,
        Binary::RightShift => sized(a.shift_left(-shift_count(b)))?,
        Binary::UnsignedRightShift => {
            return Err(Error::type_error(
                "BigInts have no unsigned right shift, use >> instead",
            ))
        }
        _ => return Ok(None),
    }))
}

/// A shift distance, saturated far beyond any size a result could have.
fn shift_count(count: &BigInt) -> i64 {
    const LIMIT: i64 = 1 << 40;
    if count.bit_length() > 40 {
        return if count.is_negative() { -LIMIT } else { LIMIT };
    }
    count.to_i64_wrapping()
}

/// `a < b` and friends for primitives where at least one side is a BigInt; `None` means
/// "undefined" (a NaN or an unparsable string), which makes every comparison false.
pub(super) fn bigint_compare(left: &Value, right: &Value) -> Option<Ordering> {
    match (left, right) {
        (Value::BigInt(a), Value::BigInt(b)) => Some(a.cmp(b)),
        (Value::BigInt(a), Value::String(text)) => {
            BigInt::parse_string(text).map(|b| (**a).cmp(&b))
        }
        (Value::String(text), Value::BigInt(b)) => BigInt::parse_string(text).map(|a| a.cmp(b)),
        (Value::BigInt(a), other) => a.compare_number(other.number()),
        (other, Value::BigInt(b)) => b.compare_number(other.number()).map(Ordering::reverse),
        _ => None,
    }
}

/// `==` where at least one side is a BigInt.
pub(super) fn bigint_loose_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::BigInt(_), Value::Number(_) | Value::Bool(_) | Value::String(_))
        | (Value::Number(_) | Value::Bool(_) | Value::String(_), Value::BigInt(_))
        | (Value::BigInt(_), Value::BigInt(_)) => {
            bigint_compare(left, right) == Some(Ordering::Equal)
        }
        _ => false,
    }
}

impl Evaluator<'_> {
    /// `ToNumeric`: a number or a BigInt.
    pub(super) fn coerce_numeric(&mut self, value: &Value) -> Result<Value, Error> {
        let primitive = self.coerce_primitive(value, native::Hint::Number)?;
        if matches!(primitive, Value::BigInt(_)) {
            return Ok(primitive);
        }
        Ok(Value::Number(self.coerce_number(&primitive)?))
    }

    /// `ToBigInt`: strings parse, booleans are 0 or 1, numbers are refused.
    pub(super) fn coerce_bigint(&mut self, value: &Value) -> Result<Rc<BigInt>, Error> {
        let primitive = self.coerce_primitive(value, native::Hint::Number)?;
        match &primitive {
            Value::BigInt(value) => Ok(value.clone()),
            Value::Bool(flag) => Ok(Rc::new(BigInt::from_u64(u64::from(*flag)))),
            Value::String(text) => BigInt::parse_string(text).map(Rc::new).ok_or_else(|| {
                Error::runtime("SyntaxError", format!("Cannot convert {text} to a BigInt"))
            }),
            Value::Number(number) => Err(Error::type_error(format!(
                "Cannot convert {} to a BigInt",
                number_string(*number)
            ))),
            Value::Symbol(..) => Err(Error::type_error("Cannot convert a Symbol to a BigInt")),
            other => Err(Error::type_error(format!(
                "Cannot convert {other} to a BigInt"
            ))),
        }
    }

    /// The `BigInt(value)` function.
    pub(super) fn bigint_function(&mut self, args: &[Value]) -> Result<Value, Error> {
        let value = args.first().unwrap_or(&Value::Undefined);
        let primitive = self.coerce_primitive(value, native::Hint::Number)?;
        if let Value::Number(number) = primitive {
            return match BigInt::from_f64(number) {
                Some(value) => Ok(Value::BigInt(Rc::new(value))),
                None => Err(Error::range(format!(
                    "The number {} cannot be converted to a BigInt because it is not an integer",
                    number_string(number)
                ))),
            };
        }
        self.coerce_bigint(&primitive).map(Value::BigInt)
    }

    /// `thisBigIntValue`.
    fn this_bigint(&self, this: &Value) -> Result<Rc<BigInt>, Error> {
        match this {
            Value::BigInt(value) => Ok(value.clone()),
            Value::Object(id) => match &self.realm.objects[self.realm.check_object(*id)?].kind {
                ObjectKind::Primitive(Value::BigInt(value)) => Ok(value.clone()),
                _ => Err(Error::type_error("BigInt method requires a BigInt")),
            },
            _ => Err(Error::type_error("BigInt method requires a BigInt")),
        }
    }

    pub(super) fn call_bigint_native(
        &mut self,
        native: Native,
        this: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(Value::Undefined);
        match native {
            Native::BigIntProtoValueOf => Ok(Value::BigInt(self.this_bigint(&this)?)),
            Native::BigIntProtoToString => {
                let value = self.this_bigint(&this)?;
                let radix = match arg(0) {
                    Value::Undefined => 10.0,
                    other => self.coerce_integer(&other)?,
                };
                if !(2.0..=36.0).contains(&radix) {
                    return Err(Error::range("toString() radix must be between 2 and 36"));
                }
                Ok(Value::String(value.to_string_radix(radix as u32)))
            }
            Native::BigIntProtoToLocaleString => {
                let value = self.this_bigint(&this)?;
                let digits = value.to_string();
                let (sign, digits) = match digits.strip_prefix('-') {
                    Some(rest) => ("-", rest),
                    None => ("", digits.as_str()),
                };
                let mut grouped = String::from(sign);
                for (index, ch) in digits.chars().enumerate() {
                    if index > 0 && (digits.len() - index) % 3 == 0 {
                        grouped.push(',');
                    }
                    grouped.push(ch);
                }
                Ok(Value::String(grouped))
            }
            Native::BigIntAsIntN | Native::BigIntAsUintN => {
                let bits = self.coerce_index(&arg(0))?;
                let value = self.coerce_bigint(&arg(1))?;
                let wrapped = if native == Native::BigIntAsIntN {
                    value.as_int_n(bits)
                } else {
                    value.as_uint_n(bits)
                };
                wrapped
                    .map(|value| Value::BigInt(Rc::new(value)))
                    .ok_or_else(|| Error::range(TOO_BIG))
            }
            _ => unreachable!("not a BigInt native"),
        }
    }

    /// `ToIndex`: a non-negative integer below 2^53.
    fn coerce_index(&mut self, value: &Value) -> Result<u64, Error> {
        let number = match value {
            Value::Undefined => 0.0,
            other => self.coerce_integer(other)?,
        };
        if !(0.0..=9_007_199_254_740_991.0).contains(&number) {
            return Err(Error::range(
                "Invalid value: not (convertible to) a safe integer",
            ));
        }
        Ok(number as u64)
    }
}
