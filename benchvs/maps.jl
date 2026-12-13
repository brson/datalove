#!/usr/bin/env julia
# Maps benchmark - large maps and sets, mostly looked up: one keyed by
# integers, one keyed by strings, and a set of integers. See maps.dfs. Uses
# Julia's Dict and Set, which hash, so the checksums do not depend on order.
#
# Prints (entries left in the integer map, the string map and the set, and a
# checksum of what each probe found and what each walk summed).

const ROUNDS = 4
const RANGE = UInt32(200000)
const INSERTS = 100000
const PROBES = 400000
const REMOVES = 25000

const SYLLABLES = ["ka", "lo", "mi", "ra", "te", "su", "no", "vi",
                   "de", "pa", "zu", "ri", "go", "ne", "ba", "to"]

# The generator's state, in a box so that the phases share it.
mutable struct Rng
    state::UInt32
end

# Advance the generator and return a key below RANGE.
function draw(r::Rng)
    r.state = r.state * UInt32(1664525) + UInt32(1013904223)
    return (r.state >> 8) % RANGE
end

# A key's name: a syllable for each of its base-16 digits, least significant
# first, and at least three.
function name(key::UInt32)
    io = IOBuffer()
    rest = key
    digits = 0
    while rest > 0 || digits < 3
        print(io, SYLLABLES[(rest & 15) + 1])
        rest >>= 4
        digits += 1
    end
    return String(take!(io))
end

function int_map(r::Rng)
    m = Dict{UInt32,UInt32}()
    for i in 0:INSERTS-1
        m[draw(r)] = UInt32(i)
    end
    total = UInt32(0)
    for _ in 1:PROBES
        v = get(m, draw(r), nothing)
        if v !== nothing
            total += v + UInt32(1)
        end
    end
    for _ in 1:REMOVES
        delete!(m, draw(r))
    end
    for (k, v) in m
        total += k * UInt32(31) + v
    end
    return length(m), total
end

function string_map(r::Rng, names::Vector{String})
    m = Dict{String,UInt32}()
    for i in 0:INSERTS-1
        m[names[draw(r) + 1]] = UInt32(i)
    end
    total = UInt32(0)
    for _ in 1:PROBES
        v = get(m, names[draw(r) + 1], nothing)
        if v !== nothing
            total += v + UInt32(1)
        end
    end
    for _ in 1:REMOVES
        delete!(m, names[draw(r) + 1])
    end
    for (k, v) in m
        total += UInt32(ncodeunits(k)) * UInt32(31) + v
    end
    return length(m), total
end

function int_set(r::Rng)
    s = Set{UInt32}()
    for _ in 1:INSERTS
        push!(s, draw(r))
    end
    total = UInt32(0)
    for _ in 1:PROBES
        if draw(r) in s
            total += UInt32(1)
        end
    end
    for _ in 1:REMOVES
        delete!(s, draw(r))
    end
    for k in s
        total += k
    end
    return length(s), total
end

function main()
    names = [name(key) for key in UInt32(0):RANGE-UInt32(1)]
    r = Rng(UInt32(12345))
    total = UInt32(0)
    ints = strings = elems = 0
    for _ in 1:ROUNDS
        ints, s = int_map(r)
        total += s
        strings, s = string_map(r, names)
        total += s
        elems, s = int_set(r)
        total += s
    end
    println("($ints, $strings, $elems, $total)")
end

main()
