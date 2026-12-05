//! The Stats tab: total commits over time with the AI-assisted ones in the
//! same graph, commits per week (or per day for a short range), and commits
//! per author, on the checked-out branch. The history is read in the
//! background the first time the tab shows, and again only when the branch
//! has moved.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use grit_core::stats::{self, History, Point, Range, Stats, Step};

use crate::zoom::upx;

/// How tall each graph is, how many authors are listed before "and N more",
/// and how wide the column of numbers left of a graph is.
const CHART_HEIGHT: f32 = 220.;
const BARS_HEIGHT: f32 = 160.;
const AUTHORS_SHOWN: usize = 20;
const AXIS_WIDTH: f32 = 52.;
/// The height of one axis label's line: the labels reach half of it past
/// each end of the graph, so each is centred on its grid line.
const AXIS_LINE: f32 = 16.;

/// The two graphs: running totals, and commits in each day or week.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chart {
    Total,
    Bars,
}

pub struct StatsPanel {
    path: PathBuf,
    history: Option<Arc<History>>,
    range: Range,
    /// `history` counted for `range`.
    stats: Option<Stats>,
    loading: bool,
    error: Option<SharedString>,
    /// The graph and the point under the pointer, as an index into
    /// `stats.points`, and where that point is across the graph, from 0 to 1.
    hover: Option<(Chart, usize, f32)>,
    /// Where each graph was drawn last, to tell which point the pointer is on.
    total_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    bars_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    _load: Option<Task<()>>,
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl StatsPanel {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            history: None,
            range: Range::default(),
            stats: None,
            loading: false,
            error: None,
            hover: None,
            total_bounds: Rc::default(),
            bars_bounds: Rc::default(),
            _load: None,
        }
    }

    /// Reads the history again if HEAD has moved since it was read, off the
    /// UI thread. Cheap when it has not: only HEAD is looked at.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self._load.is_some() {
            return;
        }
        let path = self.path.clone();
        let known = self.history.as_ref().map(|h| h.tip);
        if known.is_none() {
            self.loading = true;
            cx.notify();
        }
        let task = cx.background_spawn(async move {
            match stats::tip(&path) {
                Ok(tip) if tip.is_some() && tip == known => Ok(None),
                Ok(_) => stats::read(&path).map(Some),
                Err(err) => Err(err),
            }
        });
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this._load = None;
                this.loading = false;
                match result {
                    Ok(None) => {}
                    Ok(Some(history)) => {
                        this.error = None;
                        this.history = history.map(Arc::new);
                        this.recount();
                    }
                    Err(err) => this.error = Some(format!("{err:#}").into()),
                }
                cx.notify();
            });
        }));
    }

    fn recount(&mut self) {
        let now = now();
        self.hover = None;
        self.stats = self
            .history
            .as_ref()
            .map(|h| stats::summarize(&h.commits, self.range.since(now), now));
    }

    fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        self.range = range;
        self.recount();
        cx.notify();
    }

    fn on_chart_move(&mut self, chart: Chart, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let bounds = match chart {
            Chart::Total => self.total_bounds.get(),
            Chart::Bars => self.bars_bounds.get(),
        };
        let (Some(bounds), Some(stats)) = (bounds, &self.stats) else {
            return;
        };
        let n = stats.points.len();
        let width = f32::from(bounds.size.width);
        if n == 0 || width <= 0. || !bounds.contains(&event.position) {
            if self.hover.take().is_some() {
                cx.notify();
            }
            return;
        }
        let across = (f32::from(event.position.x - bounds.origin.x) / width).clamp(0., 1.);
        let (ix, at) = match chart {
            // Points sit at both ends and evenly between.
            Chart::Total if n == 1 => (0, 0.5),
            Chart::Total => {
                let ix = (across * (n - 1) as f32).round() as usize;
                (ix, ix as f32 / (n - 1) as f32)
            }
            // Each bar sits in the middle of its slot.
            Chart::Bars => {
                let ix = ((across * n as f32) as usize).min(n - 1);
                (ix, (ix as f32 + 0.5) / n as f32)
            }
        };
        if self.hover != Some((chart, ix, at)) {
            self.hover = Some((chart, ix, at));
            cx.notify();
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> Div {
        let branch: SharedString = match self.history.as_ref().map(|h| h.branch.clone()) {
            Some(Some(branch)) => branch.into(),
            Some(None) => "Detached HEAD".into(),
            None => "".into(),
        };
        h_flex()
            .gap_2()
            .child(
                Icon::empty()
                    .path("icons/git-branch.svg")
                    .small()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(branch),
            )
            .child(div().flex_1())
            .children(Range::ALL.into_iter().map(|range| {
                Button::new(range.label())
                    .label(range.label())
                    .ghost()
                    .small()
                    .selected(self.range == range)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_range(range, cx)))
            }))
    }

    fn render_tiles(&self, stats: &Stats, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let tile = |label: &'static str, value: String| {
            v_flex()
                .flex_1()
                .min_w(upx(120.))
                .gap_0p5()
                .px_3()
                .py_2()
                .rounded(upx(6.))
                .bg(theme.muted)
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(div().text_xl().child(value))
        };
        let ai_text = format!(
            "{} · {}",
            thousands(stats.ai),
            percent(stats.ai, stats.total)
        );
        h_flex()
            .flex_wrap()
            .gap_2()
            .child(tile("Commits", thousands(stats.total)))
            .child(tile("AI-assisted", ai_text))
            .child(tile("Authors", thousands(stats.authors.len())))
            .child(tile("In this range", thousands(stats.in_range)))
    }

    /// One graph with its title, legend, axis, hover tooltip and dates.
    /// `values` gives a point's all-commits and AI-assisted numbers.
    fn render_graph(
        &self,
        chart: Chart,
        stats: &Stats,
        values: fn(&Point) -> (usize, usize),
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let (total_color, ai_color) = (theme.blue, theme.yellow);
        let (grid, muted) = (theme.border, theme.muted_foreground);
        let colors = [total_color, ai_color, grid, theme.background];
        let points = stats.points.clone();
        let top = nice_max(points.iter().map(|p| values(p).0).max().unwrap_or(0));
        let hover = self
            .hover
            .filter(|(c, ..)| *c == chart)
            .map(|(_, ix, at)| (ix, at));
        let bounds_out = match chart {
            Chart::Total => self.total_bounds.clone(),
            Chart::Bars => self.bars_bounds.clone(),
        };
        let (title, height) = match (chart, stats.step) {
            (Chart::Total, _) => ("Total commits over time", CHART_HEIGHT),
            (Chart::Bars, Step::Week) => ("Commits per week", BARS_HEIGHT),
            (Chart::Bars, Step::Day) => ("Commits per day", BARS_HEIGHT),
        };
        let legend = |color: Hsla, label: &'static str| {
            h_flex()
                .gap_1p5()
                .child(div().size(upx(10.)).rounded(upx(2.)).bg(color))
                .child(label)
        };
        let hovered = hover.map(|(ix, _)| ix);
        let graph = canvas(
            move |bounds, _, _| bounds_out.set(Some(bounds)),
            move |bounds, _, window, _| match chart {
                Chart::Total => paint_lines(bounds, &points, top, hovered, colors, window),
                Chart::Bars => paint_bars(bounds, &points, top, hovered, colors, window),
            },
        )
        .size_full();
        let tooltip = hover.and_then(|(ix, at)| Some((stats.points.get(ix)?, at)));
        let step = stats.step;
        let label = |time: i64| match step {
            Step::Week => stats::format_month(time),
            Step::Day => stats::format_short_day(time),
        };
        let first = stats.points.first().map(|p| p.start);
        let last = stats.points.last().map(|p| p.start);
        let middle = stats.points.get(stats.points.len() / 2).map(|p| p.start);
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_4()
                    .text_sm()
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(div().flex_1())
                    .child(legend(total_color, "All commits"))
                    .child(legend(ai_color, "AI-assisted")),
            )
            .child(
                h_flex()
                    .h(upx(height))
                    .child(
                        v_flex()
                            .flex_none()
                            .w(upx(AXIS_WIDTH))
                            .h(upx(height + AXIS_LINE))
                            .mt(upx(-AXIS_LINE / 2.))
                            .mb(upx(-AXIS_LINE / 2.))
                            .pr_2()
                            .justify_between()
                            .items_end()
                            .text_xs()
                            .text_color(muted)
                            .children((0..=4).rev().map(|i| thousands(top * i / 4))),
                    )
                    .child(
                        div()
                            .id(match chart {
                                Chart::Total => "stats-total",
                                Chart::Bars => "stats-bars",
                            })
                            .relative()
                            .flex_1()
                            .h_full()
                            .on_mouse_move(cx.listener(move |this, event, _, cx| {
                                this.on_chart_move(chart, event, cx)
                            }))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                let ours = this.hover.is_some_and(|(c, ..)| c == chart);
                                if !hovered && ours {
                                    this.hover = None;
                                    cx.notify();
                                }
                            }))
                            .child(graph)
                            .children(tooltip.map(|(p, at)| {
                                let (all, ai) = values(p);
                                let when = match step {
                                    Step::Week => {
                                        format!("Week of {}", stats::format_day(p.start))
                                    }
                                    Step::Day => stats::format_day(p.start),
                                };
                                let tip = v_flex()
                                    .absolute()
                                    .top(upx(4.))
                                    .px_2()
                                    .py_1()
                                    .rounded(upx(4.))
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.popover)
                                    .text_xs()
                                    .child(div().font_weight(FontWeight::MEDIUM).child(when))
                                    .child(
                                        legend(total_color, "")
                                            .child(format!("{} commits", thousands(all))),
                                    )
                                    .child(legend(ai_color, "").child(format!(
                                        "{} AI-assisted ({})",
                                        thousands(ai),
                                        percent(ai, all)
                                    )));
                                // Beside the point, on whichever side has room.
                                if at < 0.6 {
                                    tip.left(relative(at)).ml(upx(10.))
                                } else {
                                    tip.right(relative(1. - at)).mr(upx(10.))
                                }
                            })),
                    ),
            )
            .child(
                h_flex()
                    .pl(upx(AXIS_WIDTH))
                    .justify_between()
                    .text_xs()
                    .text_color(muted)
                    .children([first, middle, last].into_iter().flatten().map(label)),
            )
    }

    fn render_authors(&self, stats: &Stats, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (total_color, ai_color) = (theme.blue, theme.yellow);
        let most = stats.authors.first().map_or(1, |a| a.commits.max(1)) as f32;
        let more = stats.authors.len().saturating_sub(AUTHORS_SHOWN);
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .text_sm()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Commits per author"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Commits · AI-assisted share"),
                    ),
            )
            .children(stats.authors.iter().take(AUTHORS_SHOWN).map(|author| {
                let others = (author.commits - author.ai) as f32 / most;
                let ai = author.ai as f32 / most;
                h_flex()
                    .gap_3()
                    .text_sm()
                    .child(
                        div()
                            .flex_none()
                            .w(upx(170.))
                            .truncate()
                            .child(author.name.clone()),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .h(upx(10.))
                            .gap(upx(2.))
                            .when(others > 0., |el| {
                                el.child(
                                    div()
                                        .h_full()
                                        .w(relative(others))
                                        .rounded(upx(2.))
                                        .bg(total_color),
                                )
                            })
                            .when(ai > 0., |el| {
                                el.child(
                                    div().h_full().w(relative(ai)).rounded(upx(2.)).bg(ai_color),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(upx(100.))
                            .text_right()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{} · {}",
                                thousands(author.commits),
                                percent(author.ai, author.commits)
                            )),
                    )
            }))
            .when(more > 0, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("and {more} more")),
                )
            })
    }
}

