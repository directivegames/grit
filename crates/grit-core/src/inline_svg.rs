//! Inline `<svg>` drawings in an HTML page, for a page view that draws
//! pictures only from `<img>`. Each drawing is written out as an `.svg`
//! file with what it needs from the page: the page's CSS, with
//! `var(--name)` filled in from `:root` since SVG renderers do not know CSS
//! variables, and the `<defs>` of hidden SVGs, such as arrow heads.

use std::collections::HashMap;
use std::ops::Range;

use crate::preview::write_temp;

/// The page with each inline drawing replaced by an `<img>` of a file
/// holding it, and hidden SVGs that only hold `<defs>` taken out. `dark`
/// picks the page's dark colours where it has them. A drawing that cannot
/// be written stays as it was.
pub fn lift(html: &str, dark: bool) -> String {
    let found = find_svgs(html);
    if found.is_empty() {
        return html.to_string();
    }
    let css = stylesheet(html, dark);
    let defs: String = found
        .iter()
        .map(|range| &html[range.clone()])
        .filter(|svg| is_hidden(open_tag(svg)))
        .filter_map(|svg| inner(svg, "defs"))
        .collect();
    let mut out = String::with_capacity(html.len());
    let mut last = 0;
    for (n, range) in found.iter().enumerate() {
        out.push_str(&html[last..range.start]);
        last = range.end;
        let svg = &html[range.clone()];
        let open = open_tag(svg);
        if is_hidden(open) {
            continue;
        }
        let file = standalone(svg, &css, &defs);
        match write_temp(&format!("drawing-{}.svg", n + 1), file.as_bytes()) {
            Ok(path) => {
                let label = attr(open, "aria-label").unwrap_or_default();
                out.push_str(&format!(
                    "<img src=\"{}\" alt=\"{}\">",
                    escape(&path.to_string_lossy()),
                    escape(&label)
                ));
            }
            Err(_) => out.push_str(svg),
        }
    }
    out.push_str(&html[last..]);
    out
}

/// Where each top-level `<svg>…</svg>` is in `html`, nested ones inside it.
fn find_svgs(html: &str) -> Vec<Range<usize>> {
    let lower = html.to_ascii_lowercase();
    let is_open = |at: usize| {
        lower[at..].starts_with("<svg")
            && lower[at + 4..]
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || c == '>')
    };
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = lower[at..].find("<svg").map(|i| at + i) {
        if !is_open(start) {
            at = start + 4;
            continue;
        }
        let mut depth = 0;
        let mut pos = start;
        let end = loop {
            let next_open = lower[pos..].find("<svg").map(|i| pos + i);
            let Some(close) = lower[pos..].find("</svg>").map(|i| pos + i) else {
                break None;
            };
            match next_open {
                Some(open) if open < close => {
                    if is_open(open) {
                        depth += 1;
                    }
                    pos = open + 4;
                }
                _ => {
                    depth -= 1;
                    pos = close + "</svg>".len();
                    if depth == 0 {
                        break Some(pos);
                    }
                }
            }
        };
        let Some(end) = end else {
            break;
        };
        found.push(start..end);
        at = end;
    }
    found
}

/// The `<svg …>` tag that opens `svg`.
fn open_tag(svg: &str) -> &str {
    svg.find('>').map_or(svg, |end| &svg[..=end])
}

/// A zero-sized or hidden SVG, such as one that only holds markers.
fn is_hidden(open: &str) -> bool {
    let style = attr(open, "style").unwrap_or_default().replace(' ', "");
    attr(open, "width").as_deref() == Some("0")
        || attr(open, "height").as_deref() == Some("0")
        || style.contains("display:none")
}

/// The value of attribute `name` in tag `open`.
fn attr(open: &str, name: &str) -> Option<String> {
    let lower = open.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find(name).map(|i| at + i) {
        at = i + name.len();
        let before = lower[..i].chars().next_back();
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let rest = lower[at..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let quote = rest.chars().next()?;
        if quote != '"' && quote != '\'' {
            continue;
        }
        let value_start = open.len() - rest.len() + 1;
        let value_end = open[value_start..].find(quote)? + value_start;
        return Some(open[value_start..value_end].to_string());
    }
    None
}

/// What is between `<tag …>` and `</tag>` in `text`.
fn inner<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let lower = text.to_ascii_lowercase();
    let start = lower.find(&format!("<{tag}"))?;
    let open_end = start + lower[start..].find('>')? + 1;
    let close = open_end + lower[open_end..].find(&format!("</{tag}>"))?;
    Some(&text[open_end..close])
}

