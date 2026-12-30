//! AppleSkin for Horizon: saturation, hunger/health previews, exhaustion underlay,
//! graphical food tooltips, and F3 debug food info matching original AppleSkin 26.3,
//! with full Minecraft vanilla/HD and AppleSkin resource pack compatibility.

mod logic;

use std::borrow::Cow;
use std::sync::Mutex;

use logic::{
    ConsumeEffectInfo, FlashState, FoodOutline, FoodValue, ICON, PALETTE, SATURATION,
    TooltipFoodOverlay, capped_saturation_gained, cell_color, compute_hud_offsets,
    estimated_health_increment, exhaustion_width, format_debug_food_line, health_overlay_icons,
    horizon_tooltip_layout, horizon_tooltip_position, hud_bar_anchors, hunger_overlay_icons,
    parse_consumable_effects, parse_food, saturation_overlay_icons, tooltip_saturation_u,
    with_alpha,
};
use mod_api::{
    ClientHost, ClientTickPostEvent, ComponentId, DebugEntry, DebugEntryLinesEvent, DebugGroup,
    DrawContext, EffectCategory, Flow, GuiDraw, GuiLayerPostEvent, GuiLayerPreEvent, Hand,
    HealthHudEvent, Hooks, HudStatusLayoutEvent, Identifier, ItemKey, ItemResource, ItemStack,
    RegisterDebugEntriesEvent, Registrar, RegistrationContext, RenderTooltipGatherComponentsEvent,
    RenderTooltipPreEvent, RenderTooltipTransformEvent, ScreenRenderPostEvent, SettingSpec, Text,
    TooltipDisplay, TooltipElement, TooltipImage, TooltipImageSource,
    client::hud_layout::{Blend, PoseOp},
};

const DEBUG_FOOD_STATS_ID: &str = "appleskin:food_stats";
const ICONS_TEXTURE: &str = "appleskin:textures/icons.png";
const OUTLINE_SPRITE: &str = "appleskin:tooltip_hunger_outline";
const TOOLTIP_MARKER_ITEM: &str = "minecraft:structure_void";

#[derive(Clone, Debug)]
struct InspectedFood {
    food: FoodValue,
    effects: Vec<ConsumeEffectInfo>,
    is_rotten: bool,
}

#[derive(Clone, Debug)]
struct PendingTooltip {
    box_x: f32,
    box_y: f32,
    y_off: f32,
    scale: f32,
    offset: [f32; 2],
    confirmed: bool,
    overlay: TooltipFoodOverlay,
}

#[derive(Clone, Copy, Debug, Default)]
struct HudSnapshot {
    tick: i32,
    hardcore: bool,
    vehicle_hearts: i32,
    max_health: f32,
    absorption: f32,
    regeneration: bool,
    valid: bool,
}

#[derive(Default)]
struct ModState {
    gui_ticks: i32,
    flash: FlashState,
    riding_mount: bool,
    show_food_while_riding: bool,
    hud: HudSnapshot,
    marker_item: Option<ItemKey>,
    icons_texture: Option<Identifier>,
    pending_tooltips: Vec<PendingTooltip>,
}

#[derive(Default)]
struct Mod {
    state: Mutex<ModState>,
}

fn lock_state(mutex: &Mutex<ModState>) -> std::sync::MutexGuard<'_, ModState> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn marker_item_key(host: &dyn ClientHost, state: &mut ModState) -> Option<ItemKey> {
    if state.marker_item.is_none()
        && let Ok(id) = Identifier::parse(TOOLTIP_MARKER_ITEM)
    {
        state.marker_item = host.item_key(&id);
    }
    state.marker_item
}

fn icons_texture_id(state: &mut ModState) -> Option<Identifier> {
    if state.icons_texture.is_none() {
        state.icons_texture = Identifier::parse(ICONS_TEXTURE).ok();
    }
    state.icons_texture.clone()
}

fn gui_sprite(sprite: &'static str, x: i32, y: i32, w: i32, h: i32, color: u32) -> GuiDraw {
    GuiDraw::Sprite {
        sprite: Cow::Borrowed(sprite),
        x,
        y,
        w,
        h,
        region: None,
        color,
        blend: Blend::Textured,
    }
}

fn gui_icons_blit(
    id: &Identifier,
    x: i32,
    y: i32,
    u: f32,
    v: f32,
    w: i32,
    h: i32,
    color: u32,
) -> GuiDraw {
    GuiDraw::Texture {
        id: id.clone(),
        x,
        y,
        w,
        h,
        uv: [u, v],
        src: [w, h],
        tex: [256, 256],
        color,
    }
}

