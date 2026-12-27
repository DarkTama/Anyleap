# AGENTS.md — Contributor & AI Agent Guidelines

This document outlines mandatory protocols for AI agents and automated workflows contributing to the AnyLeap repository.

---

## 1. Commit Policy & History Management

### 1.1 Atomic Single-Commit Rule per Feature
- **Always Squash Before Landing**: When completing a specification, task plan, or bounded feature branch, all intermediate/scratch commits must be squashed into a **single clean, atomic commit** before merging into `main`.
- **No Scratch Commits**: Never leave "fix typo", "temp checkpoint", or incremental test step commits in the permanent git history.
- **No AI Attribution**: Commit messages and PR texts name no AI tool or model: no `Co-Authored-By` line for one, no "Generated with".
- **No Agent Files**: Personal agent settings and skills (`.claude/` and the like) stay out of the repository.

### 1.2 Conventional Commit Formatting
All commit messages must strictly adhere to the Conventional Commits specification:
```
<type>(<scope>): <concise description in imperative mood> [(<SPEC-ID>)]
```
- **Allowed Types**:
  - `feat`: New user-facing or architectural capability.
  - `fix`: Bug fix or error resolution.
  - `docs`: Documentation, architecture specs, or plans.
  - `ci`: GitHub Actions workflows or release scripts.
  - `test`: Vitest or Rust test additions.
  - `refactor`: Code reorganization with no behavioral change.
- **Scope Tags**:
  - `(updater)` — Auto-updater, Minisign signing, release feeds.
  - `(kvm)` — Multi-PC virtual KVM, edge leap, input routing.
  - `(mirror)` — Scrcpy display mirroring and container windows.
  - `(camera)` — Android Camera Studio & virtual webcam pipelines.
  - `(deck)` — Studio Deck workstation, presets, and launch matrix.
  - `(settings)` — User preferences, persistence, quality configs.
  - `(companion)` — Optional Android Companion app and shared `anyleap-proto` crate.
- **Example**: `feat(updater): implement in-app auto updater, minisign signing, and commit changelog (SPEC-16)`

### 1.3 Strict Confidentiality & Third-Party Anonymity
- **Zero Mentions of External Competitors/Targets**: Never mention proprietary, third-party, or reverse-engineered target software names anywhere in commit titles, descriptions, code comments, or specifications.
- **Generic Architectural Terminology**: Use generic engineering descriptors: "Native Host", "Reference Architecture", "Peer Desktop Protocol", "Hardware Sensor Assembly".
- **Zero Secret Leaks**: Never commit `.key` files, private signing credentials, or environment secrets to git.

### 1.4 Mandatory Documentation Synchronization on Feature Completion
Whenever a new feature, specification, or architectural capability is completed, the agent must check and synchronize all relevant project documentation before the feature is finalized:
- **`README.md`**: Update `## Features` to describe the new capability, and bump the version/status banner if releasing. Never leave new features undocumented.
- **`CONTEXT.md`**: Record any new domain vocabulary, entity names, or system boundaries into the active glossary.
- **`docs/PLAN.md` & `docs/BACKLOG.md`**: Check and update roadmap milestones, settled architecture decisions, and strike out or archive completed backlog items.
- **`docs/adr/`**: Author an Architectural Decision Record (ADR) whenever introducing hard-to-reverse architectural patterns or new subsystems (format: `docs/adr/NNNN-<topic>.md`).
- **`docs/specs/`**: Mark completed specifications with updated status (`Status: Implemented / Shipped in vX.X.X`).

### 1.5 Pull Request Workflow (`main` is protected)
- **Never push directly to `main`**, even when the account is allowed to bypass branch protection.
- **Every change lands through a pull request:**
  1. Branch from the latest `origin/main`, named `<type>/<short-topic>` (e.g. `fix/kvm-input-fidelity`, `docs/pr-workflow`).
  2. Keep one atomic, squashed commit per feature (§1.1); a spec may ship in the same PR as its implementation or in its own `docs` PR.
  3. Push the branch and open the PR with `gh pr create`. The PR body states: summary, spec ID, results of the five quality gates (§2), and what still needs manual testing.
  4. Merge with **squash merge** only after the gates pass **and the user explicitly approves**; delete the branch afterwards.
- **Agents never merge a PR on their own** — they open it and report the link.
- **Parallel workers:** each worker gets its own branch/worktree based on `origin/main` (so specs a worker needs must already be on `origin/main` or be passed in its brief). The coordinator verifies each branch, rebases it onto the latest `origin/main`, and opens one PR per feature.
- **Releases:** publish only by pushing a `v*` tag from `main` after the version bump PR is merged. A manual run of the `release` workflow is a test build: it uploads run artifacts and never creates or modifies a GitHub Release.

---

## 2. Quality Gates Before Committing

Every commit must satisfy five non-negotiable verification gates:
1. **Frontend Tests**: `npm test` (Vitest) must pass 100% of test suites.
2. **Backend Rust Format**: `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check` must pass with 0 formatting diffs.
3. **Backend Rust Clippy**: `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --locked -- -D warnings` must pass with 0 warnings.
4. **Backend Rust Check**: `cargo check --manifest-path src-tauri/Cargo.toml` must compile with 0 errors.
5. **TypeScript / Vite Build**: `npm run build` must produce production assets in `dist/` with 0 type errors.

---

## 3. Specification & Planning Workflow

1. **Specs**: All architectural changes or new capabilities must be documented in `docs/specs/SPEC-XX-<title>.md` and approved before implementation.
2. **Plans**: Multi-step implementations must follow a written plan in `docs/superpowers/plans/YYYY-MM-DD-<title>.md`.
3. **Domain Glossary**: Any newly introduced ubiquitous terminology must be recorded in `CONTEXT.md` and ADRs logged in `docs/adr/`.
