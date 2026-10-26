# Private workspace setup script

- **Date:** 2026-10-26
- **Status:** planned

## Context

The user asked whether a script exists to configure the private development
repository. There is currently no workspace setup script or documented setup
command in the repository.

The documented workflow expects `private` for `MatrixCode-ID/RunBay-Private`,
`origin` for `MatrixCode-ID/RunBay`, and `work-bench` tracking
`private/work-bench`. An ordinary clone does not configure that arrangement.

Read-only verification with GitHub CLI on 2026-10-26 confirmed that
`MatrixCode-ID/RunBay-Private` already exists, is private, and has `work-bench`
as its default and only branch. The authenticated account has administrator
access. The public repository has both `main` and `work-bench` at the time of
the check. The checked checkout currently has only the public `origin` remote,
with its local `work-bench` tracking `origin/work-bench`.

## Decisions so far

- The existing branch and remote policy remains authoritative. The initial
  read-only discussion did not authorize pushing or publishing changes.
- The private repository does not need to be created. A future setup script
  would configure access to the existing repository.
- On 2026-10-26 the user directly requested the setup script and repository
  update, then explicitly requested moving the public development branch to
  private and removing `work-bench` from the public repository. Preserve both
  histories in private before removing the public branch; leave public `main`
  unchanged.
- Setup targets existing checkouts only. It accepts a public or private clone,
  refuses unrelated origin/private URLs or an unrelated pre-push hook, selects
  the development branch, and never pushes, merges, resets, deletes branches,
  or creates a repository. Conflicting histories require explicit integration.
- Default pushes go to private. A local pre-push guard refuses non-main updates
  on the public origin, including an explicitly named development branch.

## Implementation

The direct request is implemented in `scripts/setup-workspace.cmd`, backed by
`scripts/setup-workspace/setup-workspace.ps1` and a bundled `pre-push` hook.
README Development, CLAUDE.md, and specification section 14.2 describe the setup.
Integration fixtures and transcripts are kept outside the repository under
`../.artefacts/RunBay/workspace-setup/out/`; PowerShell test execution uses a
RunBay action.

Validation on 2026-10-26: RunBay run
`20261026-114950-test-workspace-setup-d0fc` passed public/private clone setup,
idempotency, file/commit preservation, default push routing, the public push
guard, rejection of unrelated remotes/hooks, divergent histories, CMD paths
containing spaces, and Windows PowerShell 5.1 compatibility. Actual checkout
configuration passed in `20261026-114925-setup-workspace-f4d3`; its existing
histories were preserved and reported for integration.

## Migration result (2026-10-26)

The local public development tip `e0d65cd` and the five existing private commits
through `2378f78` were preserved in merge commit `af637c2`. RunBay action
`20261026-115022-push-work-bench-3c26` pushed that history and setup script to
`RunBay-Private/work-bench`. GitHub CLI verification confirmed the private tip
and ancestry before deleting the public `work-bench` branch at the user's
explicit request. The public repository now has only `main`, still at
`6e68f34`; no release was published and no history was rewritten.

The local checkout tracks `private/work-bench`, with default development pushes
directed to private and the public pre-push guard installed. Temporary RunBay
actions used for setup validation are removed after completion; fixture
transcripts remain in the artifact folder above.

## Open questions

None blocking the requested implementation.

## Resulting plan

No separate plan: implemented directly at the user's request.