fn food_sprite_name(rotten: bool, kind: FoodSpriteKind) -> &'static str {
    match (rotten, kind) {
        (false, FoodSpriteKind::Empty) => "hud/food_empty",
        (false, FoodSpriteKind::Half) => "hud/food_half",
        (false, FoodSpriteKind::Full) => "hud/food_full",
        (true, FoodSpriteKind::Empty) => "hud/food_empty_hunger",
        (true, FoodSpriteKind::Half) => "hud/food_half_hunger",
        (true, FoodSpriteKind::Full) => "hud/food_full_hunger",
    }
}

#[derive(Clone, Copy)]
enum FoodSpriteKind {
    Empty,
    Half,
    Full,
}

fn heart_sprite_name(hardcore: bool, kind: HeartSpriteKind) -> &'static str {
    match (hardcore, kind) {
        (false, HeartSpriteKind::Container) => "hud/heart/container",
        (false, HeartSpriteKind::Half) => "hud/heart/half",
        (false, HeartSpriteKind::Full) => "hud/heart/full",
        (true, HeartSpriteKind::Container) => "hud/heart/container_hardcore",
        (true, HeartSpriteKind::Half) => "hud/heart/hardcore_half",
        (true, HeartSpriteKind::Full) => "hud/heart/hardcore_full",
    }
}

#[derive(Clone, Copy)]
enum HeartSpriteKind {
    Container,
    Half,
    Full,
}

fn inspect_food(host: &dyn ClientHost, stack: &ItemStack) -> Option<InspectedFood> {
    let food_id = ComponentId::new("minecraft:food")?;
    let consumable_id = ComponentId::new("minecraft:consumable")?;
    let resource = ItemResource::of(stack);

    let food_tag = resource.value(host, &food_id)?;
    let food = parse_food(&food_tag)?;

    let consumable_tag = resource.value(host, &consumable_id);
    let is_consumable = consumable_tag.is_some() || resource.use_duration(host).unwrap_or(0) > 0;
    if !is_consumable {
        return None;
    }

    let mut effects = consumable_tag
        .as_ref()
        .map(parse_consumable_effects)
        .unwrap_or_default();

    // Fallback when a built-in food item exposes use_duration without inline consumable NBT.
    if consumable_tag.is_none() {
        const BUILTIN_EFFECTS: &[(&str, &str, i32, i32)] = &[
            ("minecraft:rotten_flesh", "minecraft:hunger", 600, 0),
            ("minecraft:spider_eye", "minecraft:poison", 100, 0),
            ("minecraft:poisonous_potato", "minecraft:poison", 100, 0),
            ("minecraft:pufferfish", "minecraft:poison", 1200, 1),
            ("minecraft:golden_apple", "minecraft:regeneration", 100, 1),
            ("minecraft:enchanted_golden_apple", "minecraft:regeneration", 400, 1),
        ];
        for &(item_id, eff_id, duration, amplifier) in BUILTIN_EFFECTS {
            if Identifier::parse(item_id)
                .ok()
                .and_then(|ident| host.item_key(&ident))
                == Some(stack.item())
            {
                effects.push(ConsumeEffectInfo {
                    id: eff_id.to_owned(),
                    duration,
                    amplifier,
                });
                break;
            }
        }
    }

    let is_rotten = effects.iter().any(|eff| {
        host.effect_key(&eff.id)
            .and_then(|key| key.category(host))
            == Some(EffectCategory::Harmful)
    });

    Some(InspectedFood {
        food,
        effects,
        is_rotten,
    })
}

