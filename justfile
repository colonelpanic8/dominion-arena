default:
    @just --list

# The set modules are declared by the `sets!` macro, where `cargo fmt` does not find them.
sets := "crates/dominion-engine/src/cards/*.rs"

fmt:
    cargo fmt --all
    rustfmt --edition 2024 {{sets}}
    alejandra -q flake.nix

fmt-check:
    cargo fmt --all -- --check
    rustfmt --edition 2024 --check {{sets}}
    alejandra -q --check flake.nix

clippy:
    cargo clippy --workspace --all-targets -- -D warnings
    cargo clippy -p dominion-web --target wasm32-unknown-unknown --features web -- -D warnings

test:
    cargo test --workspace

build:
    cargo build --workspace

test-web-finalizer:
    python3 -B tools/test_finalize_web.py

check: fmt-check clippy test-web-finalizer test

# Check the TLA+ models, or replay the original failures with --traces.
model-check *args:
    nix shell --inputs-from . nixpkgs#tlaplus --command bash tools/tla/check.sh {{args}}

# Write the example streams of protocol/events.md again from the current code.
events-examples:
    EVENTS_EXAMPLES=write cargo test -p dominion-agent --test spec_examples the_examples_are_what_the_generator_writes

# Copy the agent-view@2 schema from a dominion-playbook checkout.
sync-protocol playbook="../dominion-playbook":
    cp {{playbook}}/protocol/agent-view.schema.json crates/dominion-agent/protocol/

web_out := "target/web-client"

# Build the web client (release) into target/web-client.
web-build:
    #!/usr/bin/env bash
    set -euo pipefail
    rm -rf target/dx/dominion-web/release/web/public
    (cd crates/dominion-web && dx build --release --profile wasm-release --debug-symbols false --platform web --package dominion-web --features web)
    python3 tools/finalize_web.py target/dx/dominion-web/release/web/public
    rm -rf {{web_out}}
    cp -r target/dx/dominion-web/release/web/public {{web_out}}
    echo "web client: {{web_out}}"

# Score our table against dominion.games' own 2.3.7 client on the same games
# (tools/parity/README.md): builds the server and web client, then runs every scenario.
parity *args: web-build
    cargo build -p dominion-server --bin dominion
    nix develop .#parity -c node tools/parity/run.mjs {{args}}

# Which cards the official transport carries through random games:
# just transport-survey out.json [sets or cards, comma-separated]
transport-survey out only="" seeds="3":
    DOMINION_TRANSPORT_SURVEY={{out}} SURVEY_ONLY={{only}} SURVEY_SEEDS={{seeds}} \
      cargo test --release -p dominion-server --lib official_host::projection::survey -- --ignored --nocapture

# Build the web client and serve it: dominion serve --web-dir target/web-client [args].
web-serve *args: web-build
    cargo run --release -p dominion-server -- serve --web-dir {{web_out}} {{args}}

# dx's dev server with hot reload, proxying /api and the asset cache to a dominion server.
web-dev server="127.0.0.1:7317" *args:
    #!/usr/bin/env bash
    set -euo pipefail
    cd crates/dominion-web
    # dx reads proxies only from Dioxus.toml: add them for this run.
    saved=$(mktemp)
    cp Dioxus.toml "$saved"
    trap 'cp "$saved" Dioxus.toml; rm -f "$saved"' EXIT
    for path in api/ assets/images/ assets/fonts/ assets/sounds/ assets/manifest.json; do
        printf '\n[[web.proxy]]\nbackend = "http://%s/%s"\n' "{{server}}" "$path" >> Dioxus.toml
    done
    dx serve --platform web --package dominion-web --features web {{args}}

# The integration test owns its ephemeral listener and synthetic Arena accounts.
official-client-proof bundle output mixed="0":
    DOMINION_ORIGINAL_BUNDLE="{{bundle}}" DOMINION_ORIGINAL_EVIDENCE="{{output}}" DOMINION_ORIGINAL_MIXED="{{mixed}}" cargo test -p dominion-server --test official_lifecycle original_consumer_lifecycle_and_rules -- --ignored --nocapture