/// `n` with a comma between thousands, such as `8,546`.
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `n` of `of` as a whole percentage, such as `41%`.
fn percent(n: usize, of: usize) -> String {
    if of == 0 {
        return "0%".into();
    }
    format!("{}%", (n as f64 * 100. / of as f64).round())
}

/// A number at or above `n` for the top of the graph's axis, four times a
/// round step, so the five labels are round too: 8, 500, 1,600, 10,000.
fn nice_max(n: usize) -> usize {
    if n <= 4 {
        return 4;
    }
    let quarter = n as f64 / 4.;
    let magnitude = 10f64.powf(quarter.log10().floor());
    let step = [1., 1.25, 1.5, 2., 2.5, 3., 4., 5., 6., 7.5, 8., 10.]
        .into_iter()
        .map(|m| m * magnitude)
        .find(|&s| s >= quarter && s.fract() == 0.)
        .unwrap_or(10. * magnitude);
    step as usize * 4
}

/// The grid: five lines from the top of the graph to the bottom.
fn paint_grid(bounds: Bounds<Pixels>, grid: Hsla, window: &mut Window) {
    for i in 0..=4 {
        let y = bounds.origin.y + bounds.size.height * (i as f32 / 4.);
        window.paint_quad(fill(
            Bounds::new(point(bounds.origin.x, y), size(bounds.size.width, px(1.))),
            grid,
        ));
    }
}

