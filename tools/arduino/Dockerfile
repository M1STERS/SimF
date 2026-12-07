# The tools of SimF's tests that compile firmware from source code: arduino-cli with the
# Arduino AVR core, and Rust to run those tests. `cargo xtask regen-arduino` records,
# with it, the arduino-cli outputs that the tests without arduino-cli parse
# (crates/simf-mcu/tests/arduino); `cargo xtask test-arduino` runs the tests that need
# arduino-cli in it. Docker is needed only then.
#
# Rust 1.88.0 (SimF's minimum version) on Debian 12 (bookworm), the official image as
# pushed on 2025-07-23, pinned by the digest of its multi-platform index.
FROM rust:1.88.0-slim-bookworm@sha256:38bc5a86d998772d4aec2348656ed21438d20fcdce2795b56ca434cf21430d89

# arduino-cli 1.5.1 (released 2026-06-05), checked against the SHA-256 of its release's
# checksum file (1.5.1-checksums.txt).
ADD --checksum=sha256:28a8e119c498a25607821c36cb2dc49e8463941b261a0d99091baa7bc692dd2b \
    https://github.com/arduino/arduino-cli/releases/download/v1.5.1/arduino-cli_1.5.1_Linux_64bit.tar.gz \
    /tmp/arduino-cli.tar.gz

# The Arduino AVR core 1.8.8 and the tools it names (avr-gcc 7.3.0-atmel3.6.1-arduino7),
# which arduino-cli checks against the checksums of Arduino's signed package index.
RUN tar -xzf /tmp/arduino-cli.tar.gz -C /usr/local/bin arduino-cli \
 && rm /tmp/arduino-cli.tar.gz \
 && arduino-cli core update-index \
 && arduino-cli core install arduino:avr@1.8.8 \
 && arduino-cli version \
 && arduino-cli core list
