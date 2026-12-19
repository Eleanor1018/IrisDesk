FROM rust:1.96.0-bookworm AS builder
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
RUN cargo build --release --locked

FROM debian:bookworm-slim
COPY --from=builder /build/target/release/iris-presence /usr/local/bin/
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/iris-presence"]
