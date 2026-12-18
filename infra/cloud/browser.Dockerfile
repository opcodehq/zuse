# Cloud API plus the complete browser client, including paired-computer support.
FROM node:22-bookworm AS browser-node
FROM oven/bun:1.4.4 AS browser-bun
FROM oven/bun:1.3.10 AS executor-runtime

FROM rust:1.99-bookworm AS build
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends cmake libclang-dev libasound2-dev pkg-config && rm -rf /var/lib/apt/lists/*
COPY --from=browser-node /usr/local/bin/node /usr/local/bin/node
COPY --from=browser-bun /usr/local/bin/bun /usr/local/bin/bun
COPY . .
RUN rustup target add wasm32-unknown-unknown
RUN version=$(sed -n '/^name = "wasm-bindgen"$/{n;s/^version = "\(.*\)"/\1/p;}' Cargo.lock) && cargo install wasm-bindgen-cli --locked --version "$version"
RUN cargo build --locked --release -p zuse-cloud-api --features hosted-browser
RUN cd packages/analytics && bun install --frozen-lockfile && cd ../../apps/web-solid && bun install --frozen-lockfile && VITE_ZUSE_HOSTED=1 ZUSE_WEB_BASE=/app/ ZUSE_WEB_OUT=/src/browser-assets bun run build

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl git zlib1g libstdc++6 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home zuse \
    && install -d -o 10001 -g 10001 -m 700 /var/lib/zuse/recovery
COPY --from=build /src/target/release/zuse-cloud-api /usr/local/bin/zuse-cloud-api
COPY --from=build /src/browser-assets /opt/zuse/browser
COPY --from=executor-runtime /usr/local/bin/bun /usr/local/bin/bun
COPY packages/executor-v2/vendor/runtime.mjs packages/executor-v2/vendor/host.mjs /opt/zuse/executor/vendor/
ENV ZUSE_CLOUD_EXECUTOR_SCRIPT=/opt/zuse/executor/vendor/host.mjs
ENV ZUSE_CLOUD_BROWSER_ASSETS=/opt/zuse/browser
ENV ZUSE_CLOUD_LISTEN=0.0.0.0:8080
USER 10001:10001
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/zuse-cloud-api"]
CMD ["serve"]
