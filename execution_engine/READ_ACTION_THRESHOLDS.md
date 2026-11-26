# Reading account action thresholds from Wasm V1

This development patch adds
`casper_contract::contract_api::runtime::read_action_thresholds(AccountHash)`.
Its base is `feat-evm` revision `d6e143633e6fdb142149f3d266ce44bf3d749e85`.
The implementation branch is `codex/read-action-thresholds`. Obtain the immutable
revision to pin with `git rev-parse codex/read-action-thresholds` in this checkout.

The reader works from session code and stored Wasm V1 contracts, including calls
by unrelated relayers. It reads the specified account's current execution state
and returns `casper_types::addressable_entity::ActionThresholds`. Legacy accounts
retain their deployment and key-management thresholds and report upgrade
management as the compatibility value `1`, since legacy accounts do not store
that field. Missing accounts revert with `ApiError::ValueNotFound`.

The host buffer carries exactly three bytes in the existing serialization order:
deployment, upgrade management, key management. Its CL type is
`Tuple3([U8, U8, U8])`. The raw host function takes the serialized 32-byte
`AccountHash`, its length, and a Wasm32 output pointer for the payload length.
It uses the existing API status convention and never overwrites an occupied
buffer. Malformed state and invalid memory accesses propagate existing execution
errors. The wrapper consumes the host buffer before returning.

The new function index is appended after the existing indices. For this
development patch, gas uses the `read_value` host-function schedule with
`[account_hash_ptr, account_hash_size, result_size_ptr]`; it is charged before
memory access and account lookup. No chainspec field or activation policy is
added.

## Using the patched crates from another Cargo workspace

For local development, use one checkout for the contract, types, engine, storage,
and engine test support. In the consumer workspace's root `Cargo.toml`, patch all
of these registry crates together (replace `/path/to/casper-node`):

```toml
[patch.crates-io]
casper-contract = { path = "/path/to/casper-node/smart_contracts/contract" }
casper-types = { path = "/path/to/casper-node/types" }
casper-execution-engine = { path = "/path/to/casper-node/execution_engine" }
casper-storage = { path = "/path/to/casper-node/storage" }
casper-engine-test-support = { path = "/path/to/casper-node/execution_engine_testing/test_support" }
```

Use compatible versions in the relevant member manifests. The contract member
needs `casper-contract = "5.1.1"` and `casper-types = { version = "7.0.0",
default-features = false }`. The host-side test member needs
`casper-engine-test-support = "9.0.0"` and `casper-types = "7.0.0"` in its
development dependencies. If it imports engine or storage APIs directly, use
`casper-execution-engine = "9.0.0"` and `casper-storage = "5.0.0"` too. These are
the versions at the patch's base, not a claim of compatibility with other major
versions. Existing consumers using another Casper major version must align their
dependencies and source APIs before using this patch.

Run `cargo update` in the consumer to update its lockfile, then inspect
`cargo tree -d` and `cargo tree -i casper-types@7.0.0`. Ensure the relevant
dependencies resolve to the patched checkout. A `[patch.crates-io]` table does
not replace dependencies from a different Git source or an explicit path. Align
those declarations too, or patch their actual source at the workspace root.
Patches in dependency manifests are ignored by Cargo.

For reproducible Git consumption after publishing this commit to your fork,
replace each path above with `git = "https://github.com/YOUR_FORK/casper-node"`
and `rev = "FULL_PATCH_COMMIT"`. Use the same full revision for all five crates.
Keep the consumer's `Cargo.lock` under version control. This local patch is not
automatically pushed or published.

Contract code can then call:

```rust
let keys = casper_contract::contract_api::runtime::read_associated_keys(holder);
let thresholds = casper_contract::contract_api::runtime::read_action_thresholds(holder);
```

Build consumer contracts with the pinned Rust `1.98.1` toolchain and the
`wasm32v1-none` target, matching this checkout's
`smart_contracts/contracts/.cargo/config.toml` and Makefile Wasm flags. For
host-side tests, generate this checkout's local chainspec with
`./generate-chainspec.sh` and build the consumer's Wasm fixtures. Pass absolute
Wasm file paths to `ExecuteRequestBuilder::standard` if the files are outside
the node's standard fixture locations. A consumer may use `LmdbWasmTestBuilder`
with the patched engine test support to execute the imports locally.

A patched contract crate alone cannot supply a host import. Execution requires
this patched engine or node; public networks require upstream release and
activation decisions. This patch does not implement CEP-3009, signature
verification, token entry points, wallets, or relayers.

## Validation

Use the pinned toolchain. Install its `rustfmt`, `clippy`, and `wasm32v1-none`
components and provide the checkout's normal native build prerequisites. Run:

```sh
./generate-chainspec.sh
make format
make check-format
cargo test --locked -p casper-types action_thresholds
make build-contracts-rs
make build-contract-rs/read-associated-keys build-contract-rs/read-action-thresholds
cargo test --locked -p casper-engine-tests read_action_thresholds -- --ignored
cargo test --locked -p casper-engine-tests should_read_associated_keys -- --ignored
cargo test --locked -p casper-execution-engine resolvers
make check-no-default-features check-std-features check-testing-features
cargo check --locked -p casper-contract --no-default-features
make lint ALL_CONTRACTS=read-action-thresholds
```

The workspace glob and Makefile contract discovery automatically register the
new `read-action-thresholds` package; `Cargo.lock` records its local dependencies.
Integration tests follow the repository's ignored-test convention and must be
run explicitly as shown above.

The new integration tests cover both account representations, exact non-default
thresholds, unrelated callers, stored-contract relayers, consecutive readers in
both orders, permission updates, missing accounts, occupied buffers, malformed
input and redirects, unexpected stored values, invalid memory with rollback,
and the reused gas schedule. The stored-contract composition fixture checks
signer membership and distinct-key weight, including insufficient weight,
duplicates, removed keys, and a present zero-weight key. It does not perform
cryptography.

Validated with Rust `1.98.1` on macOS ARM64:

| Command | Result |
| --- | --- |
| `./generate-chainspec.sh` | Passed |
| `make format check-format` | Passed |
| `cargo test -p casper-types action_thresholds` | 10 passed |
| `make build-contracts-rs` | Passed; all repository Wasm V1 fixtures built |
| `make build-contract-rs/read-action-thresholds build-contract-rs/read-associated-keys` | Passed |
| `cargo test --locked -p casper-engine-tests read_action_thresholds -- --ignored` | 7 passed; includes both storage representations |
| `cargo test --locked -p casper-engine-tests should_read_associated_keys -- --ignored` | 1 passed |
| `cargo test --locked -p casper-execution-engine resolvers` | 5 passed |
| `cargo check --locked -p casper-types --all-targets --no-default-features` | Passed |
| `make check-std-features check-testing-features` | Passed; with and without default features |
| `cargo check --locked -p casper-contract --no-default-features` | Passed |
| `make lint ALL_CONTRACTS=read-action-thresholds` | Passed; new fixture plus workspace default, all-feature, no-default-feature, and contract lint targets |
| `git diff --check` | Passed |

The previously missing pinned toolchain, Wasm target, local chainspec, and Wasm
fixtures were installed or generated. Initial sandboxed downloads encountered
DNS failures; dependency downloads and builds succeeded when retried with network
access. No validation remained blocked. The testing-feature checks emit unused
code/import warnings in existing `casper-types` generators. Lint reports an
existing `chunks_exact` warning in `execution_engine/benches/alt_bn128.rs` and a
dependency future-compatibility warning for `proc-macro-error2`. No warnings were
reported in the new reader or its fixtures. This is targeted validation, not a
run of every repository test.
