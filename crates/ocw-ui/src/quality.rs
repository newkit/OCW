//! The quality preset in both apps (spec §14 Phase 10 B7): the console's
//! `quality [auto|low|medium|high]` (what `display.quality` runs) and
//! `gpu` (the GPU API, the adapter and the quality that runs). The level
//! comes from `ocw_client::quality::resolve` – `auto` by the app's
//! [`QualityContext`] (the GPU API and the device) – and goes to the
//! renderer as `ocw_render::quality::RenderQuality`.

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::quality::{DeviceInfo, GpuApi, QualitySetting, XrHeadset, resolve_session};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_render::quality::{QualityLevel, QualityPreset, RenderQuality};

/// What `auto` decides by: the app's GPU API and the device (the desktop:
/// native, nothing known about the device).
#[derive(Resource, Debug, Clone, Default)]
pub struct QualityContext {
    pub api: GpuApi,
    pub device: DeviceInfo,
    /// An immersive session runs on this headset (spec §14 Phase 14, 14I
    /// W3: `auto` on a Quest 1 is the `quest1` level); `None`: the flat
    /// view.
    pub xr: Option<XrHeadset>,
    /// The level in an immersive session whatever else (the browser's
    /// `xrquality=`, spec 14I *The headset level*; `None`: by the rules,
    /// `ocw_client::quality::resolve_xr`).
    pub xr_level: Option<QualityLevel>,
    /// The page offers VR on this standalone headset, in the flat view
    /// ([`Self::shadows`]); `None`: any other screen.
    pub xr_offered: Option<XrHeadset>,
}

impl QualityContext {
    /// Whether the sun's shadow maps are drawn, as far as the headset goes
    /// (`setting`: the chosen one). The flat view keeps its chosen level,
    /// but on a standalone headset that offers VR it draws no shadow maps
    /// when the level in VR has none: half the draw calls of the Quest 3's
    /// flat page were theirs (462 of 908, 2026-12-26), for a picture the
    /// rider leaves with Enter VR, and their pipelines compiled first.
    pub fn shadows(&self, setting: QualitySetting) -> bool {
        self.xr.is_some()
            || self.xr_offered.is_none()
            || QualityPreset::of(
                resolve_session(
                    setting,
                    self.xr_level,
                    self.api,
                    &self.device,
                    self.xr_offered,
                )
                .0,
            )
            .sun_shadows
    }
}

/// The chosen setting and the level it resolved to.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct QualityChoice {
    pub setting: QualitySetting,
    pub level: QualityLevel,
    pub reason: &'static str,
}

impl Default for QualityChoice {
    fn default() -> Self {
        Self {
            setting: QualitySetting::Auto,
            level: QualityLevel::High,
            reason: "auto: desktop",
        }
    }
}

pub struct QualityPlugin;

