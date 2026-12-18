## Summary

<!-- Briefly describe what this PR does and why. -->

## Changes

<!-- Group key changes into clear, scannable bullet points. -->

-

## Trying it out

<!-- Mention any examples, demo pages, or steps reviewers can use to try this out. -->

```sh
cargo run -p damirror --example code_ide
```

## Checklist

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace` (including headless GPUI tests where applicable)
- [ ] `cargo check --target wasm32-unknown-unknown --workspace --lib`
- [ ] `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`
- [ ] Docs / examples updated if public APIs changed
