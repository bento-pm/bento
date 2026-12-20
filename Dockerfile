FROM rust:1-trixie AS build
WORKDIR /bento

# Dependencies first, in their own layer: code changes don't rebuild them.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs \
    && cargo build --release --locked \
    && rm -rf src

# html/ and migrations/ are compiled into the binary (include_str!, sqlx::migrate!).
COPY src ./src
COPY html ./html
COPY migrations ./migrations
RUN touch src/main.rs && cargo build --release --locked

FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tzdata \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /bento
COPY --from=build /bento/target/release/bento .
COPY assets ./assets
# Uploads on local disk by default; the volume mounted here inherits this owner.
RUN mkdir -p /data/uploads && chown 10001 /data/uploads
USER 10001
ENV PORT=8080 STORAGE_FS_PATH=/data/uploads
EXPOSE 8080
CMD ["./bento"]
