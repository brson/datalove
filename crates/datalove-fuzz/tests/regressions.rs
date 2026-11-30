//! Every input saved under `regressions/`, run through its target.
//!
//! A fuzzer's crash, once fixed, is saved as `regressions/<target>/<name>`,
//! and this replays them all, so that the bug stays fixed. An empty input
//! for each target is replayed too, so the targets themselves are run in
//! `just test`.

use std::path::Path;

type Target = fn(&[u8]);

const TARGETS: &[(&str, Target)] = &[
    ("parse", datalove_fuzz::parse),
    ("compile", datalove_fuzz::compile),
    ("worldgen", datalove_fuzz::worldgen),
    ("engines", datalove_fuzz::engines),
    ("reactive", datalove_fuzz::reactive),
];

#[test]
fn regressions_stay_fixed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("regressions");
    for (name, target) in TARGETS {
        target(&[]);
        let dir = root.join(name);
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut paths: Vec<_> = entries.map(|e| e.expect("a regression entry").path()).collect();
        paths.sort();
        for path in paths {
            let input = std::fs::read(&path).expect("a regression input");
            eprintln!("{name}: {}", path.display());
            target(&input);
        }
    }
}
