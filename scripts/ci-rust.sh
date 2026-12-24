#!/usr/bin/env bash
# Keep package and feature selection identical for build and test invocations.
set -euo pipefail
cd "$(dirname "$0")/.."

suite=${1:?Usage: ci-rust.sh rust|native|cloud|cloud-compat}
build=(--locked --profile ci)
# Callers can bound test concurrency with CI_TEST_THREADS.
tests=(--locked --cargo-profile ci --profile ci --test-threads "${CI_TEST_THREADS:-16}")
case "$suite" in
  rust)
    packages=(zuse-analytics zuse-automations zuse-cli zuse-client zuse-commands zuse-control zuse-doc
      zuse-engine zuse-handoff zuse-harness zuse-harness-extensions zuse-i18n zuse-mcp zuse-model
      zuse-model-accounts zuse-orb zuse-plugins zuse-protocol zuse-providers zuse-relay
      zuse-remote zuse-rpc zuse-serve zuse-sync zuse-update zuse-voice-session)
    args=(--features zuse-providers/native-fixture,zuse-sync/mock-server)
    for package in "${packages[@]}"; do args+=(-p "$package"); done
    # The command sandbox tests check nothing on a kernel without Landlock.
    # Where the kernel has it, make a sandbox that can't start fail the build.
    if grep -qw landlock /sys/kernel/security/lsm 2>/dev/null; then
      export ZUSE_REQUIRE_SANDBOX=1
    else
      echo '::notice::This runner has no Landlock, so the command sandbox tests checked nothing.'
    fi
    cargo build "${build[@]}" "${args[@]}" --tests --bin zuse-cli --bin zuse-control --example control_types
    cargo nextest run "${tests[@]}" "${args[@]}"
    target/ci/examples/control_types --check
    ;;
  native)
    # Building test harnesses also type-checks the desktop and standalone binaries.
    native_filter=()
    if [ -n "${CI_NATIVE_TEST_FILTER:-}" ]; then
      native_filter=(-E "$CI_NATIVE_TEST_FILTER")
    fi
    cargo nextest run "${tests[@]}" --lib --bins -p zuse -p zuse-cli -p zuse-relay \
      -p zuse-remote -p zuse-ui -p zuse-viewport -p zuse-text "${native_filter[@]}"
    ;;
  cloud|cloud-compat)
    # Guests inherit this directory, preserving the shared-volume effect guard
    # within one test while unrelated fixtures can reuse their workspace IDs.
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="python3 $PWD/scripts/ci_test_runner.py"
    args=(-p zuse-cloud -p zuse-cloud-runtime -p zuse-cloud-projection
      -p zuse-cloud-api -p zuse-cloud-guest -p zuse-client -p zuse-protocol -p zuse-message-trace
      --features zuse-cloud/runtime-acceptance,zuse-cloud-runtime/engine,zuse-message-trace/postgres)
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
