.PHONY: all test build-rust kernel opencode rootfs iso run run-iso run-disk clean

all:
	@./scripts/build-all.sh

test:
	cargo test --workspace

build-rust:
	cargo build --release --target x86_64-unknown-linux-musl

kernel:
	@./scripts/fetch-kernel.sh

kernel-from-source:
	@./scripts/fetch-kernel.sh --from-source

opencode:
	@./scripts/fetch-opencode.sh

rootfs:
	@./scripts/build-rootfs.sh

iso:
	@./scripts/build-iso.sh

run:
	@./scripts/run-qemu.sh

run-iso:
	@./scripts/run-qemu.sh --iso

run-disk:
	@./scripts/run-qemu.sh --with-disk

clean:
	rm -rf build dist target