fn draw_saturation_icons(
    draw: &mut dyn DrawContext,
    icons_id: Option<&Identifier>,
    right: f32,
    top: f32,
    offsets: &[[i32; 2]],
    saturation_level: f32,
    saturation_gained: f32,
    alpha: f32,
) {
    let icons = saturation_overlay_icons(saturation_level, saturation_gained);
    if icons.is_empty() {
        return;
    }
    let ri = right.round() as i32;
    let ti = top.round() as i32;
    let tint = with_alpha(0xFFFFFF, alpha);

    if let Some(id) = icons_id {
        let draws: Vec<GuiDraw> = icons
            .iter()
            .map(|&(i, frame)| {
                let [ox, oy] = offsets.get(i).copied().unwrap_or([-(i as i32 * 8) - 9, 0]);
                gui_icons_blit(id, ri + ox, ti + oy, frame as f32 * ICON, 0.0, 9, 9, tint)
            })
            .collect();
        if draw.gui_paint_checked(&draws).is_ok() {
            return;
        }
    }

    let a = (alpha.clamp(0.0, 1.0) * 255.0).floor() as u32;
    for (i, frame) in icons {
        let [ox, oy] = offsets.get(i).copied().unwrap_or([-(i as i32 * 8) - 9, 0]);
        let x = ri as f32 + ox as f32;
        let y = ti as f32 + oy as f32;
        for (row, line) in SATURATION[frame].iter().enumerate() {
            for (col, ch) in line.bytes().enumerate() {
                if let Some(argb) = cell_color(ch) {
                    let color = (a << 24) | (argb & 0x00FF_FFFF);
                    draw.fill([x + col as f32, y + row as f32, 1.0, 1.0], color);
                }
            }
        }
    }
}

fn draw_exhaustion_underlay(
    draw: &mut dyn DrawContext,
    icons_id: Option<&Identifier>,
    right: f32,
    top: f32,
    exhaustion: f32,
) {
    let w = exhaustion_width(exhaustion);
    if w <= 0 {
        return;
    }
    let ri = right.round() as i32;
    let ti = top.round() as i32;
    let tint = with_alpha(0xFFFFFF, 0.75);
    if let Some(id) = icons_id {
        let draws = [gui_icons_blit(id, ri - w, ti, (81 - w) as f32, 18.0, w, 9, tint)];
        if draw.gui_paint_checked(&draws).is_ok() {
            return;
        }
    }

    let pixel = with_alpha(PALETTE[9], 0.75);
    for row in 0..9 {
        for col in (81 - w)..81 {
            if (row + col) % 2 == 1 {
                draw.fill(
                    [(ri as f32 - 81.0) + col as f32, ti as f32 + row as f32, 1.0, 1.0],
                    pixel,
                );
            }
        }
    }
}

fn draw_tooltip_saturation_fallback(
    draw: &mut dyn DrawContext,
    x: f32,
    y: f32,
    share: f32,
    negative: bool,
    alpha: f32,
) {
    let rgb = if negative { 0xE01700 } else { 0xC2A100 };
    let border = with_alpha(0x0A0A0A, alpha);
    let fill = with_alpha(rgb, alpha);
    draw.fill([x + 1.0, y + 1.0, 5.0, 5.0], border);
    let cols = if share >= 1.0 {
        4
    } else if share > 0.5 {
        3
    } else if share > 0.25 {
        2
    } else if share > 0.0 {
        1
    } else {
        0
    };
    if cols > 0 {
        draw.fill([x + 1.0, y + 2.0, cols as f32, 3.0], fill);
    }
}

