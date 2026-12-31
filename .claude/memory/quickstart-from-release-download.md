---
name: quickstart-from-release-download
description: The quick start is one file and one script, both release assets, compose.yaml and secrets.sh; it curls them, never clones and never unpacks a bundle
metadata:
  type: feedback
---

<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

Every product has one self-contained `compose.yaml`. Its configs and init scripts are inline under Compose `configs:` with `content:`, and its images are pinned by digest. The release attaches it, and beside it one script, `secrets.sh`, that makes the secret files the compose file reads. The quick start (README and book) downloads the two from `https://github.com/FerroHEALTH/<Repo>/releases/latest/download/`, runs `bash secrets.sh`, then `docker compose up --wait`. A product whose compose file reads no secret file needs no script. No `git clone`, no tarball bundle, no `{{…}}` marker in a README.

**Why:** the owner, 2026-11-10: cloning the repo to run a server is wrong ("do curl and get the last release compose.yaml"), and a quickstart bundle per product adds needless complexity; one compose.yaml is "the most simple and best direction and fastest for everybody". Cloning main also ran main's config against an older image.


**Why a script beside it:** FerroTASK's compose file read more than 20 secret files, and the commands for them in its header were too many to follow, so the quick start could not be said in a few lines and nobody noticed that it ended nowhere (FerroHEALTH/FerroTASK#1432, 2026-12-24, the coordinating session's decision). The script holds no configuration and no image: it reads the images from the compose file beside it.

**How to apply:** the CI tour runs the same commands a person does and opens a page that shows something. It runs against the repo's compose.yaml exactly as shipped. Licensed data (terminology) stays an optional user-supplied mount. The README switch lands in the same milestone as the release-asset step. Related: [[websites-consistency-pass]].
