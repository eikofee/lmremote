FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN cargo build --release
FROM alpine:3
COPY --from=build /src/target/release/lmremote /usr/local/bin/lmremote
ENV HUB_CONFIG=/data/hub.json
VOLUME /data
CMD ["lmremote", "hub"]
