//! The Echo rider's label (spec 7 *Echo bot*, the voice echo test): a
//! floating tag over the own Echo rider – a speaker with sound waves and
//! its name, "Echo (voice test)", on the Echo cyan – so it cannot be taken
//! for a player or a bot. Its kit is fixed ([`ocw_core::RiderLook::echo`]);
//! the same speaker marks it in the rider list ([`EchoIcon`]), and the map
//! draws its dot in the Echo cyan. Only its owner has it in the view.

use bevy::prelude::*;

use crate::RideView;
use crate::camera::FollowCamera;
use crate::riders::Avatar;

/// The speaker icon's size (px, square).
pub const ICON_PX: u32 = 48;
/// The tag shows while the Echo rider is this near the camera (m).
pub const TAG_RANGE_M: f32 = 120.0;
/// The tag floats this high over the rider's avatar (m): above the helmet.
pub const TAG_HEIGHT_M: f32 = 2.05;

/// The speaker icon as an image, for the label and the rider list.
#[derive(Resource, Clone)]
pub struct EchoIcon(pub Handle<Image>);

/// The label's root node.
#[derive(Component)]
pub struct EchoTag;

/// The label's text.
#[derive(Component)]
struct EchoTagText;

pub struct EchoTagPlugin;

impl Plugin for EchoTagPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, make_icon)
            .add_systems(PostUpdate, place_tag.after(TransformSystems::Propagate));
    }
}