fn draw_food_tooltip(
    draw: &mut dyn DrawContext,
    icons_id: Option<&Identifier>,
    pending: &PendingTooltip,
) {
    let overlay = &pending.overlay;
    let default_hunger = overlay.default_food.nutrition;
    let modified_hunger = overlay.modified_food.nutrition;
    let base_x = pending.box_x.round() as i32;
    let base_y = (pending.box_y + pending.y_off).round() as i32;

    let transformed = (pending.scale - 1.0).abs() > 1e-4
        || pending.offset[0] != 0.0
        || pending.offset[1] != 0.0;

    let mut draws = Vec::with_capacity(64);
    if transformed {
        draws.push(GuiDraw::Push(vec![
            PoseOp::Translate(
                pending.box_x + pending.offset[0],
                pending.box_y + pending.offset[1],
            ),
            PoseOp::Scale(pending.scale, pending.scale),
            PoseOp::Translate(-pending.box_x, -pending.box_y),
        ]));
    }

    // Hunger row (right to left so drumsticks face the right way).
    let mut x = base_x + (overlay.hunger_bars - 1) * 9;
    let y = base_y;
    let empty_sprite = food_sprite_name(false, FoodSpriteKind::Empty);
    let default_tint = with_alpha(0xFFFFFF, 0.25);

    let mut i = 0;
    while i < overlay.hunger_bars * 2 {
        draws.push(gui_sprite(empty_sprite, x, y, 9, 9, 0xFFFF_FFFF));

        let outline = FoodOutline::classify(modified_hunger, default_hunger, i);
        if outline != FoodOutline::Normal {
            draws.push(gui_sprite(OUTLINE_SPRITE, x, y, 9, 9, outline.argb()));
        }

        let default_half = default_hunger - 1 == i;
        let default_sprite = food_sprite_name(
            overlay.is_rotten,
            if default_half {
                FoodSpriteKind::Half
            } else {
                FoodSpriteKind::Full
            },
        );
        draws.push(gui_sprite(default_sprite, x, y, 9, 9, default_tint));

        if modified_hunger > i {
            let modified_half = modified_hunger - 1 == i;
            let modified_sprite = food_sprite_name(
                overlay.is_rotten,
                if modified_half {
                    FoodSpriteKind::Half
                } else {
                    FoodSpriteKind::Full
                },
            );
            draws.push(gui_sprite(modified_sprite, x, y, 9, 9, 0xFFFF_FFFF));
        }

        x -= 9;
        i += 2;
    }

    if let Some(ref text) = overlay.hunger_bars_text {
        x += 18;
        draws.push(GuiDraw::Push(vec![
            PoseOp::Translate(x as f32, y as f32),
            PoseOp::Scale(0.75, 0.75),
        ]));
        draws.push(GuiDraw::Text {
            text: Text::literal(text),
            x: 2,
            y: 2,
            color: 0xFFAA_AAAA,
            shadow: true,
        });
        draws.push(GuiDraw::Pop);
    }

    // Saturation row (right to left, 7x7 icons).
    let mut sx = base_x + (overlay.saturation_bars - 1) * 7;
    let sy = base_y + 10;
    let modified_sat = overlay.modified_food.saturation;
    let abs_sat = modified_sat.abs();
    let v = if modified_sat >= 0.0 { 27.0 } else { 34.0 };

    if let Some(id) = icons_id {
        let mut j = 0;
        while j < overlay.saturation_bars * 2 {
            let share = (abs_sat - j as f32) / 2.0;
            let alpha = if abs_sat <= j as f32 { 0.5 } else { 1.0 };
            let u = tooltip_saturation_u(share);
            draws.push(gui_icons_blit(
                id,
                sx,
                sy,
                u,
                v,
                7,
                7,
                with_alpha(0xFFFFFF, alpha),
            ));
            sx -= 7;
            j += 2;
        }
    } else {
        sx -= overlay.saturation_bars * 7;
    }

    if let Some(ref text) = overlay.saturation_bars_text {
        sx += 14;
        draws.push(GuiDraw::Push(vec![
            PoseOp::Translate(sx as f32, sy as f32),
            PoseOp::Scale(0.75, 0.75),
        ]));
        draws.push(GuiDraw::Text {
            text: Text::literal(text),
            x: 2,
            y: 1,
            color: 0xFFAA_AAAA,
            shadow: true,
        });
        draws.push(GuiDraw::Pop);
    }

    if transformed {
        draws.push(GuiDraw::Pop);
    }

    let painted = draw.gui_paint_checked(&draws).is_ok();
    if !painted || icons_id.is_none() {
        let mut fx = (base_x + (overlay.saturation_bars - 1) * 7) as f32;
        let fy = sy as f32;
        let mut j = 0;
        while j < overlay.saturation_bars * 2 {
            let share = (abs_sat - j as f32) / 2.0;
            let alpha = if abs_sat <= j as f32 { 0.5 } else { 1.0 };
            draw_tooltip_saturation_fallback(draw, fx, fy, share, modified_sat < 0.0, alpha);
            fx -= 7.0;
            j += 2;
        }
    }
}

fn should_show_tooltip(host: &dyn ClientHost, stack: &ItemStack) -> bool {
    let is_creative = host
        .local_player()
        .and_then(|p| p.is_creative(host))
        .unwrap_or(false);
    if !TooltipDisplay::for_stack(stack).name_visible(is_creative) {
        return false;
    }
    let show_shift = host
        .setting_bool("show_food_values_in_tooltip")
        .unwrap_or(true);
    let show_always = host
        .setting_bool("show_food_values_in_tooltip_always")
        .unwrap_or(true);
    (show_shift && host.modifiers().shift()) || show_always
}

