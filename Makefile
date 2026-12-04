SHELL := /bin/bash
CONFIG ?= config/local.toml
VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
.PHONY: demo run check test eval fmt lint build release docker clean help
help:
	@echo 'demo run check test eval fmt lint build release docker clean'
demo:
	cargo run --locked -- demo
run:
	cargo run --locked -- --config $(CONFIG) serve
fmt:
	cargo fmt --all
lint:
	cargo clippy --locked --all-targets -- -D warnings
check:
	cargo fmt --all -- --check
	cargo clippy --locked --all-targets -- -D warnings
	cargo test --locked
	python3 -m unittest discover -s scripts -p 'test_*.py'
	cargo run --locked -- eval
test:
	cargo test --locked
eval:
	cargo run --locked -- eval
build:
	cargo build --locked --release
release: check build
	mkdir -p target/release-package
	tar -czf target/release-package/discord-operational-inbox-$(VERSION)-$$(uname -m).tar.gz -C target/release discord-operational-inbox -C ../.. config docs README.md LICENSE
	sha256sum target/release-package/*.tar.gz > target/release-package/SHA256SUMS
docker:
	docker build -t discord-operational-inbox:$(VERSION) .
clean:
	cargo clean
