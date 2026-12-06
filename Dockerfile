# syntax=docker/dockerfile:1

FROM rust:1.85-bookworm AS builder
WORKDIR /app

COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY assets ./assets

RUN cargo build --release --locked

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=builder /app/target/release/rust-k8s-tailscale-panel /usr/local/bin/rust-k8s-tailscale-panel

USER 65532:65532
EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/rust-k8s-tailscale-panel"]