fn build_tooltip_overlay(host: &dyn ClientHost, stack: &ItemStack) -> Option<TooltipFoodOverlay> {
    if !should_show_tooltip(host, stack) {
        return None;
    }
    let inspected = inspect_food(host, stack)?;
    let overlay = TooltipFoodOverlay::new(inspected.food, inspected.food, inspected.is_rotten);
    overlay.should_render().then_some(overlay)
}

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let toggles = [
            (
                "show_food_values_in_tooltip",
                "text.autoconfig.appleskin.option.showFoodValuesInTooltip",
                "text.autoconfig.appleskin.option.showFoodValuesInTooltip.@Tooltip",
                true,
            ),
            (
                "show_food_values_in_tooltip_always",
                "text.autoconfig.appleskin.option.showFoodValuesInTooltipAlways",
                "text.autoconfig.appleskin.option.showFoodValuesInTooltipAlways.@Tooltip",
                true,
            ),
            (
                "show_saturation_hud_overlay",
                "text.autoconfig.appleskin.option.showSaturationHudOverlay",
                "text.autoconfig.appleskin.option.showSaturationHudOverlay.@Tooltip",
                true,
            ),
            (
                "show_food_values_hud_overlay",
                "text.autoconfig.appleskin.option.showFoodValuesHudOverlay",
                "text.autoconfig.appleskin.option.showFoodValuesHudOverlay.@Tooltip",
                true,
            ),
            (
                "show_food_values_hud_overlay_when_offhand",
                "text.autoconfig.appleskin.option.showFoodValuesHudOverlayWhenOffhand",
                "text.autoconfig.appleskin.option.showFoodValuesHudOverlayWhenOffhand.@Tooltip",
                true,
            ),
            (
                "show_food_exhaustion_hud_underlay",
                "text.autoconfig.appleskin.option.showFoodExhaustionHudUnderlay",
                "text.autoconfig.appleskin.option.showFoodExhaustionHudUnderlay.@Tooltip",
                true,
            ),
            (
                "show_food_health_hud_overlay",
                "text.autoconfig.appleskin.option.showFoodHealthHudOverlay",
                "text.autoconfig.appleskin.option.showFoodHealthHudOverlay.@Tooltip",
                true,
            ),
            (
                "show_vanilla_animations_overlay",
                "text.autoconfig.appleskin.option.showVanillaAnimationsOverlay",
                "text.autoconfig.appleskin.option.showVanillaAnimationsOverlay.@Tooltip",
                true,
            ),
        ];
        for (key, label, tooltip, default) in toggles {
            let _ = r.register_setting(SettingSpec::toggle(key, label, default).tooltip(tooltip));
        }
        let _ = r.register_setting(
            SettingSpec::range(
                "max_hud_overlay_flash_alpha",
                "text.autoconfig.appleskin.option.maxHudOverlayFlashAlpha",
                0.0,
                1.0,
                0.05,
                0.65,
            )
            .tooltip("text.autoconfig.appleskin.option.maxHudOverlayFlashAlpha.@Tooltip"),
        );
        // Request the optional `horizon:exhaustion_sync` channel so Horizon's integrated
        // and dedicated servers deliver `player.food(host).exhaustion` to this client mod.
        r.ask_player_exhaustion();
    }

    fn register_debug_entries(
        &self,
        _cx: &RegistrationContext,
        event: &mut RegisterDebugEntriesEvent<'_>,
    ) {
        event.entries.push(DebugEntry {
            id: DEBUG_FOOD_STATS_ID.to_owned(),
            group: DebugGroup::Position,
        });
    }

    fn debug_entry_lines(&self, host: &dyn ClientHost, event: &mut DebugEntryLinesEvent<'_>) {
        if event.id != DEBUG_FOOD_STATS_ID {
            return;
        }
        let Some(player) = host.local_player() else {
            return;
        };
        let Some(food) = player.food(host) else {
            return;
        };
        event
            .lines
            .push(format_debug_food_line(food.level, food.saturation, food.exhaustion));
    }

    fn client_tick_post(&self, host: &mut dyn ClientHost, _event: &mut ClientTickPostEvent) {
        let max_alpha = host
            .setting_f64("max_hud_overlay_flash_alpha")
            .unwrap_or(0.65) as f32;
        let paused = host.is_paused();
        let mut state = lock_state(&self.state);
        state.flash.tick(max_alpha);
        if !paused {
            state.gui_ticks = state.gui_ticks.wrapping_add(1);
        }
    }

    fn hud_status_layout(
        &self,
        _host: &mut dyn ClientHost,
        event: &mut HudStatusLayoutEvent<'_>,
    ) {
        let mut state = lock_state(&self.state);
        state.riding_mount = false;
        state.hud.valid = false;
        state.show_food_while_riding = event.layout.show_food_while_riding;
    }

    fn health_hud(
        &self,
        _host: &mut dyn ClientHost,
        event: &mut HealthHudEvent<'_>,
    ) -> Option<Vec<GuiDraw>> {
        lock_state(&self.state).hud = HudSnapshot {
            tick: event.inputs.tick,
            hardcore: event.inputs.hardcore,
            vehicle_hearts: event.inputs.vehicle_hearts,
            max_health: event.inputs.max_health,
            absorption: event.inputs.absorption,
            regeneration: event.inputs.regeneration,
            valid: true,
        };
        None
    }

    fn gui_layer_pre(&self, host: &dyn ClientHost, event: &mut GuiLayerPreEvent<'_>) -> Flow {
        match event.layer {
            "minecraft:hotbar" => {
                let mut state = lock_state(&self.state);
                state.riding_mount = false;
                state.show_food_while_riding = false;
                state.hud.valid = false;
            }
            "minecraft:vehicle_health" => {
                lock_state(&self.state).riding_mount = true;
            }
            "minecraft:player_health" => {
                let (show_food, icons_id) = {
                    let mut state = lock_state(&self.state);
                    let show_food = if state.hud.valid {
                        state.hud.vehicle_hearts == 0 || state.show_food_while_riding
                    } else {
                        !state.riding_mount
                    };
                    (show_food, icons_texture_id(&mut state))
                };
                if !show_food
                    || !host
                        .setting_bool("show_food_exhaustion_hud_underlay")
                        .unwrap_or(true)
                {
                    return Flow::Continue;
                }
                let Some(player) = host.local_player() else {
                    return Flow::Continue;
                };
                if player.is_creative(host).unwrap_or(false)
                    || player.is_spectator(host).unwrap_or(false)
                {
                    return Flow::Continue;
                }
                let Some(food) = player.food(host) else {
                    return Flow::Continue;
                };
                let [width, height] = event.draw.size();
                let (_left, right, top) = hud_bar_anchors(width, height);
                draw_exhaustion_underlay(event.draw, icons_id.as_ref(), right, top, food.exhaustion);
            }
            _ => {}
        }
        Flow::Continue
    }

    fn gui_layer_post(&self, host: &dyn ClientHost, event: &mut GuiLayerPostEvent<'_>) {
        if event.layer != "minecraft:player_health" {
            return;
        }
        let (hud, show_food_while_riding, riding_mount, fallback_ticks, icons_id) = {
            let mut state = lock_state(&self.state);
            let hud = state.hud;
            let show_food_while_riding = state.show_food_while_riding;
            let riding = state.riding_mount;
            state.riding_mount = false;
            state.hud.valid = false;
            (
                hud,
                show_food_while_riding,
                riding,
                state.gui_ticks,
                icons_texture_id(&mut state),
            )
        };

        let show_saturation = host
            .setting_bool("show_saturation_hud_overlay")
            .unwrap_or(true);
        let show_food_values = host
            .setting_bool("show_food_values_hud_overlay")
            .unwrap_or(true);
        let show_offhand = host
            .setting_bool("show_food_values_hud_overlay_when_offhand")
            .unwrap_or(true);
        let show_health = host
            .setting_bool("show_food_health_hud_overlay")
            .unwrap_or(true);
        let animate = host
            .setting_bool("show_vanilla_animations_overlay")
            .unwrap_or(true);

        if !show_saturation && !show_food_values && !show_health {
            return;
        }

        let Some(player) = host.local_player() else {
            return;
        };
        if player.is_creative(host).unwrap_or(false) || player.is_spectator(host).unwrap_or(false) {
            return;
        }
        let Some(food) = player.food(host) else {
            return;
        };
        let Some(living) = host.living(player.entity()) else {
            return;
        };
        let health = living.health(host).unwrap_or(20.0);
        let max_health = if hud.valid {
            hud.max_health
        } else {
            living.max_health(host).unwrap_or(20.0)
        };
        let absorption = if hud.valid {
            hud.absorption
        } else {
            living.absorption(host).unwrap_or(0.0)
        };

        let has_regen = if hud.valid {
            hud.regeneration
        } else {
            host.effect_key("minecraft:regeneration")
                .is_some_and(|k| living.potion_affected(host, k))
        };
        let has_poison = host
            .effect_key("minecraft:poison")
            .is_some_and(|k| living.potion_affected(host, k));
        let has_wither = host
            .effect_key("minecraft:wither")
            .is_some_and(|k| living.potion_affected(host, k));

        let gui_ticks = if hud.valid { hud.tick } else { fallback_ticks };
        let hardcore = hud.valid && hud.hardcore;
        let show_food = if hud.valid {
            hud.vehicle_hearts == 0 || show_food_while_riding
        } else {
            !riding_mount
        };

        let offsets = compute_hud_offsets(
            gui_ticks,
            health,
            max_health,
            absorption,
            food.level,
            food.saturation,
            has_regen,
            animate,
        );

        let [width, height] = event.draw.size();
        let (left, right, top) = hud_bar_anchors(width, height);
        let li = left.round() as i32;
        let ri = right.round() as i32;
        let ti = top.round() as i32;

        if show_food && show_saturation {
            draw_saturation_icons(
                event.draw,
                icons_id.as_ref(),
                right,
                top,
                &offsets.food,
                food.saturation,
                0.0,
                1.0,
            );
        }

        let held = [Some(Hand::Main), show_offhand.then_some(Hand::Off)]
            .into_iter()
            .flatten()
            .find_map(|hand| {
                let stack = living.hand_item(host, hand)?;
                let inspected = inspect_food(host, &stack)?;
                let can_eat = player
                    .can_eat(host, inspected.food.can_always_eat)
                    .unwrap_or(false);
                can_eat.then_some(inspected)
            });

        let Some(inspected) = held else {
            lock_state(&self.state).flash.reset();
            return;
        };
        let flash_alpha = lock_state(&self.state).flash.alpha;
        if flash_alpha <= 0.0 {
            return;
        }

        if show_food && show_food_values {
            let empty_sprite = food_sprite_name(inspected.is_rotten, FoodSpriteKind::Empty);
            let bg_tint = with_alpha(0xFFFFFF, flash_alpha * 0.25);
            let fg_tint = with_alpha(0xFFFFFF, flash_alpha);
            let mut draws = Vec::with_capacity(20);
            for (idx, is_half) in hunger_overlay_icons(food.level, inspected.food.nutrition) {
                let [ox, oy] = offsets
                    .food
                    .get(idx)
                    .copied()
                    .unwrap_or([-(idx as i32 * 8) - 9, 0]);
                let x = ri + ox;
                let y = ti + oy;
                draws.push(gui_sprite(empty_sprite, x, y, 9, 9, bg_tint));
                let icon_sprite = food_sprite_name(
                    inspected.is_rotten,
                    if is_half {
                        FoodSpriteKind::Half
                    } else {
                        FoodSpriteKind::Full
                    },
                );
                draws.push(gui_sprite(icon_sprite, x, y, 9, 9, fg_tint));
            }
            if !draws.is_empty() {
                let _ = event.draw.gui_paint_checked(&draws);
            }

            if show_saturation {
                let gained = capped_saturation_gained(
                    food.level,
                    food.saturation,
                    inspected.food.nutrition,
                    inspected.food.saturation,
                );
                draw_saturation_icons(
                    event.draw,
                    icons_id.as_ref(),
                    right,
                    top,
                    &offsets.food,
                    food.saturation,
                    gained,
                    flash_alpha,
                );
            }
        }

        let is_peaceful = player
            .level(host)
            .and_then(|lvl| lvl.difficulty(host))
            == Some("peaceful");
        if show_health
            && !is_peaceful
            && !offsets.health.is_empty()
            && food.level < 18
            && !has_poison
            && !has_wither
            && !has_regen
        {
            let inc = estimated_health_increment(
                health,
                max_health,
                food.level,
                food.saturation,
                food.exhaustion,
                inspected.food,
                &inspected.effects,
                true,
            );
            let modified_health = (health + inc).min(max_health);
            if modified_health > health {
                let bg_tint = with_alpha(0xFFFFFF, flash_alpha * 0.25);
                let fg_tint = with_alpha(0xFFFFFF, flash_alpha);
                let container_sprite = heart_sprite_name(hardcore, HeartSpriteKind::Container);
                let mut draws = Vec::with_capacity(20);
                for (idx, is_half) in health_overlay_icons(health, modified_health) {
                    let [ox, oy] = offsets
                        .health
                        .get(idx)
                        .copied()
                        .unwrap_or([(idx as i32 % 10) * 8, -(idx as i32 / 10) * 10]);
                    let x = li + ox;
                    let y = ti + oy;
                    draws.push(gui_sprite(container_sprite, x, y, 9, 9, bg_tint));
                    let heart_sprite = heart_sprite_name(
                        hardcore,
                        if is_half {
                            HeartSpriteKind::Half
                        } else {
                            HeartSpriteKind::Full
                        },
                    );
                    draws.push(gui_sprite(heart_sprite, x, y, 9, 9, fg_tint));
                }
                if !draws.is_empty() {
                    let _ = event.draw.gui_paint_checked(&draws);
                }
            }
        }
    }

    fn render_tooltip_gather_components(
        &self,
        host: &dyn ClientHost,
        event: &mut RenderTooltipGatherComponentsEvent<'_>,
    ) -> Flow {
        let Some(overlay) = build_tooltip_overlay(host, event.stack) else {
            return Flow::Continue;
        };
        let marker = {
            let mut state = lock_state(&self.state);
            marker_item_key(host, &mut state)
        };
        let Some(marker_key) = marker else {
            return Flow::Continue;
        };

        let hunger_text_w = overlay
            .hunger_bars_text
            .as_deref()
            .map(|t| host.text_width(&Text::literal(t)).unwrap_or(0) as f32)
            .unwrap_or(0.0);
        let sat_text_w = overlay
            .saturation_bars_text
            .as_deref()
            .map(|t| host.text_width(&Text::literal(t)).unwrap_or(0) as f32)
            .unwrap_or(0.0);

        event.elements.push(TooltipElement::Image(TooltipImage {
            source: TooltipImageSource::ItemPart(ItemStack::of(marker_key)),
            size: [overlay.width(hunger_text_w, sat_text_w), overlay.height()],
        }));
        Flow::Continue
    }

    fn render_tooltip_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut RenderTooltipPreEvent<'_>,
    ) -> Flow {
        let Some(stack) = event.stack else {
            return Flow::Continue;
        };
        let marker_key = {
            let mut state = lock_state(&self.state);
            marker_item_key(host, &mut state)
        };
        let Some(marker_key) = marker_key else {
            return Flow::Continue;
        };
        let Some(marker_idx) = event.elements.iter().position(|elem| {
            matches!(
                elem,
                TooltipElement::Image(TooltipImage {
                    source: TooltipImageSource::ItemPart(item),
                    ..
                }) if item.item() == marker_key
            )
        }) else {
            return Flow::Continue;
        };
        let Some(overlay) = build_tooltip_overlay(host, stack) else {
            return Flow::Continue;
        };

        let sizes: Vec<[f32; 2]> = event
            .elements
            .iter()
            .map(|elem| match elem {
                TooltipElement::Text(text, _) => {
                    [host.text_width(text).unwrap_or(0) as f32, 10.0]
                }
                TooltipElement::Image(img) => img.size,
            })
            .collect();
        let (box_size, offsets) = horizon_tooltip_layout(&sizes);
        let (tx, ty) = horizon_tooltip_position(
            (event.place.x as f32, event.place.y as f32),
            (event.screen_width as f32, event.screen_height as f32),
            (box_size[0].ceil(), box_size[1].ceil()),
        );
        let y_off = offsets.get(marker_idx).copied().unwrap_or(0.0);

        let mut state = lock_state(&self.state);
        if state.pending_tooltips.len() < 8 {
            state.pending_tooltips.push(PendingTooltip {
                box_x: tx,
                box_y: ty,
                y_off,
                scale: 1.0,
                offset: [0.0, 0.0],
                confirmed: false,
                overlay,
            });
        }
        Flow::Continue
    }

    fn render_tooltip_transform(
        &self,
        _host: &dyn ClientHost,
        event: &mut RenderTooltipTransformEvent<'_>,
    ) {
        if event.stack.is_none() {
            return;
        }
        let mut state = lock_state(&self.state);
        if let Some(last) = state.pending_tooltips.iter_mut().rev().find(|t| !t.confirmed) {
            last.box_x = event.x as f32;
            last.box_y = event.y as f32;
            last.scale = event.scale;
            last.offset = *event.offset;
            last.confirmed = true;
        }
    }

    fn screen_render_post(&self, _host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        let (pending, icons_id) = {
            let mut state = lock_state(&self.state);
            let pending = std::mem::take(&mut state.pending_tooltips);
            let icons_id = if pending.iter().any(|t| t.confirmed) {
                icons_texture_id(&mut state)
            } else {
                None
            };
            (pending, icons_id)
        };
        for tooltip in pending {
            if tooltip.confirmed {
                draw_food_tooltip(event.draw, icons_id.as_ref(), &tooltip);
            }
        }
    }
}
