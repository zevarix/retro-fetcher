# Native documentation screenshots

These captures illustrate actual application states using synthetic catalog
metadata and public repository text files, not personal collections or mockups.
The original integrated qualification is
[#204](https://github.com/zevarix/retro-fetcher/issues/204#issuecomment-7539948303).
The screenshots below are from Intel macOS, 1280 × 800 client points at 2×
scale, with the 29-point native title bar included in the original window
capture. The integrated source was
`3f9a1af2d6e74a9206580ad63dc89b7b0dc5bd8d` (tree
`9b5b852cde7ad9e9201cfbed32ab56b75500378d`). The signed qualification
fixture executable SHA-256 is
`ccde5d94fd5a981af6a0343524b81f8770811844bae37f40771df6677b0f4ead`.
Its only source delta was the local catalog transport fixture, as recorded
in the qualification report; the app's "local edits" label is retained.
These captures do not claim current provider availability or qualify a new
destination implementation or release.

| Published image | Theme | Pixels | Native capture label | Publication treatment |
| --- | --- | --- | --- | --- |
| [Browse picks](browse-picks.png) | Light | 2560 × 1560 | browse-two-picked-light-1280 | Crop to Browse controls; unrelated footer omitted. |
| [Activity Components](activity-components.png) | Dark | 2560 × 1658 | activity-details-dark-1280 | Original native window crop, unchanged. |
| [Activity Diagnostics](activity-diagnostics.png) | Dark | 2560 × 900 | diagnostics-current-run-dark-1280 | Crop to the run summary and diagnostic reason; local paths and messages excluded. |

Original window crops and published derivatives were inspected visually.
Only the published, privacy-checked PNGs are stored here.

| Published image | Original window SHA-256 | Published SHA-256 |
| --- | --- | --- |
| browse-picks.png | `0d60c4335d09d79d3b2815d39f519e6a0c9429ad022914fe3c0a00348c123344` | `f41784741e22eead88be0c0ce3ea0a96d77dca24c23b129ec81236659dd3477f` |
| activity-components.png | `7036d2117f336304a458abdeb973f48f5e51c10d0eebfaf06adfd4cf759cb5d0` | `7036d2117f336304a458abdeb973f48f5e51c10d0eebfaf06adfd4cf759cb5d0` |
| activity-diagnostics.png | `61e8ed3e2a9ae7002f1b338667dfd9146e67a3b5d5c14272a6c9f90e126e0b84` | `7d144f4f6f8b836afccd63725c9b2521d9c8d1394775816c97f469ced976ee5b` |

Refresh these images when relevant behavior or layout changes. Keep original
qualification artifacts in their existing evidence workspace. Do not publish
private output paths, credentials, personal collection names, ordinary sharing
sessions, or captures that imply verification of an unqualified build. Retain
useful text instructions and alt text, and link to the full-size PNG. Register
each maintained image in the site's explicit
[asset list](../../website/scripts/pages.mjs).
