# cranpose-script

Reusable, pure-Rust declarative live-UI scripting runtime layered on Cranpose.

`cranpose-script` executes sandboxed CranScript programs directly inside
Cranpose's reactive composition tree (`Column`, `Row`, `Box`, `Text`, `Button`,
`TextField`, `Canvas`, `LazyColumn`, chainable `Modifier` builders, springs,
and tweens) with strict step budgets, extensible precompiled [`ControlPack`]
bindings, and opaque per-session [`DynamicShaderHandle`] shader bindings.

- **Zero default-feature cost**: apps pay for `cranpose-script` only when they
  opt into the crate, and `cranpose-liquid` controls sit behind the opt-in
  `liquid` feature (`LiquidControlPack`).
- **Pure Rust and portable**: no `unsafe`, no hardware or kernel hooks, and no
  process-wide mutable singletons so desktop CI tests and sandboxed OS
  processes share the exact same runtime.
