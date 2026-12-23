FROM rust:1.94-alpine AS builder

WORKDIR /build

RUN apk add --no-cache musl-dev pkgconfig

COPY Cargo.toml Cargo.lock ./
COPY src/ ./src/
COPY migrations/ ./migrations/
COPY templates/ ./templates/
COPY static/ ./static/
RUN cargo build --release --locked

FROM alpine:3.21 AS runtime

RUN apk add --no-cache ca-certificates

WORKDIR /app

COPY --from=builder /build/target/release/my-analytics .
COPY --from=builder /build/migrations/ ./migrations/
COPY --from=builder /build/templates/ ./templates/

RUN mkdir -p /app/data

EXPOSE 3000

ENV HOST=0.0.0.0
ENV PORT=3000
ENV DATABASE_URL=sqlite:///app/data/my-analytics.db
ENV RUST_LOG=my_analytics=debug,tower_http=debug

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
  CMD [ "sh", "-c", "wget -qO- http://localhost:3000/health > /dev/null 2>&1 || exit 1" ]

ENTRYPOINT ["./my-analytics"]
