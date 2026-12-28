FROM docker.io/library/rust:1-slim-trixie AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked --package price-scout-server

FROM docker.io/library/debian:trixie-slim
LABEL org.opencontainers.image.source=https://github.com/serbarrherr/price-scout \
      org.opencontainers.image.licenses=AGPL-3.0-or-later
RUN useradd --system --uid 10001 scout && install -d -o scout /data
COPY --from=build /src/target/release/price-scout-server /usr/local/bin/
USER scout
VOLUME /data
ENV BIND_ADDRESS=0.0.0.0:9929 DATABASE_PATH=/data/price-scout.db
EXPOSE 9929
CMD ["price-scout-server"]