/// One number of a point, such as its running total.
type Value = fn(&Point) -> usize;

/// Draws the grid, the area under each running total, both lines, and the
/// point under the pointer. `colors` are the total, AI, grid and background
/// colours.
fn paint_lines(
    bounds: Bounds<Pixels>,
    points: &[Point],
    top: usize,
    hover: Option<usize>,
    colors: [Hsla; 4],
    window: &mut Window,
) {
    let [total_color, ai_color, grid, background] = colors;
    paint_grid(bounds, grid, window);
    let (left, width) = (bounds.origin.x, bounds.size.width);
    let (y_top, height) = (bounds.origin.y, bounds.size.height);
    let bottom = y_top + height;
    if points.is_empty() || top == 0 {
        return;
    }
    let n = points.len();
    let x = |i: usize| {
        if n == 1 {
            left + width / 2.
        } else {
            left + width * (i as f32 / (n - 1) as f32)
        }
    };
    let y = |v: usize| bottom - height * (v as f32 / top as f32);
    let series: [(Value, Hsla); 2] = [(|p| p.total, total_color), (|p| p.ai, ai_color)];
    for (value, color) in series {
        let mut area = PathBuilder::fill();
        area.move_to(point(x(0), bottom));
        for (i, p) in points.iter().enumerate() {
            area.line_to(point(x(i), y(value(p))));
        }
        area.line_to(point(x(n - 1), bottom));
        area.close();
        if let Ok(path) = area.build() {
            window.paint_path(path, color.opacity(0.15));
        }
        let mut line = PathBuilder::stroke(upx(2.));
        line.move_to(point(x(0), y(value(&points[0]))));
        for (i, p) in points.iter().enumerate().skip(1) {
            line.line_to(point(x(i), y(value(p))));
        }
        if let Ok(path) = line.build() {
            window.paint_path(path, color);
        }
    }
    if let Some(i) = hover.filter(|&i| i < n) {
        window.paint_quad(fill(
            Bounds::new(point(x(i), y_top), size(px(1.), height)),
            grid.opacity(1.),
        ));
        let r = upx(4.);
        for (v, color) in [(points[i].total, total_color), (points[i].ai, ai_color)] {
            let dot = Bounds::new(point(x(i) - r, y(v) - r), size(r * 2., r * 2.));
            window.paint_quad(
                fill(dot, color)
                    .corner_radii(r)
                    .border_widths(upx(2.))
                    .border_color(background),
            );
        }
    }
}

