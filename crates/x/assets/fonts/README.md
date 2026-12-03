# Card fonts

Embedded in the Report and Stats image cards (`crates/x/src/cards.rs`). Both families are
licensed under the SIL Open Font License 1.1; the licence texts sit beside the files.

| File | Source |
|---|---|
| `Manrope-{Medium,Bold,ExtraBold}.ttf` | npm `@expo-google-fonts/manrope` 0.4.3 (Google Fonts static instances) |
| `JetBrainsMono-{Medium,Bold}.ttf` | npm `@expo-google-fonts/jetbrains-mono` 0.4.1 |

creator-web's `scripts/fonts/Manrope-*.ttf` were tried first, but every weight there names its
family "Manrope ExtraLight", so a renderer cannot tell the weights apart.