/// The Echo cyan as sRGB bytes.
pub fn echo_rgb() -> [u8; 3] {
    let c = ocw_core::ECHO_CYAN.0;
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Whether the icon's point (x, y in 0 … 1, y down) is ink: a speaker
/// (box and cone) on the left, three sound waves going out to the right.
fn ink(x: f32, y: f32) -> bool {
    let dy = (y - 0.5).abs();
    // The box.
    if (0.10..=0.28).contains(&x) && dy <= 0.12 {
        return true;
    }
    // The cone: from the box's height at 0.28 to wide at 0.50.
    if (0.28..=0.50).contains(&x) {
        let half = 0.12 + (x - 0.28) / 0.22 * 0.24;
        if dy <= half {
            return true;
        }
    }
    // The waves: arcs round the cone's mouth, ±50°.
    let (cx, cy) = (0.48, 0.5);
    let (vx, vy) = (x - cx, y - cy);
    let r = vx.hypot(vy);
    if vx > 0.0 && vy.abs() <= vx * 1.19 {
        for radius in [0.18, 0.30, 0.42] {
            if (r - radius).abs() <= 0.035 {
                return true;
            }
        }
    }
    false
}

/// The speaker icon (`px` × `px` RGBA rows, sRGB): `rgb` ink on clear,
/// anti-aliased by 4 × 4 samples per pixel.
pub fn speaker_icon(px: u32, rgb: [u8; 3]) -> Vec<[u8; 4]> {
    let n = px as usize;
    let mut out = Vec::with_capacity(n * n);
    for j in 0..n {
        for i in 0..n {
            let mut hits = 0u32;
            for sj in 0..4 {
                for si in 0..4 {
                    let x = (i as f32 + (si as f32 + 0.5) / 4.0) / px as f32;
                    let y = (j as f32 + (sj as f32 + 0.5) / 4.0) / px as f32;
                    hits += u32::from(ink(x, y));
                }
            }
            let a = (hits * 255 / 16) as u8;
            out.push([rgb[0], rgb[1], rgb[2], a]);
        }
    }
    out
}

fn make_icon(mut commands: Commands, images: Option<ResMut<Assets<Image>>>) {
    use bevy::asset::RenderAssetUsages;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    let Some(mut images) = images else {
        return;
    };
    let handle = images.add(Image::new(
        Extent3d {
            width: ICON_PX,
            height: ICON_PX,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        speaker_icon(ICON_PX, echo_rgb())
            .into_iter()
            .flatten()
            .collect(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    ));
    commands.insert_resource(EchoIcon(handle));
}

/// The label's text for the Echo rider's name.
pub fn tag_text(name: &str) -> String {
    if name.is_empty() {
        "Echo (voice test)".to_owned()
    } else {
        name.to_owned()
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn place_tag(
    mut commands: Commands,
    view: Option<Res<RideView>>,
    icon: Option<Res<EchoIcon>>,
    avatars: Query<(&Avatar, &GlobalTransform)>,
    cameras: Query<(&Camera, &GlobalTransform), With<FollowCamera>>,
    mut tags: Query<(&mut Node, &mut Visibility), With<EchoTag>>,
    mut texts: Query<&mut Text, With<EchoTagText>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    (safe, ui_scale): (
        Option<Res<crate::safe_area::SafeArea>>,
        Option<Res<UiScale>>,
    ),
) {
    let echo = view
        .as_deref()
        .and_then(|v| v.echo.and_then(|e| v.riders.iter().find(|r| r.id == e)));
    if tags.is_empty() {
        let Some(icon) = icon.as_deref() else {
            return;
        };
        if echo.is_none() {
            return;
        }
        let rgb = echo_rgb();
        let cyan = Color::srgb_u8(rgb[0], rgb[1], rgb[2]);
        commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    padding: UiRect::axes(px(6), px(3)),
                    border: UiRect::all(px(2)),
                    border_radius: BorderRadius::all(px(6)),
                    align_items: AlignItems::Center,
                    column_gap: px(5),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.04, 0.06, 0.08, 0.78)),
                BorderColor::all(cyan),
                Visibility::Hidden,
                EchoTag,
                crate::ride_line::PinnedInWorld,
            ))
            .with_children(|t| {
                t.spawn((
                    Node {
                        width: px(22),
                        height: px(22),
                        ..default()
                    },
                    ImageNode::new(icon.0.clone()),
                ));
                t.spawn((
                    Text::new(tag_text(echo.map_or("", |r| r.name.as_str()))),
                    TextFont {
                        font_size: 15.0.into(),
                        ..default()
                    },
                    TextColor(cyan),
                    EchoTagText,
                ));
            });
        return;
    }
    let Ok((mut node, mut vis)) = tags.single_mut() else {
        return;
    };
    let Some(r) = echo else {
        if *vis != Visibility::Hidden {
            *vis = Visibility::Hidden;
        }
        return;
    };
    if let Ok(mut t) = texts.single_mut() {
        let want = tag_text(&r.name);
        if t.0 != want {
            t.0 = want;
        }
    }
    let off = crate::safe_area::ui_offset(windows.single().ok(), safe.as_deref());
    // UI px: `UiScale` scales `Val::Px` (0.75 on a phone).
    let k = ui_scale.map_or(1.0, |s| s.0).max(0.1);
    let head = avatars
        .iter()
        .find(|(a, _)| a.id == r.id)
        .map(|(_, g)| g.translation() + Vec3::Y * TAG_HEIGHT_M);
    let shown = head.zip(cameras.iter().next()).and_then(|(head, (c, g))| {
        let ahead = g.forward().dot(head - g.translation()) > 0.0;
        (ahead && g.translation().distance(head) < TAG_RANGE_M)
            .then(|| c.world_to_viewport(g, head).ok())
            .flatten()
    });
    match shown {
        Some(p) => {
            node.left = px((p.x - off.x) / k - 70.0);
            node.top = px((p.y - off.y) / k - 30.0);
            if *vis != Visibility::Visible {
                *vis = Visibility::Visible;
            }
        }
        None => {
            if *vis != Visibility::Hidden {
                *vis = Visibility::Hidden;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The icon: a speaker on the left, waves on the right, clear corners
    /// and a clear gap between the cone and the first wave.
    #[test]
    fn the_speaker_icon_has_a_speaker_and_waves() {
        let img = speaker_icon(ICON_PX, echo_rgb());
        let n = ICON_PX as usize;
        assert_eq!(img.len(), n * n);
        let a = |x: f32, y: f32| img[(y * n as f32) as usize * n + (x * n as f32) as usize][3];
        assert_eq!(a(0.2, 0.5), 255, "the box");
        assert_eq!(a(0.45, 0.3), 255, "the cone");
        assert_eq!(a(0.48 + 0.30, 0.5), 255, "the middle wave");
        assert_eq!(a(0.48 + 0.42, 0.5), 255, "the outer wave");
        assert_eq!(a(0.48 + 0.24, 0.5), 0, "between the waves");
        for (x, y) in [(0.02, 0.02), (0.97, 0.02), (0.02, 0.97), (0.97, 0.97)] {
            assert_eq!(a(x, y), 0, "a clear corner at {x}, {y}");
        }
        assert!(img.iter().all(|p| p[..3] == echo_rgb()));
        // Upright: the top and bottom halves mirror each other.
        for j in 0..n / 2 {
            for i in 0..n {
                assert_eq!(img[j * n + i][3], img[(n - 1 - j) * n + i][3]);
            }
        }
    }

    #[test]
    fn the_tag_names_the_echo_rider() {
        assert_eq!(tag_text("Echo (voice test)"), "Echo (voice test)");
        assert_eq!(tag_text(""), "Echo (voice test)");
        assert!(crate::font::covers(&tag_text("")));
    }

    /// The label appears over the own Echo rider only (headless: no
    /// camera, so it stays hidden but exists while there is one).
    #[test]
    fn the_tag_exists_only_with_an_echo_rider() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .add_plugins(EchoTagPlugin);
        app.insert_resource(RideView::new(ocw_world::Route::test_loop()));
        app.update();
        app.update();
        let tags = |app: &mut App| {
            app.world_mut()
                .query_filtered::<(), With<EchoTag>>()
                .iter(app.world())
                .count()
        };
        assert_eq!(tags(&mut app), 0, "no Echo rider, no tag");
        assert!(app.world().get_resource::<EchoIcon>().is_some());
        let mut v = app.world_mut().resource_mut::<RideView>();
        v.riders.push(crate::RiderView {
            id: ocw_core::RiderId(9),
            name: "Echo (voice test)".into(),
            state: Default::default(),
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: false,
            bike: Default::default(),
            look: Some(ocw_core::RiderLook::echo()),
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        v.echo = Some(ocw_core::RiderId(9));
        app.update();
        app.update();
        assert_eq!(tags(&mut app), 1);
        let text = app
            .world_mut()
            .query_filtered::<&Text, With<EchoTagText>>()
            .single(app.world())
            .unwrap()
            .0
            .clone();
        assert_eq!(text, "Echo (voice test)");
    }
}
