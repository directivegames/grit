//! The skin on screen: what a skin adds to its colour theme. A skin's colour
//! theme is registered under the skin's name, so picking that theme in the
//! theme list turns the skin on, and every other theme turns it off.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::bail;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::theme::ThemeRegistry;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use grit_core::skin::{self as core, Fit, Label, Margins, Skin, Slot};

use crate::zoom::upx;

/// A skin that comes with grit: its `skin.json` and its pictures, by the
/// names `skin.json` uses.
struct Builtin {
    json: &'static str,
    files: &'static [(&'static str, &'static [u8])],
}

/// The skins that come with grit.
const BUILTIN: &[Builtin] = &[Builtin {
    json: include_str!("../resources/skins/glitter/skin.json"),
    files: &[
        (
            "background.jpg",
            include_bytes!("../resources/skins/glitter/background.jpg"),
        ),
        (
            "flames.png",
            include_bytes!("../resources/skins/glitter/flames.png"),
        ),
        (
            "skull.png",
            include_bytes!("../resources/skins/glitter/skull.png"),
        ),
        (
            "heart.png",
            include_bytes!("../resources/skins/glitter/heart.png"),
        ),
        (
            "heart-purple.png",
            include_bytes!("../resources/skins/glitter/heart-purple.png"),
        ),
        (
            "star-outline.png",
            include_bytes!("../resources/skins/glitter/star-outline.png"),
        ),
        (
            "star-pink.png",
            include_bytes!("../resources/skins/glitter/star-pink.png"),
        ),
        (
            "star-green.png",
            include_bytes!("../resources/skins/glitter/star-green.png"),
        ),
        (
            "burst-white.png",
            include_bytes!("../resources/skins/glitter/burst-white.png"),
        ),
        (
            "burst-pink.png",
            include_bytes!("../resources/skins/glitter/burst-pink.png"),
        ),
        (
            "checker-wide.png",
            include_bytes!("../resources/skins/glitter/checker-wide.png"),
        ),
        (
            "checker-tall.png",
            include_bytes!("../resources/skins/glitter/checker-tall.png"),
        ),
        (
            "sparkle.png",
            include_bytes!("../resources/skins/glitter/sparkle.png"),
        ),
    ],
}];

/// The panels a skin frames.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Sidebar,
    Header,
    Refs,
    Commits,
    Details,
    Changes,
    Terminal,
    StatusBar,
}

impl Part {
    fn key(self) -> &'static str {
        match self {
            Part::Sidebar => "sidebar",
            Part::Header => "header",
            Part::Refs => "refs",
            Part::Commits => "commits",
            Part::Details => "details",
            Part::Changes => "changes",
            Part::Terminal => "terminal",
            Part::StatusBar => "status_bar",
        }
    }
}

struct Look {
    background: Option<Back>,
    heading_font: Option<SharedString>,
    frames: HashMap<String, core::Frame>,
    margins: Margins,
    stickers: Vec<Placed>,
    texts: Vec<Label>,
}

/// A sticker's picture, ready to draw.
struct Placed {
    image: Arc<Image>,
    slot: Slot,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    above: bool,
}

struct Back {
    color: Option<Hsla>,
    gradient: Option<core::Gradient>,
    image: Option<(Arc<Image>, Fit)>,
}

/// Every skin's look, by the name of its colour theme.
#[derive(Default)]
struct Skins(HashMap<SharedString, Rc<Look>>);

impl Global for Skins {}

