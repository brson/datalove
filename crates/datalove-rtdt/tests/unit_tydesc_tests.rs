//! `unit_tydesc`, written out by hand as a static, describes the same `()` as
//! the descriptor builder makes.

use datalove_rtdt::{build, unit_tydesc, TyDescRef};

#[test]
fn unit_tydesc_is_the_builders_unit() {
    let static_unit = unit_tydesc();
    let built = build::unit();
    assert_eq!(static_unit.type_tag, built.type_tag);
    assert_eq!(static_unit.flags, built.flags);
    assert_eq!(static_unit.flags, static_unit.computed_flags());
    assert_eq!((static_unit.size, static_unit.align), (built.size, built.align));
    assert_eq!(TyDescRef::from_ref(static_unit).tuple_info().num_fields(), 0);
}