/// Draws the grid and a bar for each day or week: its height is all the
/// commits made in it, with the AI-assisted ones in their colour at the
/// bottom. The bar under the pointer has a band behind it.
fn paint_bars(
    bounds: Bounds<Pixels>,
    points: &[Point],
    top: usize,
    hover: Option<usize>,
    colors: [Hsla; 4],
    window: &mut Window,
) {
    let [total_color, ai_color, grid, _] = colors;
    paint_grid(bounds, grid, window);
    if points.is_empty() || top == 0 {
        return;
    }
    let (left, y_top) = (bounds.origin.x, bounds.origin.y);
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let bottom = y_top + px(height);
    let slot = width / points.len() as f32;
    // A gap between bars and between a bar's two parts, unless the bars
    // are too thin to spare one.
    let gap = if slot >= 6. { slot.min(16.) * 0.25 } else { 0. };
    let part_gap = if slot >= 4. { f32::from(upx(2.)) } else { 0. };
    // Few bars stay narrow rather than filling the graph.
    let bar = (slot - gap).clamp(1., f32::from(upx(36.)));
    let h = |v: usize| height * (v as f32 / top as f32);
    let radius = upx(2.).min(px(bar / 2.));
    if let Some(i) = hover.filter(|&i| i < points.len()) {
        let x = left + px(slot * i as f32);
        window.paint_quad(fill(
            Bounds::new(point(x, y_top), size(px(slot), px(height))),
            grid.opacity(0.5),
        ));
    }
    for (i, p) in points.iter().enumerate() {
        let x = left + px(slot * i as f32 + (slot - bar) / 2.);
        let ai = h(p.ai_commits);
        let all = h(p.commits);
        if ai > 0. {
            window.paint_quad(
                fill(
                    Bounds::new(point(x, bottom - px(ai)), size(px(bar), px(ai))),
                    ai_color,
                )
                .corner_radii(if ai >= all { radius } else { px(0.) }),
            );
        }
        let others = all - ai - if ai > 0. { part_gap } else { 0. };
        if others > 0. {
            let y = bottom - px(all);
            window.paint_quad(
                fill(
                    Bounds::new(point(x, y), size(px(bar), px(others))),
                    total_color,
                )
                .corner_radii(Corners {
                    top_left: radius,
                    top_right: radius,
                    bottom_left: px(0.),
                    bottom_right: px(0.),
                }),
            );
        }
    }
}