/// Loads grit's own skins and the ones in the `skins` folder next to the
/// repo list. Returns messages for skins that did not load or have problems.
pub fn load(library_file: &Path, cx: &mut App) -> Vec<String> {
    let (mut skins, mut messages) = core::load_all(&core::skins_dir(library_file));
    for builtin in BUILTIN {
        let parsed = Skin::parse(builtin.json, |name| {
            match builtin.files.iter().find(|(file, _)| *file == name) {
                Some((_, bytes)) => Ok(bytes.to_vec()),
                None => bail!("no file {name}"),
            }
        });
        match parsed {
            // A skin of the user's with the same name wins.
            Ok(skin) if !skins.iter().any(|s| s.name == skin.name) => skins.push(skin),
            Ok(_) => {}
            Err(err) => messages.push(format!("grit's own skin: {err:#}")),
        }
    }
    let mut looks = Skins::default();
    for mut skin in skins {
        messages.extend(
            skin.warnings
                .iter()
                .map(|w| format!("Skin {}: {w}", skin.name)),
        );
        let fonts: Vec<Cow<'static, [u8]>> = std::mem::take(&mut skin.fonts)
            .into_iter()
            .map(Cow::Owned)
            .collect();
        if !fonts.is_empty()
            && let Err(err) = cx.text_system().add_fonts(fonts)
        {
            messages.push(format!(
                "Skin {}: cannot load its fonts: {err:#}",
                skin.name
            ));
        }
        if let Err(err) = ThemeRegistry::global_mut(cx).load_themes_from_str(&skin.theme_set()) {
            messages.push(format!("Skin {}: bad theme: {err:#}", skin.name));
            continue;
        }
        let background = skin.background.map(|bg| Back {
            color: bg.color.map(hsla_of),
            gradient: bg.gradient,
            image: bg.image.map(|picture| {
                let format = image_format(picture.png);
                (
                    Arc::new(Image::from_bytes(format, picture.bytes)),
                    picture.fit,
                )
            }),
        });
        let stickers = skin
            .stickers
            .into_iter()
            .map(|st| Placed {
                image: Arc::new(Image::from_bytes(
                    image_format(st.image.png),
                    st.image.bytes,
                )),
                slot: st.slot,
                x: st.x,
                y: st.y,
                width: st.width,
                height: st.height,
                above: st.above,
            })
            .collect();
        let look = Look {
            background,
            heading_font: skin.heading_font.map(Into::into),
            frames: skin.frames.into_iter().collect(),
            margins: skin.margins,
            stickers,
            texts: skin.texts,
        };
        looks.0.insert(skin.name.into(), Rc::new(look));
    }
    cx.set_global(looks);
    messages
}

/// Whether the theme `name` belongs to a skin.
pub fn is_skin(name: &str, cx: &App) -> bool {
    cx.try_global::<Skins>()
        .is_some_and(|skins| skins.0.contains_key(name))
}

fn active(cx: &App) -> Option<Rc<Look>> {
    let skins = cx.try_global::<Skins>()?;
    skins.0.get(cx.theme().theme_name()).cloned()
}

/// The skin's picture and colours behind everything, to put first in the
/// window. `None` without a skin.
pub fn background(cx: &App) -> Option<AnyElement> {
    let look = active(cx)?;
    let back = look.background.as_ref()?;
    let layer = div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .when_some(back.color, |el, color| el.bg(color))
        .when_some(back.image.clone(), |el, (image, fit)| {
            let fit = match fit {
                Fit::Cover => ObjectFit::Cover,
                Fit::Contain => ObjectFit::Contain,
                Fit::Fill => ObjectFit::Fill,
            };
            el.child(img(image).size_full().object_fit(fit))
        })
        .when_some(back.gradient, |el, g| {
            el.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(gradient(g)),
            )
        });
    Some(layer.into_any_element())
}

/// `content` in the skin's frame for `part`, filling the space it is given.
/// Without a skin, `content` as it is.
pub fn frame(part: Part, content: impl IntoElement, cx: &App) -> AnyElement {
    let Some(look) = active(cx) else {
        return content.into_any_element();
    };
    let frame = look.frames.get(part.key()).copied().unwrap_or_default();
    div()
        .size_full()
        .p(upx(frame.gap))
        .child(
            style(&frame, div().size_full().relative().overflow_hidden())
                .children(strip(&frame))
                .child(content),
        )
        .into_any_element()
}

/// Like [`frame`], for a bar as wide as its parent and as tall as its content.
pub fn frame_bar(part: Part, content: impl IntoElement, cx: &App) -> AnyElement {
    let Some(look) = active(cx) else {
        return content.into_any_element();
    };
    let frame = look.frames.get(part.key()).copied().unwrap_or_default();
    div()
        .flex_none()
        .w_full()
        .p(upx(frame.gap))
        .child(
            style(&frame, div().w_full().relative())
                .children(strip(&frame))
                .child(content),
        )
        .into_any_element()
}

/// The band along the top of a frame, behind the panel's own header.
fn strip(frame: &core::Frame) -> Option<Div> {
    let g = frame.strip.filter(|_| frame.strip_height > 0.)?;
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(upx(frame.strip_height))
            .bg(gradient(g)),
    )
}

/// Space the skin keeps free around the panels, if any.
pub fn margins(cx: &App) -> Option<Edges<Pixels>> {
    let m = active(cx)?.margins;
    Some(Edges {
        top: upx(m.top),
        right: upx(m.right),
        bottom: upx(m.bottom),
        left: upx(m.left),
    })
}

