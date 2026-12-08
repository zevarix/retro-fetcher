# Retro Fetcher layout alternatives

The approved interactive, offline design reference for [#169](https://github.com/zevarix/retro-fetcher/issues/169), approved by Peder on December 8, 2026.

[Open the reviewed live preview](https://raw.githack.com/zevarix/retro-fetcher/8d31f991a57dacf682606c2fe07476b0fff70d04/docs/design/2026-12-08-layout-alternatives/retro-fetcher-layout-study.html).

Open **retro-fetcher-layout-study.html** directly in a desktop browser. It contains its own styles, scripts, interface icons and synthetic data. Nothing installs or contacts a provider.

The approved combination is **full-width Plan tabs, on-demand Activity details, and an expanded Browse picks tray**, together with the tabbed Settings layout and matched control heights. All comparison alternatives remain in the artifact. Existing browser choices and notes take precedence locally; use Your choices to restore the approved combination if needed. Reset restarts the fixture flow and restores the locally recorded layouts.

Neighboring toolbar controls now share their outer height and alignment. Table actions, pagination and removable picks retain deliberately compact controls. The original feedback is preserved in [initial-feedback.json](initial-feedback.json).

## Explore the reference

1. Start on **Plan**. Switch **A · Full-width tabs** and **B · Side-by-side inspector** above the app. Both use the same catalog and selected file. On B, widen or narrow the inspector using its explicit button.
2. In **Activity**, choose a populated run scenario above the app, then compare **Persistent details** and **On-demand details**. Components, Diagnostics and Sharing use full-width page tabs.
3. In **Settings**, try **Sources**, **Storage** and **Torrent Sharing** with an unsaved edit or pending storage review. Save remains available across preference tabs.
4. In **Browse**, compare the compact and expanded picks tray. Search and add a synthetic catalog to Plan.
5. Use **Your choices** to record preferences and notes. Export the choices file or describe your preferred combinations in chat.

The bottom-left appearance control switches light and dark. The app viewport control provides **1000 × 680**, **1280 × 800**, and Fit browser. The study controls sit outside the measured app viewport.

## Try the connected flow

From Plan, review a simulated download and approve its scope. Activity lets you advance, stop and resume the simulation. Use Partial and Complete to compare a verified-only partial handoff with a fully completed one. Storage has its own inspect, review, simulated cleanup, stop and finish controls. All paths and data are fictional.

## Supporting notes

- [Design brief](DESIGN.md): goals, alternatives, preserved decisions, fixture contract and guidance revisions.
- [Native feasibility review](contract-review.md): current GPUI Kit support, product behavior, extension work and review findings.
- [Verification notes](VERIFICATION.md): exact artifact identity, browser checks, independent review and remaining native work.

The selected direction is recorded in [DESIGN.md](DESIGN.md). This portable prototype is the implementation reference; [#204](https://github.com/zevarix/retro-fetcher/issues/204) tracks native implementation and Windows/macOS acceptance in the built product.

