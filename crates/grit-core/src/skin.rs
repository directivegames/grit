//! Skins: a colour theme plus a background picture, fonts and frames around
//! the panels, read from a folder with a `skin.json` in it. A skin is only
//! data: it can change how grit looks, not what it does or where things are.
//!
//! See `docs/skins.md` for the file format.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

/// The largest picture or font file a skin may hold.
pub const MAX_FILE: usize = 16 * 1024 * 1024;

/// The panels a skin can frame.
pub const PARTS: &[&str] = &[
    "sidebar",
    "header",
    "refs",
    "commits",
    "details",
    "changes",
    "terminal",
    "status_bar",
];

/// The live values a skin's texts can show, as `{name}`.
pub const VALUES: &[&str] = &["repo", "branch", "commits", "ahead", "behind", "changes"];

/// At most this many stickers and texts each, so a skin cannot slow grit down.
pub const MAX_ITEMS: usize = 64;

/// A skin, checked and with its files read.
#[derive(Debug, Clone, PartialEq)]
pub struct Skin {
    /// The name in the theme list. It is also the name of its colour theme.
    pub name: String,
    /// The colour theme, in GPUI Kit's theme format, with `name` set.
    pub theme: serde_json::Value,
    /// Whether the colour theme is dark.
    pub dark: bool,
    /// Font files to load before the theme names their families.
    pub fonts: Vec<Vec<u8>>,
    /// The font for headings, such as the repo name over the commits.
    pub heading_font: Option<String>,
    pub background: Option<Background>,
    /// Frames by part name, with `default` already merged in.
    pub frames: BTreeMap<String, Frame>,
    /// Space kept free around the panels for stickers and texts.
    pub margins: Margins,
    pub stickers: Vec<Sticker>,
    pub texts: Vec<Label>,
    /// Problems that do not stop the skin from loading, such as text that
    /// is hard to read on a frame.
    pub warnings: Vec<String>,
    /// The folder it was read from; `None` for one made by `Skin::parse`.
    pub folder: Option<PathBuf>,
}

/// What fills the window behind the panels.
#[derive(Debug, Clone, PartialEq)]
pub struct Background {
    pub color: Option<Color>,
    pub gradient: Option<Gradient>,
    pub image: Option<Picture>,
}

/// A picture file's bytes, and whether it is a PNG or a JPEG.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub bytes: Vec<u8>,
    pub png: bool,
    pub fit: Fit,
}

/// How the background picture fills the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// Fills the window, cutting off what does not fit.
    #[default]
    Cover,
    /// Fits inside the window, showing all of it.
    Contain,
    /// Stretches to the window's shape.
    Fill,
}

/// A colour as red, green, blue and opacity, each 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gradient {
    pub from: Color,
    pub to: Color,
    /// Degrees, as in CSS: 180 runs top to bottom.
    pub angle: f32,
}

/// Space around the panels, in pixels at the normal UI size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Margins {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

/// Where in the window a sticker or text is anchored. Its `x` and `y` move
/// it in from that corner or edge; for the middle ones, right and down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Slot {
    #[default]
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

/// A picture drawn over or under the panels. It never takes clicks.
#[derive(Debug, Clone, PartialEq)]
pub struct Sticker {
    pub image: Picture,
    pub slot: Slot,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Drawn over the panels rather than under them.
    pub above: bool,
}

/// A line of text in the window, with live values filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    /// The text, with `{branch}` and the other [`VALUES`] in it.
    pub text: String,
    pub slot: Slot,
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub color: Option<Color>,
    pub font: Option<String>,
    pub bold: bool,
    pub background: Option<Color>,
    pub gradient: Option<Gradient>,
    pub border: Option<Color>,
    pub radius: f32,
    pub padding: f32,
    pub glow: Option<Color>,
    /// Shown only while this value is there and not 0, such as `behind`.
    pub when: Option<String>,
}

impl Label {
    /// The text with its values filled in by `value`, or `None` while it
    /// should not show: a value it needs is missing, or `when` is 0.
    pub fn fill(&self, value: impl Fn(&str) -> Option<String>) -> Option<String> {
        if let Some(when) = &self.when {
            value(when).filter(|v| !v.is_empty() && v != "0")?;
        }
        let mut out = String::new();
        let mut rest = self.text.as_str();
        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);
            let end = rest[start..].find('}')? + start;
            out.push_str(&value(&rest[start + 1..end])?);
            rest = &rest[end + 1..];
        }
        out.push_str(rest);
        Some(out)
    }
}

