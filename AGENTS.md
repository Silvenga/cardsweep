# cardsweep

## Preflight

- Load `conventions-rust` and `conventions-writing` skills.
- Read the README.md in the root.

## Conventions

- Write code for Linux/amd64.

## Verification

At the end of each round of changes, run the following commands:

- `cargo fmt`
- `cargo clippy --all-targets --all-features -- -D warnings`
- `cargo test --all-targets --all-features`

We expect no errors or warnings. All tests should pass in under 1 second (longer suggests an issue).
