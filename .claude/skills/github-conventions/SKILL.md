---
name: github-conventions
description: GitHub conventions for Vitrin OS — repo, gh CLI usage, branch/commit naming, PR/issue body templates, and the epic/track/milestone label taxonomy. Use when creating or editing issues, PRs, branches, or commits.
---

# GitHub conventions (Vitrin OS)

- **Repo**: `vitrin-os/vitrin-os`.
- **Tooling**: the `gh` CLI for all GitHub operations.

## Branch naming

`p<phase>.<epic>.<task>-slug`, e.g. `p1.1.1-protocol-idl`
(phase 1, epic 1 = E1/track:protocol, task 1 = issue #10).

## Commits

[Conventional Commits](https://www.conventionalcommits.org/): `type(scope):
summary`. Adopted specifically so a changelog can be generated straight from
commit history, grouped by type.

- **Types**: `feat`, `fix`, `docs`, `refactor`, `perf`, `test`, `build`, `ci`,
  `chore`, `revert`.
- **Scope**: the track (`protocol`, `rust-core`, `c-shim`, `sdk`, `ci-docs`)
  or `root` for repo-wide changes.
- **Footer**: reference the tracking issue, e.g. `Closes #10` or `Refs #10`.
  The issue title already carries the phase/epic/task number (e.g.
  "P1.1.1 — ..."), so the commit header doesn't need to repeat it.
- **Sign-off**: **always commit with `git commit -s`.** See below — this one
  is enforced by CI and is expensive to fix afterwards.

Example:

```
feat(protocol): author v0 interfaces and error taxonomy

protocol/vitrin-v0.xml — every v0 interface, its messages and its enums. See
docs/protocol/00-conventions.md for the normative rules this implements.

Closes #10

Signed-off-by: Your Name <you@example.com>
```

## Sign-off — hard requirement, CI-enforced

Every commit must carry a `Signed-off-by:` trailer whose value matches that
commit's own author. This is decision **D-012**: contributions are taken under
the [Developer Certificate of Origin](https://developercertificate.org/), not
a CLA. `.github/workflows/dco.yml` checks **each non-merge commit** in a PR
individually and fails the whole PR on the first miss.

**Use `git commit -s`. Not `git commit`.** There is no way to add the trailer
to an existing commit without rewriting it, so an unsigned commit means a
rebase and a force-push — and where force-push is blocked, re-pushing the
branch under a new name and losing the old one's review history. The flag
costs two characters; forgetting it costs a branch.

- Whole branch already unsigned: `git rebase --signoff main && git push
  --force-with-lease`. Re-signing a commit that already has the trailer does
  not duplicate it.
- Last commit only: `git commit --amend -s && git push --force-with-lease`.
- `Co-Authored-By:` is **not** a sign-off. A commit can carry both; only the
  `Signed-off-by:` line satisfies the check.
- The check greps the whole message, not just the last paragraph, so
  `Signed-off-by:` above a `Closes #10` footer is fine.

**Supersedes** the ad-hoc `P<phase>.<epic>.<task>: summary` header used in
this repo's earliest commits (e.g. `P1.1.1: author protocol/vitrin-v0.xml
...`) — that format predates this convention and is not rewritten
retroactively; Conventional Commits applies going forward.

## Epic → track → milestone taxonomy

Phase 1 is 9 epics (E1–E9), each with exactly one `track:*` label, sequenced
by milestones `M1.1`–`M1.5`:

| Epic | Phase task | Track label | Scope |
|---|---|---|---|
| E1 | P1.1 | `track:protocol` | IDL + prose |
| E2 | P1.2 | `track:rust-core` | Transport (`vitrin-ipc`) |
| E3 | P1.3 | `track:rust-core` | Core compositor skeleton |
| E4 | P1.4 | `track:rust-core` | Capability kernel & grant store v0 |
| E5 | P1.5 | `track:rust-core` | Realm & spawn manager |
| E6 | P1.6 | `track:c-shim` | Wayland shim (C + wlroots) |
| E7 | P1.7 | `track:rust-core` | Consent surface |
| E8 | P1.8 | `track:sdk` | Agent SDK (Python) + demo |
| E9 | P1.9 | `track:ci-docs` | Testing, CI & release hygiene |

Every issue also carries `phase-1` and, for epics, the `epic` label. Other
repo labels: `bug`, `documentation`, `duplicate`, `enhancement`,
`good first issue`, `help wanted`, `invalid`, `question`, `wontfix`.

## Issue body template

```markdown
## Summary

{1-2 sentence description}

## Tasks

- [ ] Task 1
- [ ] Task 2

## Depends on

{hard dependencies by number, each also a `blocked by` link; soft ones named as
soft; or "Nothing open."}

## Acceptance criteria

- [ ] Criterion 1
- [ ] Criterion 2

## References

- docs/PRD.md - {relevant section}
- docs/protocol/00-conventions.md - {relevant section, if protocol work}
```

When an old issue's text has fallen behind `main`, do not rewrite its history.
Put a dated note at the top (`> **Status on YYYY-MM-DD.** ...`) that says what is
done, what is left and which sentences no longer hold.

## Epic body template

```markdown
## Summary

{what the epic delivers}

**Today:** {what is on `main`, what is open}

## Scope

- {what it covers, with the design decisions that bound it}

## Out of scope

- {what a reader would expect here, and which issue or epic owns it}

## Children

- [x] #N (P2.2.1)
- [ ] #M (P2.2.2)

## Exit criteria

- {what has to be true}

**Gate:** ★{task} `test_real_….py`

## References

- {plan section, PRD section}
```

An epic that has not started lists the plan's rows under `## Children (issues are
cut when this epic starts, D-047 decision 2)`. A tracking epic has no exit
criteria and no gate.

## Linking issues

Every open issue is a sub-issue of an epic, and every hard dependency is a
`blocked by` link.

```bash
gh issue create --parent <epic> --blocked-by <n>,<m> ...   # a new issue

# an existing issue: both endpoints take a database id, not an issue number
dbid() { gh api "repos/vitrin-os/vitrin-os/issues/$1" --jq .id; }
gh api -X POST repos/vitrin-os/vitrin-os/issues/<n>/dependencies/blocked_by -F issue_id="$(dbid <blocker>)"
gh api -X POST repos/vitrin-os/vitrin-os/issues/<epic>/sub_issues -F sub_issue_id="$(dbid <n>)"
```

Read the links back afterwards. A script that goes on after a failed call links
the wrong issues.

## PR body template

Lead with the issue link so it auto-closes on merge:

```markdown
Closes #10

- Bullet point of change 1
- Bullet point of change 2

Acceptance criteria (issue #10): <restate and confirm each is met>
```

Use `Fixes #N` for bug fixes, `Closes #N` for features/tasks.

## Related agents/skills

- `pr-opener` agent — opens PRs following these conventions.
- `protocol-idl` skill — wire-protocol authoring rules for `track:protocol`
  work specifically.
