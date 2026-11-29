# Contributing

Thank you for helping! This project is for people who find computers
intimidating, so **kindness and clarity matter as much as code**.

## Good first contributions

- **A new persona:** a TOML file in `tools/persona-test/personas/`. Describe a
  real kind of person and what a good session means for them. No Rust needed.
- **Wording:** if a sentence would confuse your grandmother, it's a bug.
- **Distribution support:** package names in `src/catalog.rs`, Flathub IDs, and
  reports from NixOS, Qubes OS or gaming distributions (see docs/TESTING.md).
- **Translations:** French is in [`i18n/fr.txt`](i18n/fr.txt). Each entry is
  an `en:` line (the exact English sentence) followed by its `fr:` line. Keep
  `{placeholders}` unchanged and use non-breaking spaces where French typography
  needs them. A missing sentence just stays in English. A new language needs a
  new file and a few lines in `src/i18n.rs`; open an issue first.

## Ground rules for code

1. Anything that changes the system goes through a typed `Action` in
   `src/actions.rs`, with validated inputs, no shell, and a plain-language
   description (`describe_simple`). Add a unit test for the validation.
2. Detection stays read-only, and advice stays pure (testable without a
   machine).
3. The AI never decides actions. If you use its output, map it onto a closed
   set.
4. New questions need a stable prompt ID and a help text for "what does that
   mean?". Use `ui::ask_yes_no` and friends.
5. Beginners must not see jargon outside "Technical details". `persona-test`
   checks this.

Before opening a pull request:

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check          # optional locally: vulnerabilities, licenses (cargo install cargo-deny)
```

If your change affects the conversation, run the relevant personas in dry-run
mode (docs/TESTING.md, section 3) and mention the result.
