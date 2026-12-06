# Settled reference renders

These are review renders of screens 1–3 of the approved HTML reference. They are
reference material, not screenshots of the native application and not native
acceptance evidence.

- Source repository: `zevarix/retro-fetcher`
- Source commit: `78a6611d4363eb670abad40ccf0ae7365d8265a3`
- Source file: `docs/design/2026-12-05-catalog-desktop-redesign/original.html`
- Original HTML SHA-256: `e6235a32c6a3a3813129d8a2a0dffe273a68970b9cf9743e3d2f15bd4e4c8a17`
- Render date: 2026-12-06 UTC
- Renderer: installed Google Chrome on Windows, headless
- Window size: 1280 × 1800; virtual-time budget: 2500 ms

The byte-exact original was preserved. Separate temporary HTML copies invoked
`showScreen(1)`, `showScreen(2)` or `showScreen(3)`, selected `data-theme="light"` or `data-theme="dark"`, and called
`syncThemeToggle()` before capture. No reference layout or content was rewritten.

| File | SHA-256 |
| --- | --- |
| [screen-01-light.png](screen-01-light.png) | `f358441407e5c60ab484fe1eaed56e90fbf6761f355e52526fcf64bb7e47c8a4` |
| [screen-01-dark.png](screen-01-dark.png) | `85b046814dadf15b42e49fb3578edd6b08b0df6ef1a8f5c52c432214830acf00` |
| [screen-03-light.png](screen-03-light.png) | `9a4c92a5b749fd6acdc9f29e2094018cf58f372d77d7f6a6289b8847106476b7` |
| [screen-03-dark.png](screen-03-dark.png) | `be8e03eb7588c563e51cee3de09ed918834ae89fff22955ecd3d439e0d40a14c` |
| [screen-02-light.png](screen-02-light.png) | `c090ba73c0a767ff7aadeb582739a3644f7ff7058daad8a0854211ca5f7d0a4e` |
| [screen-02-dark.png](screen-02-dark.png) | `3a1fdb327e425bb20d4168cad37ac915d1f67b3e192c3eba09a362580ca64712` |

The native theme control intentionally belongs at the bottom left of the
sidebar, per the user's explicit placement decision. The reference's top-left
control is not authority for the native control placement.
