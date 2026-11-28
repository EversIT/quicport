# Contributing

Thanks for helping. quicport aims to stay small: two binaries, one config
file, no database. Changes that keep it that way and come with tests are the
easiest to merge.

By taking part you agree to the [Code of Conduct](CODE_OF_CONDUCT.md). Please
report security problems privately as described in [SECURITY.md](SECURITY.md),
not as a public issue.

## Ways to contribute

- **Report a bug** or **suggest a feature** with the issue forms. Search
  first, and include the version (`quicport --version`), your setup and how to
  reproduce it.
- **Ask or share** in [Discussions](https://github.com/EversIT/quicport/discussions):
  questions, setups that work for you, ideas.
- **Improve the docs** in `docs/`. A confusing sentence is a bug.
- **Send code.** Issues labelled
  [`good first issue`](https://github.com/EversIT/quicport/labels/good%20first%20issue)
  are a good start. For anything larger than a fix, open an issue first so we
  can agree on the direction.

## Where things live

| Crate | What it does |
| --- | --- |
| `crates/protocol` | Wire format, framing and messages shared by both sides |
| `crates/server` | `quicport-server`: QUIC listener, HTTP/TCP ingress, control plane, PKI |
| `crates/client` | `quicport`: bootstrap, QUIC connection, forwarding to local services |

`docs/overview.md` explains how the pieces fit together.

## Your first pull request

1. Fork, then branch from `main`.
2. Make the change **with tests** next to the code you touched.
3. Run what CI runs (on Linux, macOS and Windows):
   ```sh
   cargo fmt --all --check
   cargo clippy --workspace --all-targets --locked -- -D warnings
   cargo test --workspace --locked
   ```
4. Open the pull request, fill in the template and say how you tested it.

## What reviewers look for

- **Security first.** Tokens and keys never in logs; anything that comes from
  the network is untrusted; no new listener on a public interface without a
  reason.
- **Small and focused.** One concern per pull request.
- **Readable code.** Names that say what things are, comments that say _why_.
- **Dependencies are a cost.** Add one only when it pays for itself.

## Commit messages

`type(scope): subject`, lower case and imperative, for example
`fix(client): reconnect after the server restarts`. Types: `feat`, `fix`,
`docs`, `chore`, `refactor`, `test`.

## License

By contributing you agree that your contribution is licensed under
[AGPL-3.0-only](LICENSE), like the rest of the project.
