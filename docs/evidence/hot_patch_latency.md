# Live literal patch latency

Local measurement on the Windows development host. The number covers
`apply_patch` through the next recomposition driven by
`ComposeTestRule::recomposition`; it does not include a Cargo build.

| Run | Patch to recomposed tree |
| --- | --- |
| A | 512.7 µs |
| B | 143.8 µs |

Command:

```text
cargo test -p cranpose --features hot-reload --test hot_patch -- --nocapture
```

The test prints the elapsed time from `apply_patch` to the recomposition that
carries the new value. Both legs passed. The spread is scheduler noise on this
host; no second measurement was run once the answer was clear.

Device matrix: this evidence is Windows host only. Slowest shipped device
numbers belong to the nightly lane and are not claimed here.
