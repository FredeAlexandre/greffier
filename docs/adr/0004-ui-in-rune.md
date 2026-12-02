# The UI is written with Rune, pinned to a `dev` revision

Greffier keeps Rune (Rust, Metal rendering), already used by the prototype, rather than a SwiftUI or web app: it natively covers the global shortcut, video and audio playback through AVFoundation, notifications, context menus, drag and drop and background work. Rune is pre-release, its APIs change a lot and it does not accept contributions: we pin it to a precise revision (with its `[patch.crates-io]` block) and only change it on purpose.

## Consequences

- The menu bar icon does not exist yet on macOS in Rune: we write it ourselves in `objc2` (NSStatusItem) from the main thread (`AppHandle::update`).
- Nor does the application menu (the menu bar's « Greffier » menu): Rune keeps winit's, in English with the executable's name, or an empty one for an app started as an accessory, and its API can neither take items out of it nor title them. We replace its items ourselves in `objc2`, next to the menu bar icon; Rune's Édition and Fenêtre menus are named in French with `rune::set_labels`.
- Screen + Mac audio capture (ScreenCaptureKit) also has to be written ourselves; Rune only records the microphone.
- Rune does not build an app: we have our own bundle script (Info.plist, entitlements, signing).
