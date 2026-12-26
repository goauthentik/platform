#!/bin/sh
# RUSTC_WORKSPACE_WRAPPER for the e2e builds: records coverage for our own crates only.
#
# With -C instrument-coverage in RUSTFLAGS, all dependencies are instrumented too, which is slow
# and prevents sharing their build cache with the release builds.
case " $* " in
# Generated, and by far the largest crate. Not optimized either, that takes most of the build.
*" --crate-name ak_api_cli "*)
    exec "$@" -C opt-level=0 -C debuginfo=0
    ;;
# Don't run in the tests
*" --crate-name build_script_build "* | *" --crate-type proc-macro "*)
    exec "$@"
    ;;
esac
# Counter relocation is required by %c in containers/e2e/coverage.conf.
exec "$@" -C codegen-units=1 -C instrument-coverage -C llvm-args=-runtime-counter-relocation