/// `svg` as a file of its own: with the SVG namespace, a size, the page's
/// CSS and the shared `<defs>`.
fn standalone(svg: &str, css: &str, defs: &str) -> String {
    let open = open_tag(svg);
    let mut tag = open.trim_end_matches('>').trim_end_matches('/').to_string();
    if attr(open, "xmlns").is_none() {
        tag.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
    }
    let view_box = attr(open, "viewBox").or_else(|| attr(open, "viewbox"));
    let size: Vec<&str> = view_box.as_deref().map_or(Vec::new(), |v| {
        v.split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .collect()
    });
    if let [_, _, width, height] = size.as_slice() {
        if attr(open, "width").is_none() {
            tag.push_str(&format!(" width=\"{width}\""));
        }
        if attr(open, "height").is_none() {
            tag.push_str(&format!(" height=\"{height}\""));
        }
    }
    let body = &svg[open.len()..];
    // HTML names entities that XML does not.
    let body = body.replace("&nbsp;", "&#160;");
    format!("{tag}><style>{css}</style><defs>{defs}</defs>{body}")
}

/// The page's CSS for its drawings: the plain rules of every `<style>`,
/// without page-wide ones (`html`, `body`, `svg`, `*`) that would size the
/// drawing, and with `var(--name)` filled in.
fn stylesheet(html: &str, dark: bool) -> String {
    let css = styles(html);
    let rules = rules(&css);
    let mut light = HashMap::new();
    let mut dark_vars = HashMap::new();
    for rule in &rules {
        let Some(last) = rule.selectors.last() else {
            continue;
        };
        if !last.starts_with(":root") {
            continue;
        }
        let is_dark = rule.selectors.iter().any(|s| s.contains("dark"));
        let target = if is_dark { &mut dark_vars } else { &mut light };
        for (name, value) in declarations(&rule.body) {
            if name.starts_with("--") {
                target.insert(name, value);
            }
        }
    }
    let mut vars = light;
    if dark {
        vars.extend(dark_vars);
    }
    // In the page, a drawing's text has the page's font. On its own it
    // would fall back to a serif one.
    let font =
        page_font(&rules).map_or_else(|| DEFAULT_FONT.to_string(), |font| fill_vars(&font, &vars));
    let page_wide = ["html", "body", "svg", "*"];
    let mut css = format!("svg{{font-family:{font}}}");
    for rule in rules.iter().filter(|rule| rule.selectors.len() == 1) {
        let selectors: Vec<&str> = rule.selectors[0]
            .split(',')
            .map(str::trim)
            .filter(|s| !s.starts_with(':') && !s.starts_with('@'))
            .filter(|s| !page_wide.contains(s))
            .collect();
        if !selectors.is_empty() {
            css.push_str(&format!(
                "{}{{{}}}",
                selectors.join(","),
                fill_vars(&rule.body, &vars)
            ));
        }
    }
    css
}

/// What a browser draws a page in when it names no font.
const DEFAULT_FONT: &str = "system-ui, \"Segoe UI\", -apple-system, Helvetica, Arial, sans-serif";