/// The look of one panel's frame. Sizes are pixels at the normal UI size.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Frame {
    pub background: Option<Color>,
    pub gradient: Option<Gradient>,
    pub border: Option<Color>,
    pub border_width: f32,
    pub radius: f32,
    pub glow: Option<Color>,
    pub glow_size: f32,
    /// Space around the frame, so the background shows between panels.
    pub gap: f32,
    /// A band of colour along the top inside the frame, behind the panel's
    /// own header, and how tall it is.
    pub strip: Option<Gradient>,
    pub strip_height: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkinFile {
    name: String,
    theme: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    fonts: Vec<String>,
    heading_font: Option<String>,
    background: Option<BackgroundFile>,
    #[serde(default)]
    frames: BTreeMap<String, FrameFile>,
    #[serde(default)]
    margins: Margins,
    #[serde(default)]
    stickers: Vec<StickerFile>,
    #[serde(default)]
    texts: Vec<LabelFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StickerFile {
    image: String,
    #[serde(default)]
    slot: Slot,
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
    width: f32,
    height: f32,
    #[serde(default)]
    above: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelFile {
    text: String,
    #[serde(default)]
    slot: Slot,
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
    #[serde(default = "text_size")]
    size: f32,
    color: Option<String>,
    font: Option<String>,
    #[serde(default)]
    bold: bool,
    background: Option<String>,
    gradient: Option<GradientFile>,
    border: Option<String>,
    #[serde(default)]
    radius: f32,
    #[serde(default)]
    padding: f32,
    glow: Option<String>,
    when: Option<String>,
}

fn text_size() -> f32 {
    14.
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackgroundFile {
    color: Option<String>,
    gradient: Option<GradientFile>,
    image: Option<String>,
    #[serde(default)]
    fit: Fit,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct GradientFile {
    from: String,
    to: String,
    #[serde(default = "down")]
    angle: f32,
}

fn down() -> f32 {
    180.
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameFile {
    background: Option<String>,
    gradient: Option<GradientFile>,
    border: Option<String>,
    border_width: Option<f32>,
    radius: Option<f32>,
    glow: Option<String>,
    glow_size: Option<f32>,
    gap: Option<f32>,
    strip: Option<GradientFile>,
    strip_height: Option<f32>,
}

impl Skin {
    /// Reads the skin in `dir`. Its files must be inside `dir`.
    pub fn load(dir: &Path) -> Result<Self> {
        let file = dir.join("skin.json");
        let text =
            fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
        let mut skin = Self::parse(&text, |name| read_inside(dir, name))
            .with_context(|| format!("bad skin {}", file.display()))?;
        skin.folder = Some(dir.to_path_buf());
        Ok(skin)
    }

    /// Reads a skin from the text of its `skin.json`, getting the files it
    /// names from `read`.
    pub fn parse(text: &str, read: impl Fn(&str) -> Result<Vec<u8>>) -> Result<Self> {
        let file: SkinFile = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
        let name = file.name.trim().to_string();
        ensure!(!name.is_empty(), "the skin has no name");

        let mut theme = file.theme;
        let dark = match theme.get("mode").and_then(|m| m.as_str()) {
            Some("dark") => true,
            Some("light") => false,
            _ => bail!("theme.mode must be \"light\" or \"dark\""),
        };
        theme.insert("name".into(), name.clone().into());

        let fonts = file
            .fonts
            .iter()
            .map(|font| {
                let lower = font.to_lowercase();
                ensure!(
                    lower.ends_with(".ttf") || lower.ends_with(".otf"),
                    "font {font} is not a .ttf or .otf file"
                );
                file_bytes(&read, font)
            })
            .collect::<Result<Vec<_>>>()?;

        let background = file
            .background
            .map(|bg| -> Result<Background> {
                let image = bg
                    .image
                    .map(|image| picture(&read, &image, bg.fit))
                    .transpose()?;
                Ok(Background {
                    color: bg.color.as_deref().map(parse_color).transpose()?,
                    gradient: bg.gradient.map(gradient).transpose()?,
                    image,
                })
            })
            .transpose()?;

        let mut frames_in = file.frames;
        let default = frames_in.remove("default").unwrap_or_default();
        if let Some(part) = frames_in.keys().find(|k| !PARTS.contains(&k.as_str())) {
            bail!("frames.{part} is not a panel; use default or one of {PARTS:?}");
        }
        let mut frames = BTreeMap::new();
        for part in PARTS {
            let own = frames_in.remove(*part).unwrap_or_default();
            let frame = frame(&own, &default).with_context(|| format!("frames.{part}"))?;
            frames.insert(part.to_string(), frame);
        }

        let m = file.margins;
        for (side, v) in [
            ("top", m.top),
            ("right", m.right),
            ("bottom", m.bottom),
            ("left", m.left),
        ] {
            ensure!(
                (0. ..=240.).contains(&v),
                "margins.{side} must be between 0 and 240"
            );
        }
        ensure!(
            file.stickers.len() <= MAX_ITEMS && file.texts.len() <= MAX_ITEMS,
            "a skin can have at most {MAX_ITEMS} stickers and {MAX_ITEMS} texts"
        );
        let stickers = file
            .stickers
            .into_iter()
            .enumerate()
            .map(|(i, st)| sticker(st, &read).with_context(|| format!("stickers[{i}]")))
            .collect::<Result<Vec<_>>>()?;
        let texts = file
            .texts
            .into_iter()
            .enumerate()
            .map(|(i, t)| label(t).with_context(|| format!("texts[{i}]")))
            .collect::<Result<Vec<_>>>()?;

        let mut skin = Skin {
            name,
            theme: theme.into(),
            dark,
            fonts,
            heading_font: file.heading_font.filter(|f| !f.trim().is_empty()),
            background,
            frames,
            margins: m,
            stickers,
            texts,
            warnings: Vec::new(),
            folder: None,
        };
        skin.warnings = skin.readability();
        Ok(skin)
    }

    /// The colour theme as a GPUI Kit theme set, ready to load.
    pub fn theme_set(&self) -> String {
        serde_json::json!({ "name": self.name, "themes": [self.theme] }).to_string()
    }

    /// Frames whose colour makes the theme's text hard to read. Only frames
    /// that are mostly opaque are checked; a see-through one depends on the
    /// picture behind it.
    fn readability(&self) -> Vec<String> {
        let Some(text) = self
            .theme
            .pointer("/colors/foreground")
            .and_then(|c| c.as_str())
            .and_then(|c| parse_color(c).ok())
        else {
            return Vec::new();
        };
        self.frames
            .iter()
            .filter_map(|(part, frame)| {
                let bg = frame.background.filter(|c| c.a >= 0.7)?;
                let ratio = contrast(text, bg);
                (ratio < 3.).then(|| {
                    format!("text is hard to read on frames.{part} (contrast {ratio:.1} to 1)")
                })
            })
            .collect()
    }
}

/// Every skin in the folder `skins`, one per sub-folder, by name. Folders
/// that fail to load come back as messages.
pub fn load_all(skins: &Path) -> (Vec<Skin>, Vec<String>) {
    let Ok(entries) = fs::read_dir(skins) else {
        return (Vec::new(), Vec::new());
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join("skin.json").is_file())
        .collect();
    dirs.sort();
    let mut found = Vec::new();
    let mut errors = Vec::new();
    for dir in dirs {
        match Skin::load(&dir) {
            Ok(skin) => found.push(skin),
            Err(err) => errors.push(format!("{err:#}")),
        }
    }
    (found, errors)
}

/// The folder skins are read from: `skins` next to the repo list.
pub fn skins_dir(library_file: &Path) -> PathBuf {
    library_file.with_file_name("skins")
}

fn file_bytes(read: &impl Fn(&str) -> Result<Vec<u8>>, name: &str) -> Result<Vec<u8>> {
    let bytes = read(name)?;
    ensure!(
        bytes.len() <= MAX_FILE,
        "{name} is larger than {} MB",
        MAX_FILE / 1024 / 1024
    );
    Ok(bytes)
}

/// Reads `name` from `dir`, refusing paths that lead out of it.
fn read_inside(dir: &Path, name: &str) -> Result<Vec<u8>> {
    let rel = Path::new(name);
    ensure!(
        rel.components().all(|c| matches!(c, Component::Normal(_))),
        "{name} must be a file inside the skin's folder"
    );
    let path = dir.join(rel);
    let len = fs::metadata(&path)
        .with_context(|| format!("cannot read {}", path.display()))?
        .len();
    ensure!(
        len <= MAX_FILE as u64,
        "{name} is larger than {} MB",
        MAX_FILE / 1024 / 1024
    );
    fs::read(&path).with_context(|| format!("cannot read {}", path.display()))
}

fn picture(read: &impl Fn(&str) -> Result<Vec<u8>>, name: &str, fit: Fit) -> Result<Picture> {
    let lower = name.to_lowercase();
    let png = lower.ends_with(".png");
    ensure!(
        png || lower.ends_with(".jpg") || lower.ends_with(".jpeg"),
        "{name} is not a .png or .jpg file"
    );
    Ok(Picture {
        bytes: file_bytes(read, name)?,
        png,
        fit,
    })
}

fn sticker(st: StickerFile, read: &impl Fn(&str) -> Result<Vec<u8>>) -> Result<Sticker> {
    for (name, v) in [("width", st.width), ("height", st.height)] {
        ensure!(
            (1. ..=4000.).contains(&v),
            "{name} must be between 1 and 4000"
        );
    }
    Ok(Sticker {
        image: picture(read, &st.image, Fit::Contain)?,
        slot: st.slot,
        x: st.x,
        y: st.y,
        width: st.width,
        height: st.height,
        above: st.above,
    })
}

fn label(t: LabelFile) -> Result<Label> {
    let mut rest = t.text.as_str();
    while let Some(start) = rest.find('{') {
        let end = rest[start..]
            .find('}')
            .with_context(|| format!("{{ without }} in {:?}", t.text))?
            + start;
        let name = &rest[start + 1..end];
        ensure!(
            VALUES.contains(&name),
            "{{{name}}} is not a value; use one of {VALUES:?}"
        );
        rest = &rest[end + 1..];
    }
    if let Some(when) = &t.when {
        ensure!(
            VALUES.contains(&when.as_str()),
            "when: {when} is not a value"
        );
    }
    ensure!(
        (6. ..=96.).contains(&t.size),
        "size must be between 6 and 96"
    );
    ensure!(
        (0. ..=48.).contains(&t.radius),
        "radius must be between 0 and 48"
    );
    ensure!(
        (0. ..=32.).contains(&t.padding),
        "padding must be between 0 and 32"
    );
    let color = |c: &Option<String>| c.as_deref().map(parse_color).transpose();
    Ok(Label {
        slot: t.slot,
        x: t.x,
        y: t.y,
        size: t.size,
        color: color(&t.color)?,
        font: t.font.filter(|f| !f.trim().is_empty()),
        bold: t.bold,
        background: color(&t.background)?,
        gradient: t.gradient.map(gradient).transpose()?,
        border: color(&t.border)?,
        radius: t.radius,
        padding: t.padding,
        glow: color(&t.glow)?,
        when: t.when,
        text: t.text,
    })
}

fn gradient(g: GradientFile) -> Result<Gradient> {
    Ok(Gradient {
        from: parse_color(&g.from)?,
        to: parse_color(&g.to)?,
        angle: g.angle,
    })
}

/// `own` with what it leaves out taken from `default`, with sizes checked.
fn frame(own: &FrameFile, default: &FrameFile) -> Result<Frame> {
    let color = |a: &Option<String>, b: &Option<String>| -> Result<Option<Color>> {
        a.as_ref()
            .or(b.as_ref())
            .map(|c| parse_color(c))
            .transpose()
    };
    let size = |name: &str, a: Option<f32>, b: Option<f32>, max: f32| -> Result<f32> {
        let v = a.or(b).unwrap_or(0.);
        ensure!(
            (0. ..=max).contains(&v),
            "{name} must be between 0 and {max}"
        );
        Ok(v)
    };
    Ok(Frame {
        background: color(&own.background, &default.background)?,
        gradient: own
            .gradient
            .clone()
            .or_else(|| default.gradient.clone())
            .map(gradient)
            .transpose()?,
        border: color(&own.border, &default.border)?,
        border_width: size("border_width", own.border_width, default.border_width, 8.)?,
        radius: size("radius", own.radius, default.radius, 32.)?,
        glow: color(&own.glow, &default.glow)?,
        glow_size: size("glow_size", own.glow_size, default.glow_size, 48.)?,
        gap: size("gap", own.gap, default.gap, 24.)?,
        strip: own
            .strip
            .clone()
            .or_else(|| default.strip.clone())
            .map(gradient)
            .transpose()?,
        strip_height: size("strip_height", own.strip_height, default.strip_height, 64.)?,
    })
}

/// Reads `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`.
pub fn parse_color(text: &str) -> Result<Color> {
    let hex = text
        .strip_prefix('#')
        .with_context(|| format!("colour {text} must start with #"))?;
    let digits: Vec<u8> = hex
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<_>>()
        .with_context(|| format!("colour {text} is not hex"))?;
    let (r, g, b, a) = match digits.len() {
        3 | 4 => {
            let d = |i: usize| digits.get(i).map_or(255, |v| v * 17);
            (d(0), d(1), d(2), d(3))
        }
        6 | 8 => {
            let d = |i: usize| {
                digits
                    .get(i * 2)
                    .map_or(255, |hi| hi * 16 + digits[i * 2 + 1])
            };
            (d(0), d(1), d(2), d(3))
        }
        _ => bail!("colour {text} must have 3, 4, 6 or 8 hex digits"),
    };
    let f = |v: u8| f32::from(v) / 255.;
    Ok(Color {
        r: f(r),
        g: f(g),
        b: f(b),
        a: f(a),
    })
}

/// The WCAG contrast ratio of two colours, from 1 to 21.
fn contrast(a: Color, b: Color) -> f32 {
    let lum = |c: Color| {
        let ch = |v: f32| {
            if v <= 0.039_28 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(c.r) + 0.7152 * ch(c.g) + 0.0722 * ch(c.b)
    };
    let (la, lb) = (lum(a), lum(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKIN: &str = r##"{
        "name": "Test",
        "theme": { "mode": "dark", "colors": { "foreground": "#ffffff" } },
        "fonts": ["f.ttf"],
        "heading_font": "Fancy",
        "background": { "image": "bg.png", "fit": "contain",
                        "gradient": { "from": "#000", "to": "#ff00ff80" } },
        "frames": {
            "default": { "border": "#ff3cc8", "border_width": 2, "radius": 10, "gap": 6 },
            "header": { "radius": 0, "background": "#fff" }
        }
    }"##;

    fn files(name: &str) -> Result<Vec<u8>> {
        match name {
            "f.ttf" => Ok(b"font".to_vec()),
            "bg.png" => Ok(b"png".to_vec()),
            _ => bail!("no file {name}"),
        }
    }

    #[test]
    fn a_skin_reads_its_files_and_frames_fall_back_to_default() {
        let skin = Skin::parse(SKIN, files).unwrap();
        assert_eq!(skin.name, "Test");
        assert!(skin.dark);
        assert_eq!(skin.theme["name"], "Test");
        assert_eq!(skin.fonts, vec![b"font".to_vec()]);
        assert_eq!(skin.heading_font.as_deref(), Some("Fancy"));
        let bg = skin.background.unwrap();
        let image = bg.image.unwrap();
        assert!(image.png);
        assert_eq!(image.fit, Fit::Contain);
        assert_eq!(bg.gradient.unwrap().to.a, 128. / 255.);
        assert_eq!(bg.gradient.unwrap().angle, 180.);

        let refs = skin.frames["refs"];
        assert_eq!((refs.border_width, refs.radius, refs.gap), (2., 10., 6.));
        let header = skin.frames["header"];
        assert_eq!((header.radius, header.border_width), (0., 2.));
        assert_eq!(skin.frames.len(), PARTS.len());
        assert_eq!(skin.warnings.len(), 1, "white text on a white header");
    }

    #[test]
    fn bad_skins_say_what_is_wrong() {
        let bad = |text: &str| format!("{:#}", Skin::parse(text, files).unwrap_err());
        assert!(bad(r#"{"name": "x", "theme": {}}"#).contains("theme.mode"));
        assert!(
            bad(r#"{"name": "x", "theme": {"mode": "dark"}, "fonts": ["a.woff"]}"#)
                .contains("not a .ttf")
        );
        assert!(
            bad(r#"{"name": "x", "theme": {"mode": "dark"}, "frames": {"nope": {}}}"#)
                .contains("not a panel")
        );
        assert!(
            bad(r#"{"name": "x", "theme": {"mode": "dark"}, "frames": {"default": {"gap": 99}}}"#)
                .contains("gap must be")
        );
        assert!(
            bad(r#"{"name": "x", "theme": {"mode": "dark"}, "background": {"color": "red"}}"#)
                .contains("must start with #")
        );
    }

    #[test]
    fn skin_files_cannot_come_from_outside_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("skins").join("mine");
        fs::create_dir_all(&dir).unwrap();
        fs::write(tmp.path().join("secret.png"), b"x").unwrap();
        fs::write(
            dir.join("skin.json"),
            r#"{"name": "Mine", "theme": {"mode": "light"}, "background": {"image": "../../secret.png"}}"#,
        )
        .unwrap();
        let err = format!("{:#}", Skin::load(&dir).unwrap_err());
        assert!(err.contains("inside the skin's folder"), "{err}");

        fs::write(
            dir.join("skin.json"),
            r#"{"name": "Mine", "theme": {"mode": "light"}}"#,
        )
        .unwrap();
        fs::create_dir_all(tmp.path().join("skins").join("broken")).unwrap();
        fs::write(tmp.path().join("skins/broken/skin.json"), "{").unwrap();
        let (skins, errors) = load_all(&tmp.path().join("skins"));
        assert_eq!(skins.len(), 1);
        assert_eq!(skins[0].name, "Mine");
        assert_eq!(skins[0].folder.as_deref(), Some(dir.as_path()));
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn stickers_and_texts_are_read_and_texts_fill_in_values() {
        let text = r##"{
            "name": "T", "theme": {"mode": "dark"},
            "margins": {"top": 80, "bottom": 40},
            "stickers": [{"image": "bg.png", "slot": "top-right", "x": 4,
                          "width": 64, "height": 64, "above": true}],
            "texts": [
                {"text": "on {branch}", "slot": "top", "size": 30, "font": "Fancy"},
                {"text": "You have {behind} new pulls!", "when": "behind", "background": "#f0f8"}
            ]
        }"##;
        let skin = Skin::parse(text, files).unwrap();
        assert_eq!(skin.margins.top, 80.);
        assert_eq!(skin.stickers[0].slot, Slot::TopRight);
        assert!(skin.stickers[0].above);
        let values = |behind: &'static str| {
            move |name: &str| match name {
                "branch" => Some("develop".to_string()),
                "behind" => Some(behind.to_string()),
                _ => None,
            }
        };
        assert_eq!(
            skin.texts[0].fill(values("0")).as_deref(),
            Some("on develop")
        );
        assert_eq!(
            skin.texts[1].fill(values("0")),
            None,
            "hidden while behind is 0"
        );
        assert_eq!(
            skin.texts[1].fill(values("2")).as_deref(),
            Some("You have 2 new pulls!")
        );
        assert_eq!(skin.texts[0].fill(|_| None), None, "hidden without a repo");

        let bad = r#"{"name": "T", "theme": {"mode": "dark"}, "texts": [{"text": "{mood}"}]}"#;
        let err = format!("{:#}", Skin::parse(bad, files).unwrap_err());
        assert!(err.contains("{mood} is not a value"), "{err}");
    }

    #[test]
    fn colours_read_short_and_long_forms() {
        assert_eq!(parse_color("#f00").unwrap().r, 1.);
        assert_eq!(parse_color("#ff000080").unwrap().a, 128. / 255.);
        assert_eq!(parse_color("#0000").unwrap().a, 0.);
        assert!(parse_color("#12345").is_err());
        assert!(contrast(parse_color("#000").unwrap(), parse_color("#fff").unwrap()) > 20.);
    }
}
