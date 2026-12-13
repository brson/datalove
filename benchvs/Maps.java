// Maps benchmark - large maps and sets, mostly looked up: one keyed by
// integers, one keyed by strings, and a set of integers. See maps.dfs. Uses
// Java's HashMap and HashSet, which hash, so the checksums do not depend on
// order; the integers are boxed, as they are in any Java collection. Prints
// (entries left in the integer map, the string map and the set, and a
// checksum of what each probe found and what each walk summed).

import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;

public class Maps {
    static final int ROUNDS = 4;
    static final int RANGE = 200000;
    static final int INSERTS = 100000;
    static final int PROBES = 400000;
    static final int REMOVES = 25000;

    static final String[] SYLLABLES = {"ka", "lo", "mi", "ra", "te", "su", "no", "vi",
                                       "de", "pa", "zu", "ri", "go", "ne", "ba", "to"};

    // An int wraps as the others' 32-bit unsigned arithmetic does, and `>>>`
    // reads it unsigned.
    static int state = 12345;

    // Advance the generator and return a key below RANGE.
    static int draw() {
        state = state * 1664525 + 1013904223;
        return (state >>> 8) % RANGE;
    }

    // A key's name: a syllable for each of its base-16 digits, least
    // significant first, and at least three.
    static String name(int key) {
        StringBuilder s = new StringBuilder();
        int rest = key;
        int digits = 0;
        while (rest > 0 || digits < 3) {
            s.append(SYLLABLES[rest & 15]);
            rest >>>= 4;
            digits++;
        }
        return s.toString();
    }

    static int[] intMap() {
        HashMap<Integer, Integer> m = new HashMap<>();
        for (int i = 0; i < INSERTS; i++) {
            m.put(draw(), i);
        }
        int total = 0;
        for (int i = 0; i < PROBES; i++) {
            Integer v = m.get(draw());
            if (v != null) {
                total += v + 1;
            }
        }
        for (int i = 0; i < REMOVES; i++) {
            m.remove(draw());
        }
        for (Map.Entry<Integer, Integer> e : m.entrySet()) {
            total += e.getKey() * 31 + e.getValue();
        }
        return new int[] {m.size(), total};
    }

    static int[] stringMap(String[] names) {
        HashMap<String, Integer> m = new HashMap<>();
        for (int i = 0; i < INSERTS; i++) {
            m.put(names[draw()], i);
        }
        int total = 0;
        for (int i = 0; i < PROBES; i++) {
            Integer v = m.get(names[draw()]);
            if (v != null) {
                total += v + 1;
            }
        }
        for (int i = 0; i < REMOVES; i++) {
            m.remove(names[draw()]);
        }
        // The names are ASCII, so their lengths in chars are their lengths in
        // bytes.
        for (Map.Entry<String, Integer> e : m.entrySet()) {
            total += e.getKey().length() * 31 + e.getValue();
        }
        return new int[] {m.size(), total};
    }

    static int[] intSet() {
        HashSet<Integer> s = new HashSet<>();
        for (int i = 0; i < INSERTS; i++) {
            s.add(draw());
        }
        int total = 0;
        for (int i = 0; i < PROBES; i++) {
            if (s.contains(draw())) {
                total += 1;
            }
        }
        for (int i = 0; i < REMOVES; i++) {
            s.remove(draw());
        }
        for (int k : s) {
            total += k;
        }
        return new int[] {s.size(), total};
    }

    public static void main(String[] args) {
        String[] names = new String[RANGE];
        for (int key = 0; key < RANGE; key++) {
            names[key] = name(key);
        }
        int ints = 0, strings = 0, elems = 0, total = 0;
        for (int r = 0; r < ROUNDS; r++) {
            int[] result = intMap();
            ints = result[0];
            total += result[1];
            result = stringMap(names);
            strings = result[0];
            total += result[1];
            result = intSet();
            elems = result[0];
            total += result[1];
        }
        System.out.println("(" + ints + ", " + strings + ", " + elems + ", " + Integer.toUnsignedString(total) + ")");
    }
}
