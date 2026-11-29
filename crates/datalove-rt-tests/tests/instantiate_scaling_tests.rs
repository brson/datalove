//! Instantiating a template takes time linear in its graph, however deep it
//! is or however much of it is shared.
//!
//! Each test makes a template that work quadratic or exponential in it would
//! take minutes over, and checks it is instantiated well inside a bound. The
//! work recurses with the template's depth, so it runs on a thread with a
//! large stack.

use std::time::{Duration, Instant};

use datalove_rt::c;
use datalove_rtdt as rtdt;
use rtdt::{TyDesc, TyInfo, TyTag};

const BOUND: Duration = Duration::from_secs(5);

/// Descriptors made for a test, freed when it ends.
#[derive(Default)]
struct Arena {
    descs: Vec<*mut TyDesc>,
    fields: Vec<*mut [rtdt::TyInfoTupleField]>,
}

impl Drop for Arena {
    fn drop(&mut self) {
        for d in self.descs.drain(..) {
            drop(unsafe { Box::from_raw(d) });
        }
        for f in self.fields.drain(..) {
            drop(unsafe { Box::from_raw(f) });
        }
    }
}

impl Arena {
    fn desc(&mut self, type_tag: TyTag, type_info: TyInfo) -> *const TyDesc {
        let d = Box::into_raw(Box::new(TyDesc { type_tag, flags: 0, size: 999, align: 64, type_info }));
        self.descs.push(d);
        d
    }

    fn param(&mut self) -> *const TyDesc {
        self.desc(TyTag::Param, TyInfo { param: rtdt::TyInfoParam { index: 0 } })
    }

    fn list(&mut self, element_tydesc: *const TyDesc) -> *const TyDesc {
        self.desc(TyTag::List, TyInfo { list: rtdt::TyInfoList { element_tydesc } })
    }

    fn pair(&mut self, both: *const TyDesc) -> *const TyDesc {
        let field = rtdt::TyInfoTupleField { offset: 0, tydesc: both };
        let fields = Box::into_raw(vec![field, field].into_boxed_slice());
        self.fields.push(fields);
        let fields = fields as *const rtdt::TyInfoTupleField;
        self.desc(TyTag::Tuple, TyInfo { tuple: rtdt::TyInfoTuple { num_fields: 2, fields } })
    }
}

fn instantiate_timed(template: *const TyDesc) {
    let rt = datalove_rt::rust::Runtime::new();
    let bound = rtdt::build::scalar(TyTag::U8);
    let params = [&bound as *const TyDesc];
    let start = Instant::now();
    let built = unsafe { c::dtlv_rti_tydesc_instantiate(rt.handle(), &*template, params.as_ptr(), 1) };
    let took = start.elapsed();
    assert!(took < BOUND, "instantiating took {took:?}");
    assert_ne!(built, template);
}

fn deep_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().stack_size(1 << 30).spawn(f).expect("a thread").join().expect("no panic");
}

// Each part was asked whether it reaches a parameter by a walk of everything
// below it, with a list of what the walk had seen.
#[test]
fn a_deep_template_instantiates_in_linear_time() {
    deep_stack(|| {
        let mut arena = Arena::default();
        let mut t = arena.param();
        for _ in 0..20_000 {
            t = arena.list(t);
        }
        instantiate_timed(t);
    });
}

// A part the template points at twice was built twice. Thirty levels are a
// billion builds that way, and a value a gigabyte large, which a layout can
// still say.
#[test]
fn a_shared_template_instantiates_in_linear_time() {
    deep_stack(|| {
        let mut arena = Arena::default();
        let mut t = arena.param();
        for _ in 0..30 {
            t = arena.pair(t);
        }
        instantiate_timed(t);
    });
}
