# AppleSkin (Horizon WASM)

A client-side WebAssembly port of [AppleSkin](https://github.com/squeek502/AppleSkin) for the **Horizon** Minecraft client (`api = "0.2"`).

## Features (1.1.3)

- **Minecraft resource pack support (vanilla, HD & AppleSkin packs)**: Draws vanilla hunger/heart sprites and `appleskin:tooltip_hunger_outline` through `GuiDraw::Sprite`, and draws `assets/appleskin/textures/icons.png` through `GuiDraw::Texture` with normalized `256×256` UVs so 16x/32x/64x/128x resource packs and AppleSkin texture overrides scale and render accurately.
- **Saturation HUD overlay**: Renders golden-brown saturation icons over the hunger bar using AppleSkin's original sprites (`appleskin:textures/icons.png`).
- **Exhaustion HUD underlay**: Requests `horizon:exhaustion_sync` via `Registrar::ask_player_exhaustion()` and renders your exhaustion progress (`0..4`) behind the hunger bar.
- **Held food preview**: Flashes restored hunger drumsticks, gained saturation, and estimated restored health hearts (natural regeneration + consume `minecraft:regeneration` effect) while holding food in your main hand or off-hand, matching vanilla icon jitter animations via `health_hud` tick sync, showing Hardcore hearts in Hardcore worlds, skipping estimated health in Peaceful difficulty, and following `hud_status_layout` mount food visibility.
- **Graphical food tooltips**: Displays restored hunger drumsticks, modified outline states, `"xN"` overflow labels, and saturation icons in food item tooltips (respecting Shift-key vs Always settings, creative `TooltipDisplay`, harmful/rotten effects, and `render_tooltip_transform` scale/offset).
- **F3 Debug Screen entry**: Registers `appleskin:food_stats` showing `hunger: <level>, sat: <sat>, exh: <exh>/4` (matching original `#.##` saturation formatting).
- **Mod settings & translations**: Registers all original AppleSkin toggles and flash-alpha slider with 22 language files under `assets/appleskin/lang/`.

## Building

CI automatically builds and checks `appleskin_hzn.hmod` via GitHub Actions (`.github/workflows/build-wasm.yml`):

```bash
cargo horizon-mod build --wasm
cargo horizon-mod check target/horizon-mod/appleskin_hzn.hmod
```
