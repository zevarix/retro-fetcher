# Settled reference renders

These are review renders of screens 1–5 of the approved HTML reference. They are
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
`showScreen(1)` through `showScreen(8)`, selected `data-theme="light"` or `data-theme="dark"`, and called
`syncThemeToggle()` before capture. No reference layout or content was rewritten.

| File | SHA-256 |
| --- | --- |
| [screen-01-light.png](screen-01-light.png) | `f358441407e5c60ab484fe1eaed56e90fbf6761f355e52526fcf64bb7e47c8a4` |
| [screen-01-dark.png](screen-01-dark.png) | `85b046814dadf15b42e49fb3578edd6b08b0df6ef1a8f5c52c432214830acf00` |
| [screen-03-light.png](screen-03-light.png) | `9a4c92a5b749fd6acdc9f29e2094018cf58f372d77d7f6a6289b8847106476b7` |
| [screen-03-dark.png](screen-03-dark.png) | `be8e03eb7588c563e51cee3de09ed918834ae89fff22955ecd3d439e0d40a14c` |
| [screen-02-light.png](screen-02-light.png) | `c090ba73c0a767ff7aadeb582739a3644f7ff7058daad8a0854211ca5f7d0a4e` |
| [screen-02-dark.png](screen-02-dark.png) | `3a1fdb327e425bb20d4168cad37ac915d1f67b3e192c3eba09a362580ca64712` |
| [screen-04-light.png](screen-04-light.png) | `e3ce0c2408ea04f5279147919cc6fc657faa8c93eeac9659f3664d9dc41312c4` |
| [screen-04-dark.png](screen-04-dark.png) | `26173a691c0415f5d5726f628ab795f41d40d89acb44dea111856319374d9db6` |
| [screen-05-light.png](screen-05-light.png) | `9072ec9f1dc406077865a6cf9b29ff8313555908afceaef6da667fa35a576a00` |
| [screen-05-dark.png](screen-05-dark.png) | `cf425ca2d797877e61d8628b216d6e99bb6234264e9725a77b25c762f4cd16bb` |

| [screen-06-light.png](screen-06-light.png) | `70e5fecc6e1f8de8a82946909805f0e87e42fd4ac79687d09e9d58801e7c9632` |
| [screen-06-dark.png](screen-06-dark.png) | `9f3a67d6770d3c6cb2f1df3a9c81083857862344a60351f63c3c0c12bf1f812d` |
| [screen-07-light.png](screen-07-light.png) | `061b06b8829e52b9af165f15949b409b80f684644fd6ae3df0ddde3df8eef743` |
| [screen-07-dark.png](screen-07-dark.png) | `a542e813fa609901f51142306a15c288ee96ceb71db91018165985239981bd95` |
| [screen-08-light.png](screen-08-light.png) | `8f7786677d2ba5c42afa14683d5d17dbc82a26ceb2e6cfa91d88695dd96cf8c5` |
| [screen-08-dark.png](screen-08-dark.png) | `f14948e1ae9afede158908bcdf8d8bc91b3747dba73147f09d3b0b4668f77190` |

The native theme control intentionally belongs at the bottom left of the
sidebar, per the user's explicit placement decision. The reference's top-left
control is not authority for the native control placement.
