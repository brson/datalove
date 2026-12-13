// Maps benchmark - large maps and sets, mostly looked up: one keyed by
// integers, one keyed by strings, and a set of integers. See maps.dfs. Uses
// JavaScript's Map and Set, which hash, so the checksums do not depend on
// order.
//
// Prints (entries left in the integer map, the string map and the set, and a
// checksum of what each probe found and what each walk summed).

const ROUNDS = 4;
const RANGE = 200000;
const INSERTS = 100000;
const PROBES = 400000;
const REMOVES = 25000;

const SYLLABLES = ["ka", "lo", "mi", "ra", "te", "su", "no", "vi",
                   "de", "pa", "zu", "ri", "go", "ne", "ba", "to"];

// Arithmetic is on 32-bit unsigned integers, as in the other implementations.
let state = 12345;

// Advance the generator and return a key below RANGE.
function draw() {
  state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
  return (state >>> 8) % RANGE;
}

// A key's name: a syllable for each of its base-16 digits, least significant
// first, and at least three.
function name(key) {
  let s = "";
  let rest = key;
  let digits = 0;
  while (rest > 0 || digits < 3) {
    s += SYLLABLES[rest & 15];
    rest >>>= 4;
    digits++;
  }
  return s;
}

function intMap() {
  const m = new Map();
  for (let i = 0; i < INSERTS; i++) {
    m.set(draw(), i);
  }
  let total = 0;
  for (let i = 0; i < PROBES; i++) {
    const v = m.get(draw());
    if (v !== undefined) {
      total = (total + v + 1) >>> 0;
    }
  }
  for (let i = 0; i < REMOVES; i++) {
    m.delete(draw());
  }
  for (const [k, v] of m) {
    total = (total + Math.imul(k, 31) + v) >>> 0;
  }
  return [m.size, total];
}

function stringMap(names) {
  const m = new Map();
  for (let i = 0; i < INSERTS; i++) {
    m.set(names[draw()], i);
  }
  let total = 0;
  for (let i = 0; i < PROBES; i++) {
    const v = m.get(names[draw()]);
    if (v !== undefined) {
      total = (total + v + 1) >>> 0;
    }
  }
  for (let i = 0; i < REMOVES; i++) {
    m.delete(names[draw()]);
  }
  // The names are ASCII, so their UTF-16 lengths are their byte lengths.
  for (const [k, v] of m) {
    total = (total + k.length * 31 + v) >>> 0;
  }
  return [m.size, total];
}

function intSet() {
  const s = new Set();
  for (let i = 0; i < INSERTS; i++) {
    s.add(draw());
  }
  let total = 0;
  for (let i = 0; i < PROBES; i++) {
    if (s.has(draw())) {
      total = (total + 1) >>> 0;
    }
  }
  for (let i = 0; i < REMOVES; i++) {
    s.delete(draw());
  }
  for (const k of s) {
    total = (total + k) >>> 0;
  }
  return [s.size, total];
}

function main() {
  const names = [];
  for (let key = 0; key < RANGE; key++) {
    names.push(name(key));
  }
  let ints = 0, strings = 0, elems = 0, total = 0;
  for (let r = 0; r < ROUNDS; r++) {
    let s;
    [ints, s] = intMap();
    total = (total + s) >>> 0;
    [strings, s] = stringMap(names);
    total = (total + s) >>> 0;
    [elems, s] = intSet();
    total = (total + s) >>> 0;
  }
  print(`(${ints}, ${strings}, ${elems}, ${total})`);
}

main();
