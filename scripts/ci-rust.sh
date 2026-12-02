#!/usr/bin/env bash
# Keep package and feature selection identical for build and test invocations.
set -euo pipefail
cd "$(dirname "$0")/.."

suite=${1:?Usage: ci-rust.sh rust-core|rust-engine|rust-engine-tests|native-ui|native-app|cloud|cloud-compat}
build=(--locked --profile ci)
# Most Rust tests wait on I/O, so 16 threads overlap them even on 4 cores.
tests=(--locked --cargo-profile ci --profile ci --test-threads "${CI_TEST_THREADS:-16}")
# GPUI tests are CPU-bound: more threads than cores starves them into timeouts.
gpui_tests=(--locked --cargo-profile ci --profile ci --test-threads "${CI_TEST_THREADS:-$(nproc)}")
# The Rust and desktop suites are split so each CI job compiles less: the
# engine alone is as much source as every other crate combined.
case "$suite" in
  rust-core)
    packages=(zuse-analytics zuse-client zuse-doc zuse-harness zuse-harness-extensions
      zuse-i18n zuse-mcp zuse-model zuse-model-accounts zuse-orb zuse-plugins
      zuse-protocol zuse-providers zuse-relay zuse-remote zuse-rpc zuse-serve zuse-sync
      zuse-update zuse-voice-session)
    args=(--features zuse-providers/native-fixture,zuse-sync/mock-server)
    for package in "${packages[@]}"; do args+=(-p "$package"); done
    cargo build "${build[@]}" "${args[@]}" --tests --example control_types
    cargo nextest run "${tests[@]}" "${args[@]}"
    target/ci/examples/control_types --check
    ;;
  rust-engine)
    cargo nextest run "${tests[@]}" -p zuse-engine --lib
    ;;
  rust-engine-tests)
    # Engine integration tests plus the binaries built on the engine; the SDK
    # engine tests run against zuse-cli and zuse-control afterwards.
    args=(-p zuse-engine -p zuse-cli -p zuse-commands -p zuse-control --bins --test '*')
    cargo build "${build[@]}" "${args[@]}"
    cargo nextest run "${tests[@]}" "${args[@]}"
    # zuse-commands' unit tests: --lib here would also build the engine's.
    # Selecting sync and providers with the engine's dev-dependency features
    # keeps every crate's features identical, so nothing above is rebuilt.
    cargo nextest run "${tests[@]}" --lib -p zuse-commands -p zuse-sync -p zuse-providers \
      --features zuse-sync/mock-server,zuse-providers/installer-fixture -E 'package(zuse-commands)'
    ;;
  native-ui)
    # CI_PARTITION (hash:1/2, hash:2/2) splits the UI tests across jobs.
    cargo nextest run "${gpui_tests[@]}" -p zuse-ui --lib ${CI_PARTITION:+--partition "$CI_PARTITION"}
    ;;
  native-app)
    # Building the test harness also type-checks the desktop binary; the rust
    # suites already test the standalone binaries.
    cargo nextest run "${gpui_tests[@]}" --lib --bins -p zuse -p zuse-viewport -p zuse-text
    ;;
  cloud|cloud-compat)
    # Guests inherit this directory, preserving the shared-volume effect guard
    # within one test while unrelated fixtures can reuse their workspace IDs.
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="python3 $PWD/scripts/ci_test_runner.py"
    args=(-p zuse-cloud -p zuse-cloud-runtime -p zuse-cloud-projection
      -p zuse-cloud-api -p zuse-cloud-guest -p zuse-client -p zuse-protocol
      --features zuse-cloud/runtime-acceptance,zuse-cloud-runtime/engine)
    if [ "$suite" = cloud ]; then
      cargo build "${build[@]}" "${args[@]}" --tests --bins
      # Keep cloud's opt-in PostgreSQL/guest tests enabled. Other packages retain
      # their normal ignore policy, including subprocess-only projection helpers.
      cloud='(package(zuse-cloud) | package(zuse-cloud-runtime)) & !test(rust_cloud_composer_launch_close_and_reopen)'
      if [ "${CI_SERIAL_POSTGRES:-}" = 1 ]; then
        # Smaller runners: the PostgreSQL acceptance guests collide even two at
        # a time, so that binary runs alone, one test at a time.
        postgres='package(zuse-cloud) & binary(postgres)'
        status=0
        cargo nextest run "${tests[@]}" "${args[@]}" --run-ignored all -E "$cloud & !($postgres)" || status=$?
        cargo nextest run --locked --cargo-profile ci --profile ci --test-threads 1 "${args[@]}" \
          --run-ignored all -E "$cloud & $postgres" || status=$?
        [ "$status" = 0 ]
      else
        cargo nextest run "${tests[@]}" "${args[@]}" --run-ignored all -E "$cloud"
      fi
      cargo nextest run "${tests[@]}" "${args[@]}" \
        -E '!(package(zuse-cloud) | package(zuse-cloud-runtime))'
      cargo test "${build[@]}" "${args[@]}" --doc
    else
      # Only the PostgreSQL integration binary runs against released guests;
      # don't compile unrelated package and unit-test harnesses for this matrix.
      cargo nextest run "${tests[@]}" -p zuse-cloud --test postgres \
        --features zuse-cloud/runtime-acceptance,zuse-cloud-runtime/engine --run-ignored only \
        -E 'package(zuse-cloud) & binary(postgres) & (test(rust_cloud) | test(recovery_acceptance)) & !test(rust_cloud_composer_launch_close_and_reopen)'
    fi
    ;;
  *) printf 'Unknown CI suite: %s\n' "$suite" >&2; exit 2 ;;
esac
