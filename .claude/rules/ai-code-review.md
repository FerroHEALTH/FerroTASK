<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Machine review (SonarQube Cloud): advisory, never authority

Every push to `main`, and a weekly schedule, is analyzed by SonarQube Cloud
(`.github/workflows/sonar.yml`; scope in `sonar-project.properties`; project
`FerroHEALTH_FerroTASK`, organization `ferrohealth`, the built-in "Sonar way"
quality gate). It is a second opinion beside the local gates and CodeQL, and
it also reads the trees the Rust gates never see: shell, workflow YAML and
JSON. No specification governs this: our own design, as FerroPIX and
FerroBRIDGE run it.

The lane runs the multi-language sweep and the Rust analysis, and imports
the lcov report of an instrumented nextest run. The analyzer imports no
Clippy report: Clippy gates in `ci.yml` at `-D warnings`, so a second copy
of its findings would add scan time and no new finding.

It gates no merge: the `conclusion` job of `ci.yml`, the single required
check on `main`, does not need it. Because it gates no merge, it runs on no
pull request and no merge group (owner decision, 2026-11-25): the
organisation shares 20 concurrent jobs, and an advisory analysis must not
hold a runner a gate needs. A newer push to `main` cancels a running
analysis. CodeQL, the security scanner, keeps its pull-request run, limited
to changes under Rust sources, Cargo files or `.github/`, and runs on no
merge group.

## Precedence: a finding never outranks the sources

1. The specifications (`spec-adherence.md`): the PROC 2.0.0 and CDS 3.0.0
   drafts, the openEHR Expression Language, ITS-REST and AQL, the openEHR
   reference and archetype models, CDS Hooks 2.0.1, SMART App Launch 2.2.0
   and the EU texts of `docs/architecture.md` section 13. They are the
   oracle.
2. The hard rules: `CLAUDE.md` and the `.claude/rules/*.md` files.
3. The local gates: `shellcheck`, `actionlint`, `zizmor`, `cargo fmt`,
   `clippy`, `cargo nextest`, `cargo deny` and the CI guards.
4. The analyzer.

A finding that contradicts a citation, or asks for something the rules
forbid, is wrong by construction. Nothing it reports relaxes `testing.md`:
never weaken, skip or delete a test because a finding suggested it.

## Rules

- **It gates no merge.** The quality gate is informational; merges are
  decided by the local gates and review.
- **Findings are acted on by hand, in a normal change**, never applied
  through a UI that would attribute a commit to a bot. The no-AI-attribution
  rule has no exceptions.
- **Automatic Analysis stays off.** CI-based analysis and SonarQube Cloud's
  Automatic Analysis cannot both run; `sonar.yml` is the analysis path.
- **The lane skips without its token.** A run that cannot read the
  `SONAR_TOKEN` secret skips the analysis with a notice and stays green.
- **A wrong finding is data, not a silent suppression:** record it on the
  tracker, or adjust `sonar-project.properties` when the scope is wrong,
  never to make a number go down.

CodeQL (`.github/workflows/codeql.yml`) runs separately as the security
scanner and is advisory here too.

## Official documentation (durable citations)

- <https://docs.sonarsource.com/sonarqube-cloud/>
- <https://docs.sonarsource.com/sonarqube-cloud/analyzing-source-code/languages/rust>
