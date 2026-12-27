pub mod stdlib;

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Int, // Platform 64-bit signed integer (alias of Int64 on x86_64)
    Int8,
    Int16,
    Int32,
    Int64,
    UInt8,
    UInt16,
    UInt32,
    UInt64,
    Float32,
    Float64,
    Bool,
    Char,
    String,
    Byte,
    Void,

    Array(Box<Type>),
    Struct(String),
    Enum(String),
    Map(Vec<(String, Type)>),
    Pointer(Box<Type>),
    Reference(Box<Type>),
    Optional(Box<Type>),
    Function {
        params: Vec<Type>,
        ret: Box<Type>,
    },
    Module(String),
    StdNamespace(String),
    Null,
    Unknown,
}

impl Type {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "int" => Some(Type::Int),
            "int8" => Some(Type::Int8),
            "int16" => Some(Type::Int16),
            "int32" => Some(Type::Int32),
            "int64" => Some(Type::Int64),
            "uint8" => Some(Type::UInt8),
            "uint16" => Some(Type::UInt16),
            "uint32" => Some(Type::UInt32),
            "uint64" => Some(Type::UInt64),
            "float32" | "float" => Some(Type::Float32),
            "float64" | "double" => Some(Type::Float64),
            "bool" => Some(Type::Bool),
            "char" => Some(Type::Char),
            "string" => Some(Type::String),
            "byte" => Some(Type::Byte),
            "void" => Some(Type::Void),
            _ => None,
        }
    }

    pub fn is_integer(&self) -> bool {
        matches!(
            self,
            Type::Int
                | Type::Int8
                | Type::Int16
                | Type::Int32
                | Type::Int64
                | Type::UInt8
                | Type::UInt16
                | Type::UInt32
                | Type::UInt64
                | Type::Byte
                | Type::Char
        )
    }

    pub fn is_signed(&self) -> bool {
        matches!(
            self,
            Type::Int | Type::Int8 | Type::Int16 | Type::Int32 | Type::Int64
        )
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Type::Float32 | Type::Float64)
    }

    pub fn is_numeric(&self) -> bool {
        self.is_integer() || self.is_float()
    }

    pub fn bit_width(&self) -> u32 {
        match self {
            Type::Void => 0,
            Type::Bool => 1,
            Type::Int8 | Type::UInt8 | Type::Byte => 8,
            Type::Int16 | Type::UInt16 => 16,
            Type::Int32 | Type::UInt32 | Type::Float32 | Type::Char | Type::Enum(_) => 32,
            Type::Int | Type::Int64 | Type::UInt64 | Type::Float64 => 64,
            _ => 64,
        }
    }

    pub fn canonical_int(&self) -> Type {
        match self {
            Type::Int => Type::Int64,
            Type::Byte => Type::UInt8,
            other => other.clone(),
        }
    }

    pub fn is_assignable_from(&self, src: &Type) -> bool {
        if self == src {
            return true;
        }
        if self.canonical_int() == src.canonical_int() {
            return true;
        }
        // Allow integer literal / integer widening & implicit int conversions across integer types cleanly
        if self.is_integer() && src.is_integer() {
            return true;
        }
        if self.is_float() && (src.is_float() || src.is_integer()) {
            return true;
        }
        if matches!(self, Type::Optional(_) | Type::Pointer(_)) && matches!(src, Type::Null) {
            return true;
        }
        if let Type::Optional(inner) = self {
            return inner.is_assignable_from(src);
        }
        if let (
            Type::Function { params: p1, ret: r1 },
            Type::Function { params: p2, ret: r2 },
        ) = (self, src)
        {
            return p1.len() == p2.len()
                && p1.iter().zip(p2.iter()).all(|(a, b)| b.is_assignable_from(a))
                && r1.is_assignable_from(r2);
        }
        if let (Type::Array(a), Type::Array(b)) = (self, src) {
            return a.canonical_int() == b.canonical_int() || matches!(**b, Type::Unknown);
        }
        false
    }

    pub fn common_numeric(a: &Type, b: &Type) -> Option<Type> {
        if !a.is_numeric() || !b.is_numeric() {
            return None;
        }
        if a == b {
            return Some(a.clone());
        }
        if a.is_float() || b.is_float() {
            if matches!(a, Type::Float64) || matches!(b, Type::Float64) {
                return Some(Type::Float64);
            }
            return Some(Type::Float32);
        }
        if a.is_integer() && b.is_integer() {
            if a.bit_width() >= b.bit_width() {
                return Some(a.clone());
            }
            return Some(b.clone());
        }
        None
    }

    pub fn llvm_type(&self) -> String {
        match self {
            Type::Void => "void".to_string(),
            Type::Bool => "i1".to_string(),
            Type::Int8 | Type::UInt8 | Type::Byte => "i8".to_string(),
            Type::Int16 | Type::UInt16 => "i16".to_string(),
            Type::Int32 | Type::UInt32 | Type::Char => "i32".to_string(),
            Type::Int | Type::Int64 | Type::UInt64 => "i64".to_string(),
            Type::Float32 => "float".to_string(),
            Type::Float64 => "double".to_string(),
            Type::String
            | Type::Array(_)
            | Type::Pointer(_)
            | Type::Reference(_)
            | Type::Struct(_)
            | Type::Map(_)
            | Type::Null
            | Type::Function { .. } => "ptr".to_string(),
            Type::Enum(_) => "i32".to_string(),
            Type::Optional(_) => "ptr".to_string(),
            _ => "i64".to_string(),
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Int => write!(f, "int"),
            Type::Int8 => write!(f, "int8"),
            Type::Int16 => write!(f, "int16"),
            Type::Int32 => write!(f, "int32"),
            Type::Int64 => write!(f, "int64"),
            Type::UInt8 => write!(f, "uint8"),
            Type::UInt16 => write!(f, "uint16"),
            Type::UInt32 => write!(f, "uint32"),
            Type::UInt64 => write!(f, "uint64"),
            Type::Float32 => write!(f, "float32"),
            Type::Float64 => write!(f, "float64"),
            Type::Bool => write!(f, "bool"),
            Type::Char => write!(f, "char"),
            Type::String => write!(f, "string"),
            Type::Byte => write!(f, "byte"),
            Type::Void => write!(f, "void"),
            Type::Array(t) => write!(f, "{}[]", t),
            Type::Struct(n) => write!(f, "{}", n),
            Type::Enum(n) => write!(f, "{}", n),
            Type::Map(_) => write!(f, "map"),
            Type::Pointer(t) => write!(f, "*{}", t),
            Type::Reference(t) => write!(f, "&{}", t),
            Type::Optional(t) => write!(f, "{}?", t),
            Type::Function { params, ret } => {
                let ps = params
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(f, "function({}) -> {}", ps, ret)
            }
            Type::Module(m) => write!(f, "module<{}>", m),
            Type::StdNamespace(ns) => write!(f, "std::{}", ns),
            Type::Null => write!(f, "null"),
            Type::Unknown => write!(f, "<unknown>"),
        }
    }
}
