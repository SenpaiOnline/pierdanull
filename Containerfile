ARG RUST_VERSION=1.99
FROM docker.io/library/rust:${RUST_VERSION}-alpine AS builder
WORKDIR /usr/src/app
RUN apk add --no-cache musl-dev gcc
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && touch src/main.rs && cargo fetch --locked && rm -rf src
COPY src ./src
ARG TARGET_CPU=""
RUN target="$(rustc -vV | sed -n 's/^host: //p')" && \
    upper_target="$(printf '%s' "$target" | tr '-' '_' | tr 'a-z' 'A-Z')" && \
    flags="-Ctarget-feature=+crt-static" && \
    if [ -n "$TARGET_CPU" ]; then flags="$flags -Ctarget-cpu=$TARGET_CPU"; fi && \
    export "CARGO_TARGET_${upper_target}_RUSTFLAGS=$flags" && \
    cargo build --release --locked --offline --target "$target" && \
    cp "target/$target/release/pierdanull" /usr/local/bin/pierdanull

FROM scratch
USER 65534:65534
COPY --from=builder /usr/local/bin/pierdanull /usr/local/bin/pierdanull
ENTRYPOINT ["/usr/local/bin/pierdanull"]
