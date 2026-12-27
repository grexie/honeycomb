//! V8-style tagged JavaScript values and ECMAScript abstract coercions.

use std::fmt;

/// Handle to a GC-managed object on the V8 heap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObjId(pub u32);

/// Handle to a V8 Hidden Class (Map / Shape).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MapId(pub u32);

/// Error returned by `solid-v8` compilation or execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V8Error {
    SyntaxError(String),
    ReferenceError(String),
    TypeError(String),
    RangeError(String),
    FuelExhausted(u64),
    HeapLimitExceeded(usize),
    StackOverflow(usize),
    Interrupted,
    Thrown(String),
}

impl fmt::Display for V8Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SyntaxError(m) => write!(f, "SyntaxError: {m}"),
            Self::ReferenceError(m) => write!(f, "ReferenceError: {m}"),
            Self::TypeError(m) => write!(f, "TypeError: {m}"),
            Self::RangeError(m) => write!(f, "RangeError: {m}"),
            Self::FuelExhausted(n) => write!(f, "FuelExhausted: exceeded {n} instructions"),
            Self::HeapLimitExceeded(n) => write!(f, "RangeError: heap object limit ({n}) exceeded"),
            Self::StackOverflow(d) => write!(f, "RangeError: Maximum call stack size exceeded ({d})"),
            Self::Interrupted => write!(f, "Interrupted: execution aborted by host"),
            Self::Thrown(m) => write!(f, "Uncaught {m}"),
        }
    }
}

impl std::error::Error for V8Error {}

/// Compact tagged JavaScript value mirroring V8's Smi / HeapNumber / String / Object model.
#[derive(Debug, Clone)]
pub enum JsValue {
    Undefined,
    Null,
    Bool(bool),
    /// Small 32-bit signed integer (V8 Smi fast path).
    Smi(i32),
    /// IEEE-754 double precision floating point number (V8 HeapNumber).
    Number(f64),
    Str(String),
    Object(ObjId),
}

impl JsValue {
    #[inline(always)]
    pub fn from_f64(n: f64) -> Self {
        let i = n as i32;
        if (i as f64) == n && (i != 0 || !n.is_sign_negative()) {
            Self::Smi(i)
        } else {
            Self::Number(n)
        }
    }

    #[inline]
    pub fn is_nullish(&self) -> bool {
        matches!(self, Self::Undefined | Self::Null)
    }

    #[inline]
    pub fn to_bool(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Bool(b) => *b,
            Self::Smi(i) => *i != 0,
            Self::Number(n) => *n != 0.0 && !n.is_nan(),
            Self::Str(s) => !s.is_empty(),
            Self::Object(_) => true,
        }
    }

    #[inline]
    pub fn to_f64(&self) -> f64 {
        match self {
            Self::Undefined => f64::NAN,
            Self::Null => 0.0,
            Self::Bool(true) => 1.0,
            Self::Bool(false) => 0.0,
            Self::Smi(i) => *i as f64,
            Self::Number(n) => *n,
            Self::Str(s) => {
                let t = s.trim();
                if t.is_empty() {
                    0.0
                } else if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                    i64::from_str_radix(hex, 16).map(|v| v as f64).unwrap_or(f64::NAN)
                } else {
                    t.parse::<f64>().unwrap_or(f64::NAN)
                }
            }
            Self::Object(_) => f64::NAN,
        }
    }

    #[inline]
    pub fn to_i32(&self) -> i32 {
        match self {
            Self::Smi(i) => *i,
            _ => {
                let n = self.to_f64();
                if !n.is_finite() || n == 0.0 {
                    0
                } else {
                    (n.trunc() as i64) as i32
                }
            }
        }
    }

    #[inline]
    pub fn to_u32(&self) -> u32 {
        self.to_i32() as u32
    }

    pub fn typeof_str(&self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Null => "object",
            Self::Bool(_) => "boolean",
            Self::Smi(_) | Self::Number(_) => "number",
            Self::Str(_) => "string",
            Self::Object(_) => "object",
        }
    }

    pub fn strict_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Undefined) | (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Smi(a), Self::Smi(b)) => a == b,
            (Self::Smi(a), Self::Number(b)) => (*a as f64) == *b,
            (Self::Number(a), Self::Smi(b)) => *a == (*b as f64),
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::Str(a), Self::Str(b)) => a == b,
            (Self::Object(a), Self::Object(b)) => a == b,
            _ => false,
        }
    }

    pub fn loose_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Null) | (Self::Null, Self::Undefined) => true,
            (Self::Str(_), Self::Smi(_) | Self::Number(_) | Self::Bool(_))
            | (Self::Smi(_) | Self::Number(_) | Self::Bool(_), Self::Str(_))
            | (Self::Bool(_), Self::Smi(_) | Self::Number(_))
            | (Self::Smi(_) | Self::Number(_), Self::Bool(_)) => self.to_f64() == other.to_f64(),
            _ => self.strict_eq(other),
        }
    }

    pub fn format_number(n: f64) -> String {
        if n.is_nan() {
            "NaN".to_string()
        } else if n.is_infinite() {
            if n.is_sign_positive() {
                "Infinity".to_string()
            } else {
                "-Infinity".to_string()
            }
        } else if n == 0.0 {
            "0".to_string()
        } else if n.fract() == 0.0 && n.abs() < 1e15 {
            format!("{}", n as i64)
        } else {
            format!("{n}")
        }
    }

    pub fn to_string_primitive(&self) -> String {
        match self {
            Self::Undefined => "undefined".to_string(),
            Self::Null => "null".to_string(),
            Self::Bool(true) => "true".to_string(),
            Self::Bool(false) => "false".to_string(),
            Self::Smi(i) => i.to_string(),
            Self::Number(n) => Self::format_number(*n),
            Self::Str(s) => s.clone(),
            Self::Object(_) => "[object Object]".to_string(),
        }
    }
}