impl Render for StatsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = if let Some(error) = &self.error {
            Some(error.clone())
        } else if self.loading {
            Some("Counting commits…".into())
        } else if self.history.is_none() {
            Some("No commits yet.".into())
        } else {
            None
        };
        let body = match (message, self.stats.clone()) {
            (None, Some(stats)) => v_flex()
                .gap_5()
                .child(self.render_tiles(&stats, cx))
                .child(self.render_graph(Chart::Total, &stats, |p| (p.total, p.ai), cx))
                .child(self.render_graph(Chart::Bars, &stats, |p| (p.commits, p.ai_commits), cx))
                .child(self.render_authors(&stats, cx))
                .into_any_element(),
            (message, _) => div()
                .py(upx(40.))
                .flex()
                .justify_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .children(message)
                .into_any_element(),
        };
        v_flex()
            .id("stats")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_4()
            .child(self.render_header(cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{nice_max, percent, thousands};

    #[test]
    fn the_axis_top_is_round_and_above_the_total() {
        assert_eq!(nice_max(0), 4);
        assert_eq!(nice_max(7), 8);
        assert_eq!(nice_max(470), 500);
        assert_eq!(nice_max(8546), 10_000);
        assert_eq!(nice_max(1234), 1600);
        assert_eq!(nice_max(13), 16);
        assert_eq!(percent(1, 3), "33%");
        assert_eq!(percent(0, 0), "0%");
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(8546), "8,546");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
