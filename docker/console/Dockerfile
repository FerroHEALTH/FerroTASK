# syntax=docker/dockerfile:1
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# The FerroTASK console image: one static binary on distroless static, per
# platform, with the page bundle and the views it reads from its working
# directory, built the way docker/Dockerfile builds the server's. Nothing is
# compiled here. The release lane builds and attests the musl binaries and
# stages them under dist/<os>_<arch>/ferrotask-console, and the bundle and
# views under dist/console/<os>_<arch>/, before this file is built for
# linux/amd64 and linux/arm64 (docs/release.md). .dockerignore holds the
# build context to dist/.
#
# Build from a staged dist/ tree, at the repository root:
#   docker buildx build -f docker/console/Dockerfile --platform linux/arm64 .

# The server image's base at the same digest (docker/Dockerfile says what it
# holds); Dependabot (the docker ecosystem over /docker/console) proposes the
# bumps, and docs/VERSIONS.md holds the two to one pin.
FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5

# The platform of the manifest being built, set by buildx per platform.
# https://docs.docker.com/reference/dockerfile/#automatic-platform-args-in-the-global-scope
ARG TARGETOS
ARG TARGETARCH

# Root-owned, executable, and not writable by the runtime user.
COPY --chmod=0555 dist/${TARGETOS}_${TARGETARCH}/ferrotask-console /usr/local/bin/ferrotask-console
COPY --chmod=0555 dist/console/${TARGETOS}_${TARGETARCH}/public /app/public
COPY --chmod=0555 dist/console/${TARGETOS}_${TARGETARCH}/resources /app/resources
WORKDIR /app

# Laravel for Rust's own default is loopback, which no container can
# publish, so the image listens on every interface on the documented port;
# the console's file is set as FERROTASK_CONSOLE__<SECTION>__<KEY>.
ENV APP_ENV=production APP_DEBUG=false LOG_FORMAT=json SERVER_HOST=0.0.0.0 SERVER_PORT=3000
EXPOSE 3000/tcp

# Numeric on purpose: the kubelet cannot resolve a user name against an image
# it does not read, so `runAsNonRoot: true` refuses a named USER.
USER 65532:65532

# The base has no shell and no HTTP client, so the binary probes itself:
# `ferrotask-console healthcheck` asks the running console for /up on
# loopback and exits 0 only on 200. Kubernetes ignores the instruction and keeps
# its own probes.
HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
  CMD ["/usr/local/bin/ferrotask-console", "healthcheck"]

# Exec form: the binary is PID 1 and receives SIGTERM itself; with no
# argument it serves.
ENTRYPOINT ["/usr/local/bin/ferrotask-console"]

# Build-independent labels only. The release lane sets the version, revision
# and created labels at build time and mirrors every label as an index
# annotation, which is what GHCR reads for the package page.
LABEL org.opencontainers.image.title="FerroTASK console" \
      org.opencontainers.image.description="The FerroTASK operator console on Laravel for Rust, Inertia and React, with no patient data" \
      org.opencontainers.image.url="https://ferrotask.eu" \
      org.opencontainers.image.source="https://github.com/FerroHEALTH/FerroTASK" \
      org.opencontainers.image.vendor="Cadasto B.V." \
      org.opencontainers.image.licenses="BUSL-1.1" \
      org.opencontainers.image.base.name="gcr.io/distroless/static-debian13:nonroot"
