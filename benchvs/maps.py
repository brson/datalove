#!/usr/bin/env python3
# Maps benchmark - large maps and sets, mostly looked up: one keyed by
# integers, one keyed by strings, and a set of integers. See maps.dfs. Uses
# Python's dict and set, which hash, so the checksums do not depend on order.
#
# Prints (entries left in the integer map, the string map and the set, and a
# checksum of what each probe found and what each walk summed).

ROUNDS = 4
RANGE = 200000
INSERTS = 100000
PROBES = 400000
REMOVES = 25000
MASK = 0xFFFFFFFF

SYLLABLES = ["ka", "lo", "mi", "ra", "te", "su", "no", "vi",
             "de", "pa", "zu", "ri", "go", "ne", "ba", "to"]

state = 12345


# Advance the generator and return a key below RANGE.
def draw():
    global state
    state = (state * 1664525 + 1013904223) & MASK
    return (state >> 8) % RANGE


# A key's name: a syllable for each of its base-16 digits, least significant
# first, and at least three.
def name(key):
    parts = []
    rest = key
    while rest > 0 or len(parts) < 3:
        parts.append(SYLLABLES[rest & 15])
        rest >>= 4
    return "".join(parts)


def int_map():
    m = {}
    for i in range(INSERTS):
        m[draw()] = i
    total = 0
    for _ in range(PROBES):
        v = m.get(draw())
        if v is not None:
            total += v + 1
    for _ in range(REMOVES):
        m.pop(draw(), None)
    for k, v in m.items():
        total += k * 31 + v
    return len(m), total & MASK


def string_map(names):
    m = {}
    for i in range(INSERTS):
        m[names[draw()]] = i
    total = 0
    for _ in range(PROBES):
        v = m.get(names[draw()])
        if v is not None:
            total += v + 1
    for _ in range(REMOVES):
        m.pop(names[draw()], None)
    for k, v in m.items():
        total += len(k) * 31 + v
    return len(m), total & MASK


def int_set():
    s = set()
    for _ in range(INSERTS):
        s.add(draw())
    total = 0
    for _ in range(PROBES):
        if draw() in s:
            total += 1
    for _ in range(REMOVES):
        s.discard(draw())
    total += sum(s)
    return len(s), total & MASK


def main():
    names = [name(key) for key in range(RANGE)]
    total = 0
    for _ in range(ROUNDS):
        ints, s = int_map()
        total += s
        strings, s = string_map(names)
        total += s
        elems, s = int_set()
        total += s
    print(f"({ints}, {strings}, {elems}, {total & MASK})")


main()
