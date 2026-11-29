# persona-test

Plays `pc-setup-assistant` as a specific kind of person, in a real terminal,
then checks that the assistant served them well. A grandmother who has never
used a computer, a teenager who types "yse", someone who refuses everything,
someone easily confused, an expert, a person who prefers to talk...

```sh
cargo build --release --workspace
cd tools/persona-test
../../target/release/persona-test --skip-machine-checks \
  --launch "env {env} ../../target/release/pc-setup-assistant --dry-run --no-llm"
```

Personas are TOML files in [`personas/`](personas). The full guide, including
real runs in VMs, is in [docs/TESTING.md](../../docs/TESTING.md).
