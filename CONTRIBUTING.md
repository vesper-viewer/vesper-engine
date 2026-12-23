# Contributing to Vesper Engine

1. Follow the [development setup](README.md#development).
2. Work on a branch. Run `scripts/check` and `cargo test --workspace --all-features --locked`.
3. Sign off each commit with `git commit -s`. Your sign-off certifies the [Developer Certificate of Origin](https://developercertificate.org/). There is no separate contributor agreement.
4. Open a pull request against `main`. Describe what changed and how you verified it.

## Code and dependencies

Submit code under the [Mozilla Public License 2.0](LICENSE). Credit any adapted code and retain its required notices. Include the source URL and license in the pull request.

Use original implementations for Second Life behavior. Do not copy or translate GPL, AGPL or LGPL code. Check dependency licenses against [deny.toml](deny.toml) before adding a crate.

## Release versions

Use `0.x.x` before 1.0. The initial version is `0.1.0`. Change the version when preparing a release.

- For a breaking change, increment the minor version and reset the patch to zero. For example, `0.1.3` becomes `0.2.0`.
- For every other release, including compatible features and fixes, increment the patch. For example, `0.1.3` becomes `0.1.4`.
