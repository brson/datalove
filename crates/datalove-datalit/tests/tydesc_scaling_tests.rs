//! Making a type's descriptors takes time linear in the type, however deep.
//!
//! The type is deep enough that work quadratic in it would take minutes and
//! linear work milliseconds, and the test checks it is done well inside a
//! bound between the two. The work recurses with the type's depth, so it runs
//! on a thread with a large stack.

use std::time::{Duration, Instant};

use datalove_datalit::Database;
use datalove_datalit::tycheck::{Type, TypeList, TypeOption};
use datalove_datalit::tydesc_table::TyDescTable;

// Each part was looked up by the whole part, and its flags worked out by a
// walk of everything below it.
#[test]
fn a_deep_type_is_described_in_linear_time() {
    std::thread::Builder::new().stack_size(1 << 30).spawn(|| {
        let db = Database::default();
        let mut table = TyDescTable::new(&db);
        let mut ty = Type::U8;
        for i in 0..20_000 {
            ty = if i % 2 == 0 {
                Type::Option(TypeOption { inner_type: Box::new(ty) })
            } else {
                Type::List(TypeList { element_type: Box::new(ty) })
            };
        }
        let start = Instant::now();
        table.get_or_create(&ty);
        let took = start.elapsed();
        assert!(took < Duration::from_secs(5), "describing took {took:?}");
    }).expect("a thread").join().expect("no panic");
}
