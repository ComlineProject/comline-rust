//
use comline_core::schema::ir::frozen::types::PrimitiveType;



pub fn primitive_type(p: PrimitiveType) -> &'static str {
    match p {
        PrimitiveType::S8 => "i8",
        PrimitiveType::S16 => "i16",
        PrimitiveType::S32 => "i32",
        PrimitiveType::S64 => "i64",
        PrimitiveType::S128 => "i128",
        PrimitiveType::U8 => "u8",
        PrimitiveType::U16 => "u16",
        PrimitiveType::U32 => "u32",
        PrimitiveType::U64 => "u64",
        PrimitiveType::U128 => "u128",
        PrimitiveType::F32 => "f32",
        PrimitiveType::F64 => "f64",
        PrimitiveType::Bool => "bool",
        PrimitiveType::String => "$String",

        // One Unicode scalar value, as Rust's own `char` is.
        // TODO: being unicode only is not that good, this has to be addressed in core
        PrimitiveType::Char => "char",
    }
}
