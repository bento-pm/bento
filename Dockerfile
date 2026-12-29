FROM rust:1.100.1-trixie AS build
WORKDIR /bento
# The image's own toolchain, not a download of the one in rust-toolchain.toml.
ENV RUSTUP_TOOLCHAIN=1.100.1
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/bento/target \
    cargo build --release --locked -p bento-server -p bento-git -p bento-slack -p bento-discord -p bento-shell \
    && cp target/release/bento target/release/bento-git target/release/bento-slack target/release/bento-discord \
        target/release/bento-shell /usr/local/bin/

FROM rust:1.100.1-trixie AS web
WORKDIR /bento
ENV RUSTUP_TOOLCHAIN=1.100.1
RUN apt-get update && apt-get install -y --no-install-recommends python3 binaryen brotli && rm -rf /var/lib/apt/lists/* \
    && rustup target add wasm32-unknown-unknown
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/bento/target --mount=type=cache,target=/opt/wasm-bindgen \
    version=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/"/, "", $3); print $3 }' Cargo.lock) \
    && cargo install wasm-bindgen-cli --version "$version" --locked --root /opt/wasm-bindgen \
    && PATH="/opt/wasm-bindgen/bin:$PATH" scripts/app-web --split && cp -r target/web /web

# bento-git, the forge service (#188): `--target bento-git`. It needs no web client, no assets, no disk.
FROM debian:trixie-slim AS bento-git
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/bento-git /usr/local/bin/bento-git
USER 10001
ENV BENTO_GIT_CONFIG=/etc/bento-git/bento-git.toml
EXPOSE 8090
CMD ["bento-git"]

# bento-slack, Bento in a Slack channel (#65): `--target bento-slack`.
FROM debian:trixie-slim AS bento-slack
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/bento-slack /usr/local/bin/bento-slack
USER 10001
ENV BENTO_SLACK_CONFIG=/etc/bento-slack/bento-slack.toml
EXPOSE 8091
CMD ["bento-slack"]

# bento-discord, Bento in Discord (#263): `--target bento-discord`. What it keeps (subscriptions, linked accounts) is
# in its working directory: mount a volume there.
FROM debian:trixie-slim AS bento-discord
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /var/lib/bento-discord && chown 10001:10001 /var/lib/bento-discord
COPY --from=build /usr/local/bin/bento-discord /usr/local/bin/bento-discord
USER 10001
WORKDIR /var/lib/bento-discord
ENV BENTO_DISCORD_CONFIG=/etc/bento-discord/bento-discord.toml
EXPOSE 8092
CMD ["bento-discord"]

# The Linux that the browser boots (#293). It is for aarch64 whatever this machine is.
FROM node:24-trixie AS guest
RUN apt-get update && apt-get install -y --no-install-recommends gpgv patch zstd xz-utils && rm -rf /var/lib/apt/lists/*
RUN case "$(uname -m)" in \
      x86_64) sum=70e49664a74374b48b51e6f3fdfbf437f6395d42509050588bd49abe52ba3d00 ;; \
      aarch64) sum=ea4b09bfb22ec6f6c6ceac57ab63efb6b46e17ab08d21f69f3a48b38e1534f17 ;; \
    esac; curl -fsSLo /tmp/zig.tar.xz "https://ziglang.org/download/0.16.0/zig-$(uname -m)-linux-0.16.0.tar.xz" \
    && echo "$sum  /tmp/zig.tar.xz" | sha256sum -c --quiet \
    && mkdir /opt/zig && tar -xJf /tmp/zig.tar.xz -C /opt/zig --strip-components=1 && rm /tmp/zig.tar.xz \
    && ln -s /opt/zig/zig /usr/local/bin/zig
COPY crates/bento-shell/guest /guest
RUN /guest/build /out

# Its page (#294).
FROM node:24-trixie AS page
RUN npm install -g pnpm@12.31.0
WORKDIR /bento
COPY openapi.json .
COPY crates/bento-shell/web crates/bento-shell/web
RUN cd crates/bento-shell/web && pnpm install --frozen-lockfile && pnpm run build

# bento-shell, agent sessions in the browser (#283): `--target bento-shell`.
FROM debian:trixie-slim AS bento-shell
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/bento-shell /usr/local/bin/bento-shell
COPY --from=page /bento/crates/bento-shell/web/dist /usr/share/bento-shell/web
COPY --from=guest /out /usr/share/bento-shell
USER 10001
ENV BENTO_SHELL_CONFIG=/etc/bento-shell/bento-shell.toml \
    BENTO_SHELL__WEB_DIR=/usr/share/bento-shell/web BENTO_SHELL__IMAGES_DIR=/usr/share/bento-shell/images
EXPOSE 8093
CMD ["bento-shell"]

# The server, the default target.
FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tzdata \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /bento
COPY --from=build /usr/local/bin/bento .
COPY --from=web /web ./web
COPY assets ./assets
# Uploads on local disk by default; the volume mounted here inherits this owner.
RUN install -d -o 10001 /data/uploads
USER 10001
ENV PORT=8080 BENTO__SERVER__WEB_DIR=web STORAGE_FS_PATH=/data/uploads
EXPOSE 8080
# Liveness only: a database outage must not get every replica restarted. `/ready` is for load balancers.
HEALTHCHECK --interval=10s --timeout=5s --start-period=30s CMD ["./bento", "health"]
CMD ["./bento"]
