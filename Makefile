.PHONY: build package check lint test

build:
	cargo build --locked --release --target-dir target

package: build
	COPYFILE_DISABLE=1 tar -czf target/rex-search-$$(rustc --print host-tuple).tar.gz \
		LICENSE README.md -C target/release rex-search

check: lint test

lint:
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings

test:
	cargo test --locked
