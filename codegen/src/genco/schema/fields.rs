//
use comline_core::schema::ir::frozen::{types::TypeRef, unit::FrozenUnit};
use comline_core::schema::ir::frozen::unit_items;


/// The dependency line a crate needs once a field is a fixed array longer
/// than serde's derive covers.
const BIG_ARRAY_DEP: &str = "serde-big-array = \"0.5\"";


/// Whether a specific struct or error field needs the `serde_big_array` crate
pub fn uses_big_array(units: &[FrozenUnit]) -> bool {
    units.iter().any(|unit| match unit {
        FrozenUnit::Struct(unit_items::Struct { fields, .. }) | FrozenUnit::Error(unit_items::Error { fields, .. }) => {
            fields.iter().any(
                |f| matches!(f, FrozenUnit::Field(unit_items::Field { ty, optional: false, .. }) if is_big_array(ty)),
            )
        },
        _ => false,
    })
}


/// Checks whether a Schema array type is a big array (max length of 32)
/// since serde only supports fixed arrays that amount.
fn is_big_array(ty: &TypeRef) -> bool {
    matches!(ty, TypeRef::Array { length: Some(n), .. } if *n > 32)
}

