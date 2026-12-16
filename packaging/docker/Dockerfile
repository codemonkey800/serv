# The official serv image. Nothing is compiled here: the build context is a folder holding the
# release's static musl binaries, `amd64/serv` and `arm64/serv`.
#
#   docker buildx build -f packaging/docker/Dockerfile --platform linux/amd64 <context>
#
# See docs/docker.md for what the image sets and how to configure it.
FROM alpine:3.25@sha256:69447917796609cfd4bc55d0e4989e311549510ca3c5ee4eb768e25dce5f78bc

ARG TARGETARCH

LABEL org.opencontainers.image.title="serv" \
      org.opencontainers.image.description="A fast, single-binary static file server with a built-in file browser and viewers" \
      org.opencontainers.image.source="https://github.com/codemonkey800/serv" \
      org.opencontainers.image.url="https://github.com/codemonkey800/serv" \
      org.opencontainers.image.documentation="https://github.com/codemonkey800/serv/blob/main/docs/docker.md" \
      org.opencontainers.image.licenses="MIT"

COPY --chmod=755 ${TARGETARCH}/serv /usr/local/bin/serv

# 1000 is the usual first user on a Linux host, so many bind mounts just work. The cache folder is
# 1777 so thumbnails keep working under any `--user`.
RUN addgroup -g 1000 serv \
 && adduser -D -H -u 1000 -G serv serv \
 && mkdir -p /data /var/cache/serv \
 && chown 1000:1000 /data \
 && chmod 1777 /var/cache/serv

ENV SERV_PATH=/data \
    SERV_PORT=8080 \
    SERV_CACHE_DIR=/var/cache/serv

# Numbers, not the name, so Kubernetes `runAsNonRoot` can verify the user.
USER 1000:1000
WORKDIR /data
# After the RUN above, so a new volume copies /data's ownership.
VOLUME /data
EXPOSE 8080

# Follows SERV_PORT only; docs/docker.md has overrides for a path prefix, TLS and other setups.
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --start-interval=1s --retries=3 \
  CMD wget -q -T 2 -O /dev/null "http://127.0.0.1:${SERV_PORT:-8080}/__serv/health" || exit 1

ENTRYPOINT ["serv"]
