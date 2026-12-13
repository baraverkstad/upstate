FROM rust:latest

ARG DATE
ARG COMMIT
ARG VERSION

RUN rustup target add \
        arm-unknown-linux-musleabihf \
        armv7-unknown-linux-musleabihf \
        aarch64-unknown-linux-musl \
        x86_64-unknown-linux-musl

COPY cross-build/config.toml /usr/local/cargo/config.toml

WORKDIR /workspace

ENV DATE=${DATE} COMMIT=${COMMIT} VERSION=${VERSION}

CMD ["cargo", "build", "--release", \
     "--target", "arm-unknown-linux-musleabihf", \
     "--target", "armv7-unknown-linux-musleabihf", \
     "--target", "aarch64-unknown-linux-musl", \
     "--target", "x86_64-unknown-linux-musl"]
