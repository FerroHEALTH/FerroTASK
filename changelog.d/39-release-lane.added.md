- The release lane: a `v*` tag cuts a release from its changelog section once
  its milestone is empty, with static musl and glibc binaries for `x86_64`
  and `aarch64`, a CycloneDX and an SPDX SBOM per target, SLSA Build Level 3
  attestations from reusable workflows, the `ghcr.io/ferrohealth/ferrotask`
  image on distroless static for `linux/amd64` and `linux/arm64`, and a
  vulnerability record that refuses a finding without an OpenVEX judgement
  under `security/vex/`. Each release attaches `compose.yaml`, a quickstart
  that runs the image beside PostgreSQL 19 over TLS 1.3 with the server
  verified (`docs/release.md`).
