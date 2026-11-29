//! Print the world the `worldgen` and `engines` targets make of an input.
//!
//! `world INPUT` writes it to stdout, for `just fuzz-shrink`, which shrinks
//! it as `worldgen_engine_tests` shrinks a failing seed's world.

fn main() {
    let path = std::env::args_os().nth(1).expect("usage: world INPUT");
    let data = std::fs::read(&path).expect("a readable input");
    print!("{}", datalove_fuzz::world_of(&data));
}