/// The font family the page's `body` (or `html`) sets, from `font-family`
/// or from the family at the end of the `font` shorthand.
fn page_font(rules: &[Rule]) -> Option<String> {
    let mut found = None;
    for rule in rules.iter().filter(|rule| rule.selectors.len() == 1) {
        let applies = rule.selectors[0]
            .split(',')
            .any(|s| matches!(s.trim(), "html" | "body"));
        if !applies {
            continue;
        }
        for (name, value) in declarations(&rule.body) {
            match name.as_str() {
                "font-family" => found = Some(value),
                // `font: italic bold 15px/1.5 Family, …`: the family comes
                // after the size, the first word that starts with a digit.
                "font" => {
                    let mut words = value.split_whitespace();
                    if words
                        .by_ref()
                        .any(|w| w.starts_with(|c: char| c.is_ascii_digit()))
                    {
                        let family = words.collect::<Vec<_>>().join(" ");
                        if !family.is_empty() {
                            found = Some(family);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    found
}

/// The text of every `<style>` element, without comments.
fn styles(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut css = String::new();
    let mut at = 0;
    while let Some(start) = lower[at..].find("<style").map(|i| at + i) {
        let Some(open_end) = lower[start..].find('>').map(|i| start + i + 1) else {
            break;
        };
        let Some(close) = lower[open_end..].find("</style>").map(|i| open_end + i) else {
            break;
        };
        css.push_str(&html[open_end..close]);
        css.push('\n');
        at = close;
    }
    let mut out = String::with_capacity(css.len());
    let mut rest = css.as_str();
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = rest[start..]
            .find("*/")
            .map_or("", |end| &rest[start + end + 2..]);
    }
    out.push_str(rest);
    out
}

/// A CSS rule with no rules inside: its selector and the at-rules around
/// it, outermost first, and its declarations.
struct Rule {
    selectors: Vec<String>,
    body: String,
}

fn rules(css: &str) -> Vec<Rule> {
    let mut out = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut text = String::new();
    for c in css.chars() {
        match c {
            '{' => {
                stack.push(text.trim().to_string());
                text.clear();
            }
            '}' => {
                if !text.trim().is_empty() {
                    out.push(Rule {
                        selectors: stack.clone(),
                        body: text.trim().to_string(),
                    });
                }
                stack.pop();
                text.clear();
            }
            _ => text.push(c),
        }
    }
    out
}

/// `name: value` pairs of a rule's body.
fn declarations(body: &str) -> Vec<(String, String)> {
    body.split(';')
        .filter_map(|decl| {
            let (name, value) = decl.split_once(':')?;
            Some((name.trim().to_string(), value.trim().to_string()))
        })
        .collect()
}

/// `text` with each `var(--name)` or `var(--name, fallback)` replaced by
/// the variable's value, or the fallback when there is no such variable.
fn fill_vars(text: &str, vars: &HashMap<String, String>) -> String {
    let mut text = text.to_string();
    // Values can name other variables.
    for _ in 0..8 {
        let Some(start) = text.find("var(") else {
            break;
        };
        let mut depth = 0;
        let mut end = None;
        for (i, c) in text[start + 3..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(start + 3 + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            break;
        };
        let inside = &text[start + 4..end];
        let (name, fallback) = inside
            .split_once(',')
            .map_or((inside, ""), |(n, f)| (n, f.trim()));
        let value = vars
            .get(name.trim())
            .cloned()
            .unwrap_or_else(|| fallback.to_string());
        text.replace_range(start..=end, &value);
    }
    text
}

/// `text` safe inside a double-quoted HTML attribute.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><head><style>
  /* tokens */
  :root { --fg: #111; --card: #fff; --line: #ccc; }
  @media (prefers-color-scheme: dark) {
    :root:not([data-theme="light"]) { --fg: #eee; --card: #222; }
  }
  body { margin: 0; font: 15px/1.55 system-ui, "Segoe UI", sans-serif; }
  svg { display: block; width: 100%; }
  .box { fill: var(--card); stroke: var(--line, red); }
  .t, .s { fill: var(--fg); }
</style></head><body>
<svg width="0" height="0" style="position:absolute" aria-hidden="true">
  <defs><marker id="arr"><path d="M0,0 L10,5 z"/></marker></defs>
</svg>
<p>Before</p>
<div><svg viewBox="0 0 960 340" role="img" aria-label="Runner &amp; server">
  <rect class="box" x="1" y="1" width="10" height="10"/><text class="t">a&nbsp;b</text>
</svg></div>
<p>After</p>
</body></html>"#;

    #[test]
    fn inline_drawings_become_pictures_with_the_page_css_and_shared_defs() {
        let page = lift(PAGE, false);
        assert!(!page.contains("<svg"), "{page}");
        assert!(page.contains("<p>Before</p>") && page.contains("<p>After</p>"));
        let src = attr(open_tag(&page[page.find("<img").unwrap()..]), "src").unwrap();
        assert!(src.ends_with("drawing-2.svg"), "{src}");
        let file = std::fs::read_to_string(&src).unwrap();
        assert!(file.starts_with("<svg viewBox=\"0 0 960 340\""), "{file}");
        assert!(file.contains("xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(file.contains("width=\"960\" height=\"340\""));
        assert!(file.contains(".box{fill: #fff; stroke: #ccc;}"), "{file}");
        assert!(file.contains(".t,.s{fill: #111;}"), "{file}");
        assert!(
            file.contains("<marker id=\"arr\">"),
            "the shared arrow head"
        );
        assert!(file.contains("a&#160;b"));
        assert!(
            file.contains("svg{font-family:system-ui, \"Segoe UI\", sans-serif}"),
            "the page's font, not a serif fallback: {file}"
        );
        assert!(!file.contains("margin") && !file.contains("100%"), "{file}");
    }

    #[test]
    fn dark_pages_use_the_dark_colours() {
        let page = lift(PAGE, true);
        let src = attr(open_tag(&page[page.find("<img").unwrap()..]), "src").unwrap();
        let file = std::fs::read_to_string(&src).unwrap();
        assert!(file.contains(".box{fill: #222; stroke: #ccc;}"), "{file}");
    }

    #[test]
    fn a_page_without_svg_is_left_alone() {
        let page = "<p>No <b>drawings</b> here, only <svgfoo> text.</p>";
        assert_eq!(lift(page, false), page);
    }

    #[test]
    fn variables_fall_back_and_nest() {
        let vars = HashMap::from([
            ("--a".to_string(), "var(--b)".to_string()),
            ("--b".to_string(), "blue".to_string()),
        ]);
        assert_eq!(fill_vars("fill: var(--a)", &vars), "fill: blue");
        assert_eq!(fill_vars("fill: var(--x, red)", &vars), "fill: red");
    }
}
