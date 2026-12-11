# alsoran as one static binary in an empty image: no shell, no libraries, no certificate files
# (the roots it trusts are compiled in). Built on Alpine so the binary links musl statically.
FROM rust:1-alpine AS build
RUN apk add --no-cache build-base
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p alsoran-server

FROM scratch
COPY --from=build /src/target/release/alsoran /alsoran
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/alsoran"]
