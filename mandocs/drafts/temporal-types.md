Let's implement date time types,
mostly according to research-temporal-types.md.

The types are
`date`,
`time`,
`datetime`,
`timestamp`,
`duration`,
`span`.

But instead of taking up those words as expressions,
lets prefix the literals with a single temporal sigil,
perhaps `#`:

```datalove
: date / #2024-06-19
: time / #14:30:00
: time / #14:30:00.123456789
: datetime / #2024-06-19T14:30:00
: datetime / #2024-06-19T14:30:00.5
: timestamp / #2024-06-19T14:30:00Z
: timestamp / #2024-06-19T14:30:00.123456789Z
: duration / #PT1H30M
: duration / #-PT5S
: span / #P1Y2M3DT4H5M6S
: span / #-P1Y
```

`@` would maybe be more intuitive, but already means "adapt".

Lets make all operations runtime functions,
even if we end up optimizing some of them in the backends.
To start with we can have no ops and do all ops through sys/std.