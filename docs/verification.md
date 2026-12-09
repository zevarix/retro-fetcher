# Verification explained

Retro Fetcher reviews where bytes should come from, transfers the approved
data, and checks the acquired contents. These are separate steps. A provider
listing, a successful transport, and an expected DAT digest answer different
questions.

## What the checks establish

| Evidence | What it can establish |
| --- | --- |
| Name and listing metadata | A possible source that needs review. |
| Reviewed source identity | Which exact remote item, asset, path, or torrent member was approved. |
| Transfer size and provider checksum, where required | Whether the acquired transfer resource agrees with its reviewed listing. |
| DAT size and supplied hashes | Whether the actual requested component matches the catalog's expected bytes. |
| Current-file Handoff check | Whether DAT-qualified output is currently present and eligible for a separate import. |

A digest is calculated from the bytes. Changing a file can change its digest
even if the filename and size stay the same. For DAT verification, a component
needs an expected size and at least one MD5, SHA-1, or SHA-256 digest. CRC-only
and hashless components require review. For an eligible component, Retro Fetcher
checks the size and every supplied digest, including CRC32 when present. A source
listing or matching filename does not replace those checks. An integrity hash
is also not proof that a file is safe to execute, legally distributable, or
cryptographically signed by a trusted publisher.

## Containers and requested files

A provider can serve a ZIP or 7z package containing a requested file. The
container's size or checksum can be different from the expected component's
size or digest. A DAT can also describe an archive itself. The expected
component and the reviewed provider resource determine what needs checking.

For example, imagine a catalog expects a 32 KiB homebrew file and the provider
serves an archive containing it. A successful archive transfer does not
establish that its member is the expected file. Retro Fetcher identifies the
member and checks its own expected metadata before qualifying that component.
An unrelated or wrong-sized member is not a successful match.

Supported archive methods and limits depend on the route. Consult
[CLI workflows](cli.md#download-a-reviewed-plan) for the current 7z,
ZIP, standalone transfer, and recovery constraints. Unsupported, encrypted,
ambiguous or mismatching entries require investigation rather than forcing a
success result.

## Understand the result folder

The visible desktop download folder may retain a reviewed original torrent file
or archive. The hidden workspace keeps the transfer/recovery records and the
separately DAT-qualified output. A CLI workspace has its own verified folder.
Do not use an entire download destination as proof that every file in it has
passed DAT verification.

Handoff checks the current verified files against the saved reviewed definition.
If files were removed or replaced after a recorded success, an earlier receipt
does not prove that they remain qualified. Partial Handoff is useful: you can
import the qualified subset and continue the remaining work independently.

Direct Internet Archive URL reviews use listing evidence, not DAT component
verification. They publish ordinary downloaded files and do not produce a DAT
Handoff just because the listing checksum matches.

## When verification fails

Keep the original catalog, approved definition, workspace and already verified
output. Inspect the exact size, digest, source and member mismatch. An eligible
retry continues the approved source; replacing an incorrect source requires a
new review. Do not edit the expected hashes or approval record merely to make
the mismatch disappear.

Try the [verified download sample](getting-started.md), then read
[Handoff](retro-distro-handoff.md) and
[recovery](troubleshooting.md#continue-the-correct-work).
Implementation references: [component eligibility](../src/plan.rs),
[byte verification](../src/verification.rs),
[download runner](../src/download.rs), and
[current-file Handoff](../src/download/handoff.rs).