/// Session-only caps for measuring each shadow cost independently on a
/// desktop. Keep the preset's other settings, including the near split.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Resource, Debug, Default)]
pub(crate) struct ShadowLimits {
    cascades: Option<usize>,
    distance: Option<f32>,
    size: Option<usize>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ShadowLimits {
    pub(crate) fn apply(&self, preset: &mut QualityPreset) {
        if !matches!(
            preset.level,
            QualityLevel::High | QualityLevel::Medium | QualityLevel::Low
        ) {
            return;
        }
        if let Some(n) = self.cascades {
            preset.shadow_cascades = preset.shadow_cascades.min(n);
        }
        if let Some(m) = self.distance {
            preset.shadow_distance_m = preset.shadow_distance_m.min(m);
        }
        if let Some(px) = self.size {
            preset.shadow_map_px = preset.shadow_map_px.min(px);
        }
    }

    fn command() -> ConsoleCommand {
        ConsoleCommand::new(
            Permission::User,
            Command::new("shadow.limit")
                .about("Measure shadow costs on desktop. Set caps within the quality preset. Each call replaces the previous caps. Without arguments, restore the preset.")
                .arg(Arg::new("cascades").long("cascades").value_parser(clap::value_parser!(u32).range(1..=4)))
                .arg(Arg::new("distance").long("distance").value_name("METRES").value_parser(clap::value_parser!(u32).range(40..=250)))
                .arg(Arg::new("size").long("size").value_name("TEXELS").value_parser(["1024", "2048", "4096"])),
            |world, m| {
                if world.contains_resource::<ocw_render::vr::VrConfig>() || world.resource::<QualityContext>().api != GpuApi::Native {
                    return Err("shadow.limit is for desktop rides".into());
                }
                let limits = Self {
                    cascades: m.get_one::<u32>("cascades").map(|&n| n as usize),
                    distance: m.get_one::<u32>("distance").map(|&m| m as f32),
                    size: m.get_one::<String>("size").and_then(|px| px.parse().ok()),
                };
                world.insert_resource(limits);
                let setting = world.resource::<QualityChoice>().setting;
                set_quality(world, setting);
                Ok(describe(world))
            },
        )
    }
}

impl Plugin for QualityPlugin {
    fn build(&self, app: &mut App) {
        #[cfg(not(target_arch = "wasm32"))]
        app.console_command(ShadowLimits::command());
        app.init_resource::<QualityContext>()
            .init_resource::<QualityChoice>()
            .init_resource::<RenderQuality>()
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new("quality")
                    .about("Graphics quality: auto (by GPU and device; in VR quest1 on a Quest 1, headset on other standalone headsets – there also in place of low, medium or high), low, medium, high, quest1, vr or headset; without an argument: what runs (spec §14 Phase 10 B7, Phase 14 14I W3, 14I The headset level)")
                    .arg(Arg::new("level").value_parser(QualitySetting::CHOICES.to_vec())),
                |world, m| {
                    if let Some(word) = m.get_one::<String>("level") {
                        let setting = QualitySetting::parse(word).ok_or("unknown level")?;
                        set_quality(world, setting);
                    }
                    Ok(describe(world))
                },
            ))
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new("gpu")
                    .about("The GPU API (WebGPU, WebGL2 or the desktop's), the adapter and the quality preset"),
                |world, _| Ok(gpu_text(world)),
            ))
            // The settings' start commands run only for values that are not
            // the default: `auto` is resolved here.
            .add_systems(PostStartup, apply_setting_at_start);
        // The render distance (10G) goes with the preset in both apps.
        if !app.is_plugin_added::<crate::view_distance::ViewDistancePlugin>() {
            app.add_plugins(crate::view_distance::ViewDistancePlugin);
        }
    }
}

/// Resolves `display.quality` once the app has set its [`QualityContext`].
fn apply_setting_at_start(world: &mut World) {
    let setting = world
        .get_resource::<crate::settings::UserSettings>()
        .and_then(|s| QualitySetting::parse(&s.value("display.quality").to_string()))
        .unwrap_or_default();
    set_quality(world, setting);
    // The log says what runs, the shadows as drawn (a phone's page log;
    // spec 14 Phase 10, 10G).
    info!("{}", describe(world));
}

/// Applies a setting: resolves it and hands the preset to the renderer.
pub fn set_quality(world: &mut World, setting: QualitySetting) {
    let ctx = world
        .get_resource::<QualityContext>()
        .cloned()
        .unwrap_or_default();
    let (level, reason) = resolve_session(setting, ctx.xr_level, ctx.api, &ctx.device, ctx.xr);
    world.insert_resource(QualityChoice {
        setting,
        level,
        reason,
    });
    // With the render distance that runs (spec §14 Phase 10, 10G; at the
    // preset's own distance its numbers unchanged).
    let preset = crate::view_distance::adjusted(world, QualityPreset::of(level));
    if world.get_resource::<RenderQuality>().map(|q| q.0) != Some(preset) {
        world.insert_resource(RenderQuality(preset));
    }
}

/// "quality: low (auto: WebGL 2) – shadows …".
pub fn describe(world: &World) -> String {
    let c = world
        .get_resource::<QualityChoice>()
        .copied()
        .unwrap_or_default();
    let preset = world
        .get_resource::<RenderQuality>()
        .map(|q| q.0)
        .unwrap_or_default();
    // `chosen`, or why the level is not the chosen one (`auto`, the
    // headset level in place of a flat screen's, `xrquality=`).
    let why = c.reason.to_string();
    format!(
        "quality: {} ({why}) – {}",
        c.level,
        preset.summary_drawn(shadows_drawn(world, &preset))
    )
}

/// The sun's shadows as drawn: the map's size (the preset's within the
/// app's cap, `ShadowMapCap`), or off and why (`RenderSwitches`; spec 14
/// Phase 10, 10G).
pub fn shadows_drawn(world: &World, preset: &QualityPreset) -> Result<usize, &'static str> {
    let s = world
        .get_resource::<ocw_render::switches::RenderSwitches>()
        .copied()
        .unwrap_or_default();
    if s.no_shadow {
        return Err(s.shadows_off_why.long());
    }
    if !preset.sun_shadows {
        return Err("the headset level draws none");
    }
    let cap = world
        .get_resource::<ocw_render::quality::ShadowMapCap>()
        .copied()
        .unwrap_or_default();
    Ok(cap.limit(preset.shadow_map_px))
}

