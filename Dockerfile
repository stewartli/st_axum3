FROM rust:1-slim-trixie AS builder
RUN apt-get update \
  && apt-get install -y ca-certificates \
  && rm -rf /var/lib/apt/lists/*
RUN adduser -D app
USER app
WORKDIR /app

