FROM rust:1-slim-trixie AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked --package price-scout-server

FROM debian:trixie-slim
RUN useradd --system --uid 10001 scout && install -d -o scout /data
COPY --from=build /src/target/release/price-scout-server /usr/local/bin/
USER scout
VOLUME /data
ENV BIND_ADDRESS=0.0.0.0:8080 DATABASE_PATH=/data/price-scout.db
EXPOSE 8080
CMD ["price-scout-server"]
