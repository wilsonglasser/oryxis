# SignPath Authenticode signing

The Windows release (`.github/workflows/release.yml`) Authenticode-signs three
PE files per architecture through the [SignPath Foundation](https://signpath.org/)
free OSS program, in two requests for both architectures together:

1. `sign-windows-exes`: the inner `oryxis.exe` of both architectures, staged
   as `oryxis-x86_64.exe` and `oryxis-aarch64.exe`, signed *before* they are
   zipped or wrapped by the installers, so the signature propagates into the
   portable zip and into the installed binary.
2. `sign-windows-installers`, after `package-windows` built them around the
   signed exe: `oryxis-setup-<arch>.exe` (system NSIS installer, the one
   winget targets) and `oryxis-user-setup-<arch>.exe` (per-user NSIS
   installer), four files.

Two is the floor: an installer has to wrap the signed exe, and SignPath cannot
sign inside an NSIS installer. The builds (`build-windows`) end before any
request, so a missed approval fails only its sign job: "Re-run failed jobs"
submits that request again and runs what comes after it, with no rebuild.

The macOS Developer ID / notarization path and the detached Ed25519 `.sig`
files (consumed by the in-app auto-updater) are unrelated and unchanged. The
Ed25519 signatures are computed in the `release` job *after* download, i.e.
over the SignPath-signed bytes, so auto-update keeps verifying the artifact a
user actually runs.

## One-time setup

### 1. SignPath console (https://app.signpath.io)

- Project slug: **`oryxis`** (already created).
- Signing policies: **`test-signing`** (self-signed test cert) and
  **`release-signing`** (the SignPath Foundation production certificate,
  issued 2026-12-10).
- Artifact configuration: create one with slug **`exe`** and paste the XML from
  [`oryxis-exe.artifact-config.xml`](./oryxis-exe.artifact-config.xml). The
  root must be `<zip-file>` because GitHub wraps uploads in a zip, and the
  `pe-file` needs `max-matches="unbounded"`: each request carries several
  files.
- Every `release-signing` request needs a **manual approval** by a project
  approver in the SignPath console (a SignPath Foundation rule). A release
  run submits two requests (both exes, then the four installers), each
  waiting up to an hour (`wait-for-completion-timeout-in-seconds: 3600`);
  a request that fails is submitted once more after a minute, so a missed
  approval gets a second hour before the job fails. Approve them while the
  release runs.
- The artifact configuration only signs files whose product name is
  `Oryxis` (`product-name` restriction): `oryxis.exe` carries it from
  `crates/oryxis-app/build.rs`, the installers from their `VIAddVersionKey`
  lines, all with the release's version.

### 2. GitHub repo settings

Secret (Settings -> Secrets and variables -> Actions -> Secrets):

| Secret | Value |
|--------|-------|
| `SIGNPATH_API_TOKEN` | CI user API token from SignPath (Organization -> Users -> your CI user). |

Variables (same page -> Variables). All optional; defaults shown:

| Variable | Default | Notes |
|----------|---------|-------|
| `SIGNPATH_ORGANIZATION_ID` | *(none)* | **Required.** GUID from the SignPath org URL. |
| `SIGNPATH_PROJECT_SLUG` | `oryxis` | |
| `SIGNPATH_SIGNING_POLICY_SLUG` | `release-signing` | A `workflow_dispatch` run uses `test-signing` regardless. |
| `SIGNPATH_ARTIFACT_CONFIG_SLUG` | `exe` | Must match the artifact config slug above. |

If `SIGNPATH_API_TOKEN` is unset (forks), the sign jobs pass the files through
unsigned under the same names. When the token *is* set, a SignPath failure fails
the run rather than silently shipping unsigned artifacts. A manual
`workflow_dispatch` run always signs with `test-signing`, whatever the variable
says.

## Validating a change to the signing steps

1. Set `SIGNPATH_ORGANIZATION_ID` + `SIGNPATH_API_TOKEN`.
2. Trigger `release.yml` via **workflow_dispatch** (it signs with
   `test-signing`; the publishing jobs are gated on a tag, so a manual run
   only produces artifacts) and download the `oryxis-windows-*` artifacts.
3. Confirm signatures: `signtool verify /pa /v oryxis-setup-x86_64.exe`, or on
   the binary's Properties -> Digital Signatures tab. The test cert chains to an
   untrusted root (expected); what you are verifying is that all three exes are
   signed and the `output-artifact-directory` -> copy-back wiring landed the
   signed bytes.

> The production cert is **OV** (Organization Validation): it removes the
> "Unknown Publisher" prompt but SmartScreen reputation still accrues with
> download volume. SignPath Foundation does not issue EV certs.
