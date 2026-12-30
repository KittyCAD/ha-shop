set shell := ["bash", "-euo", "pipefail", "-c"]

default: check

public-tree:
    uv run --frozen python scripts/check-public-tree

versions:
    uv run --frozen python scripts/check-release

openapi:
    mkdir -p openapi
    cargo run --locked --bin shop-server -- --openapi openapi/api.json

rust:
    cargo fmt --all --check
    cargo-clippy clippy --locked --all-targets -- -D warnings
    cargo test --locked --all-features
    cargo run --locked --bin shop-server -- --openapi target/current-api.json
    diff -u openapi/api.json target/current-api.json

integration-zip:
    uv run --frozen python scripts/build-integration

ha: integration-zip
    cargo build --locked
    uv run --frozen ruff check custom_components tests_ha tests_frontend scripts fusion tests_fusion
    uv run --frozen ruff format --check custom_components tests_ha tests_frontend scripts fusion tests_fusion
    uv run --frozen ty check --error-on-warning custom_components tests_ha tests_frontend fusion/ShopSync/sync.py tests_fusion
    uv run --frozen pytest -q tests_ha tests_fusion

check: public-tree versions rust ha
    actionlint
    shellcheck scripts/container-smoke ha-shop/docker-entrypoint.sh

test: check

security:
    cargo deny check advisories licenses sources

container:
    docker build --tag ha-shop:smoke .
    scripts/container-smoke ha-shop:smoke