/// The memory of the card that draws (spec 11.4.2 *The card's memory*):
/// set by the desktop's reading; missing in a browser and without a renderer.
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct GraphicsCard(pub ocw_client::graphics_memory::GraphicsMemory);

/// Its line with a newline before it; empty without a [`GraphicsCard`].
pub fn graphics_memory_line(world: &World) -> String {
    world
        .get_resource::<GraphicsCard>()
        .map(|c| format!("\n{}", c.0.line()))
        .unwrap_or_default()
}

/// The console's `gpu`: "gpu: WebGL2 – adapter …; quality: …".
pub fn gpu_text(world: &World) -> String {
    let api = world
        .get_resource::<QualityContext>()
        .map(|c| c.api)
        .unwrap_or_default();
    let adapter = world
        .get_resource::<bevy::render::renderer::RenderAdapterInfo>()
        .map(|a| {
            let mut s = format!("{} ({:?}", a.name, a.backend);
            if !a.driver.is_empty() {
                s.push_str(&format!(", {}", a.driver));
            }
            s.push(')');
            s
        })
        .unwrap_or_else(|| "no adapter (headless)".into());
    let what = match api {
        GpuApi::Native => "native".to_string(),
        other => format!("{} (browser build)", other.name()),
    };
    format!(
        "gpu: {what} – adapter {adapter}{}\n{}",
        graphics_memory_line(world),
        describe(world)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};

    fn app(ctx: QualityContext) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin, QualityPlugin))
            .insert_resource(ctx);
        app
    }

    fn run(app: &mut App, line: &str) -> String {
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue(line.to_string());
        app.update();
        app.world().resource::<ConsoleState>().log().join("\n")
    }

    /// `quality` resolves `auto` by the app's context and hands the preset
    /// to the renderer; a level by name wins; `gpu` says the API.
    #[test]
    fn the_console_sets_the_preset() {
        let mut web = app(QualityContext {
            api: GpuApi::WebGl2,
            device: DeviceInfo::default(),
            xr: None,
            xr_level: None,
            xr_offered: None,
        });
        let out = run(&mut web, "quality auto");
        assert!(out.contains("quality: low (auto: WebGL 2)"), "{out}");
        assert_eq!(
            web.world().resource::<RenderQuality>().0,
            QualityPreset::of(QualityLevel::Low)
        );
        let out = run(&mut web, "quality high");
        assert!(out.contains("quality: high (chosen)"), "{out}");
        assert_eq!(
            web.world().resource::<RenderQuality>().0.level,
            QualityLevel::High
        );
        let out = run(&mut web, "gpu");
        assert!(out.contains("gpu: WebGL2 (browser build)"), "{out}");
        assert!(run(&mut web, "quality ultra").contains("error"));

        // The desktop: auto is High, the look it always had.
        let mut desktop = app(QualityContext::default());
        let out = run(&mut desktop, "quality auto");
        assert!(out.contains("quality: high (auto: desktop)"), "{out}");
        assert_eq!(
            desktop.world().resource::<RenderQuality>().0,
            QualityPreset::default()
        );
        assert!(run(&mut desktop, "gpu").contains("gpu: native"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn shadow_experiments_change_one_setting_at_a_time_and_respect_the_preset() {
        let mut desktop = app(QualityContext::default());
        run(&mut desktop, "quality high");
        let current = |app: &App| app.world().resource::<RenderQuality>().0;
        let high = current(&desktop);
        run(&mut desktop, "shadow.limit --cascades 3");
        desktop.update();
        assert_eq!(
            current(&desktop),
            QualityPreset {
                shadow_cascades: 3,
                ..high
            }
        );
        run(&mut desktop, "shadow.limit --distance 180");
        assert_eq!(
            current(&desktop),
            QualityPreset {
                shadow_distance_m: 180.0,
                ..high
            }
        );
        run(&mut desktop, "shadow.limit --size 2048");
        assert_eq!(
            current(&desktop),
            QualityPreset {
                shadow_map_px: 2048,
                ..high
            }
        );
        run(&mut desktop, "shadow.limit --cascades 0");
        assert_eq!(current(&desktop).shadow_map_px, 2048);
        run(&mut desktop, "shadow.limit");
        assert_eq!(current(&desktop), high);
        run(&mut desktop, "quality low");
        let low = current(&desktop);
        run(
            &mut desktop,
            "shadow.limit --size 4096 --distance 250 --cascades 4",
        );
        assert_eq!(current(&desktop), low);
    }

    /// The quality line names the shadows as drawn (spec 14 Phase 10,
    /// 10G): the map within a phone's cap, or off with the reason.
    #[test]
    fn the_quality_line_shows_the_shadows_as_drawn() {
        use ocw_render::quality::ShadowMapCap;
        use ocw_render::switches::{RenderSwitches, ShadowsOffWhy};
        let mut web = app(QualityContext {
            api: GpuApi::WebGl2,
            device: DeviceInfo::default(),
            xr: None,
            xr_level: None,
            xr_offered: None,
        });
        let out = run(&mut web, "quality low");
        assert!(out.contains("shadows 2048² × 1 over 70 m"), "{out}");
        // A phone's memory cap: the map drawn is 1024², and the line says so.
        web.world_mut().insert_resource(ShadowMapCap(Some(1024)));
        let out = run(&mut web, "quality");
        assert!(out.contains("shadows 1024² × 1 over 70 m"), "{out}");
        // Off on iOS WebKit with WebGL 2, with the reason.
        web.world_mut().insert_resource(RenderSwitches {
            no_shadow: true,
            shadows_off_why: ShadowsOffWhy::IosWebKit,
            ..Default::default()
        });
        let out = run(&mut web, "quality");
        assert!(
            out.contains("shadows off (iOS WebKit with WebGL 2: the shadow pass closed the page on an iPhone (iOS 18.7))"),
            "{out}"
        );
        let last = out.lines().last().unwrap_or_default();
        assert!(
            last.contains("shadows off") && !last.contains("1024²"),
            "{out}"
        );
    }

    /// The headset level (spec 14I *The headset level*): in a session on a
    /// standalone headset it runs for `auto` and in place of the start
    /// page's `quality=low`, without shadow maps; the flat view before and
    /// after keeps Low; `xrquality=low` keeps Low in the headset too.
    #[test]
    fn a_standalone_headset_rides_the_headset_level() {
        let quest3 = |xr, xr_level| QualityContext {
            api: GpuApi::WebGl2,
            device: DeviceInfo::default(),
            xr,
            xr_level,
            xr_offered: None,
        };
        let mut web = app(quest3(None, None));
        let out = run(&mut web, "quality low");
        assert!(out.contains("quality: low (chosen)"), "{out}");
        web.world_mut()
            .insert_resource(quest3(Some(XrHeadset::Standalone), None));
        let out = run(&mut web, "quality low");
        assert!(
            out.contains("quality: headset (standalone headset in VR"),
            "{out}"
        );
        assert!(
            out.contains("shadows off (the headset level draws none)"),
            "{out}"
        );
        assert_eq!(
            web.world().resource::<RenderQuality>().0.level,
            QualityLevel::Headset
        );
        let out = run(&mut web, "quality auto");
        assert!(
            out.contains("quality: headset (auto: standalone headset in VR)"),
            "{out}"
        );
        web.world_mut()
            .insert_resource(quest3(Some(XrHeadset::Standalone), Some(QualityLevel::Low)));
        let out = run(&mut web, "quality auto");
        assert!(
            out.contains("quality: low (chosen for VR (xrquality=))"),
            "{out}"
        );
        web.world_mut()
            .insert_resource(quest3(None, Some(QualityLevel::Low)));
        let out = run(&mut web, "quality auto");
        assert!(out.contains("quality: low (auto: WebGL 2)"), "{out}");
    }

    /// The Quest 3's flat page before Enter VR (page log of 2026-12-26):
    /// Low as chosen, but no shadow maps – the level in VR draws none; with
    /// them where VR draws them (`xrquality=low`), on a PC headset's page
    /// and on any other screen.
    #[test]
    fn the_flat_page_of_a_standalone_headset_draws_no_shadow_maps() {
        let page = |xr_offered, xr_level| QualityContext {
            api: GpuApi::WebGl2,
            xr_level,
            xr_offered,
            ..default()
        };
        let mut web = app(page(Some(XrHeadset::Standalone), None));
        let out = run(&mut web, "quality low");
        assert!(out.contains("quality: low (chosen)"), "{out}");
        assert!(out.contains("shadows off"), "{out}");
        let mut low = QualityPreset::of(QualityLevel::Low);
        low.sun_shadows = false;
        assert_eq!(web.world().resource::<RenderQuality>().0, low);
        for ctx in [
            page(Some(XrHeadset::Standalone), Some(QualityLevel::Low)),
            page(Some(XrHeadset::Other), None),
            page(None, None),
        ] {
            web.insert_resource(ctx);
            run(&mut web, "quality low");
            assert!(web.world().resource::<RenderQuality>().0.sun_shadows);
        }
    }
}
