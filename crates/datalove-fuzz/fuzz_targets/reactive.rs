#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| datalove_fuzz::reactive(data));