/// The skin's stickers under the panels (`above` false), or its stickers and
/// texts over them (`above` true). Texts get their values from `value`, such
/// as the open repo's branch. Nothing here takes clicks.
pub fn decorations(
    above: bool,
    value: impl Fn(&str) -> Option<String>,
    cx: &App,
) -> Option<AnyElement> {
    let look = active(cx)?;
    let mut items: Vec<AnyElement> = look
        .stickers
        .iter()
        .filter(|st| st.above == above)
        .map(|st| {
            let picture = img(st.image.clone())
                .w(upx(st.width))
                .h(upx(st.height))
                .object_fit(ObjectFit::Contain);
            place(st.slot, st.x, st.y, picture.into_any_element())
        })
        .collect();
    if above {
        items.extend(look.texts.iter().filter_map(|label| {
            let text = label.fill(&value)?;
            Some(place(label.slot, label.x, label.y, text_box(label, text)))
        }));
    }
    if items.is_empty() {
        return None;
    }
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .children(items)
            .into_any_element(),
    )
}

/// `item` at `slot`, moved in by `x` and `y`.
fn place(slot: Slot, x: f32, y: f32, item: AnyElement) -> AnyElement {
    let (h, v) = match slot {
        Slot::TopLeft => (0, 0),
        Slot::Top => (1, 0),
        Slot::TopRight => (2, 0),
        Slot::Left => (0, 1),
        Slot::Center => (1, 1),
        Slot::Right => (2, 1),
        Slot::BottomLeft => (0, 2),
        Slot::Bottom => (1, 2),
        Slot::BottomRight => (2, 2),
    };
    let holder = div().flex_none().map(|el| match h {
        2 => el.mr(upx(x)),
        _ => el.ml(upx(x)),
    });
    let holder = match v {
        2 => holder.mb(upx(y)),
        _ => holder.mt(upx(y)),
    };
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .map(|el| match h {
            0 => el.justify_start(),
            1 => el.justify_center(),
            _ => el.justify_end(),
        })
        .map(|el| match v {
            0 => el.items_start(),
            1 => el.items_center(),
            _ => el.items_end(),
        })
        .child(holder.child(item))
        .into_any_element()
}

fn text_box(label: &Label, text: String) -> AnyElement {
    let mut el = div()
        .whitespace_nowrap()
        .text_size(upx(label.size))
        .line_height(upx(label.size * 1.25))
        .p(upx(label.padding))
        .when_some(label.font.clone(), |el, font| el.font_family(font))
        .when(label.bold, |el| el.font_weight(FontWeight::BOLD))
        .when_some(label.color, |el, c| el.text_color(hsla_of(c)));
    let frame = core::Frame {
        background: label.background,
        gradient: label.gradient,
        border: label.border,
        border_width: if label.border.is_some() { 2. } else { 0. },
        radius: label.radius,
        glow: label.glow,
        glow_size: if label.glow.is_some() { 12. } else { 0. },
        ..Default::default()
    };
    el = style(&frame, el);
    el.child(text).into_any_element()
}

fn image_format(png: bool) -> ImageFormat {
    if png {
        ImageFormat::Png
    } else {
        ImageFormat::Jpeg
    }
}

/// The skin's font for headings, if it names one.
pub fn heading_font(cx: &App) -> Option<SharedString> {
    active(cx)?.heading_font.clone()
}

fn style(frame: &core::Frame, mut el: Div) -> Div {
    if let Some(g) = frame.gradient {
        el = el.bg(gradient(g));
    } else if let Some(color) = frame.background {
        el = el.bg(hsla_of(color));
    }
    if let Some(color) = frame.border.filter(|_| frame.border_width > 0.) {
        let width: AbsoluteLength = upx(frame.border_width).into();
        el.style().border_widths = EdgesRefinement {
            top: Some(width),
            right: Some(width),
            bottom: Some(width),
            left: Some(width),
        };
        el = el.border_color(hsla_of(color));
    }
    if frame.radius > 0. {
        el = el.rounded(upx(frame.radius));
    }
    if let Some(color) = frame.glow.filter(|_| frame.glow_size > 0.) {
        el = el.shadow(vec![BoxShadow {
            color: hsla_of(color),
            offset: point(px(0.), px(0.)),
            blur_radius: upx(frame.glow_size),
            spread_radius: px(0.),
            inset: false,
        }]);
    }
    el
}

fn gradient(g: core::Gradient) -> Background {
    linear_gradient(
        g.angle,
        linear_color_stop(hsla_of(g.from), 0.),
        linear_color_stop(hsla_of(g.to), 1.),
    )
}

fn hsla_of(c: core::Color) -> Hsla {
    Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::BUILTIN;
    use anyhow::bail;
    use grit_core::skin::Skin;

    #[test]
    fn built_in_skins_load_without_problems() {
        for builtin in BUILTIN {
            let skin = Skin::parse(builtin.json, |name| {
                match builtin.files.iter().find(|(file, _)| *file == name) {
                    Some((_, bytes)) => Ok(bytes.to_vec()),
                    None => bail!("no file {name}"),
                }
            })
            .unwrap();
            assert!(
                skin.warnings.is_empty(),
                "{}: {:?}",
                skin.name,
                skin.warnings
            );
        }
    }
}
