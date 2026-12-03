//! Draws one row of the commit graph: lane lines and the commit dot.

use gpui_kit::*;

use crate::zoom::upx;
use grit_core::graph::{GraphRow, Half};

/// Width of one lane.
pub const LANE_WIDTH: f32 = 14.;
/// Lanes past this are cut off, so a very wide graph can't push the text away.
pub const MAX_LANES: u16 = 24;
const LINE_WIDTH: f32 = 1.5;
const DOT_RADIUS: f32 = 4.;

/// Lane colours, picked by the colour number of a lane.
fn lane_color(color: u16) -> Hsla {
    const HUES: [f32; 8] = [210., 140., 30., 280., 0., 180., 50., 320.];
    hsla(HUES[color as usize % HUES.len()] / 360., 0.65, 0.5, 1.)
}

/// The width of a graph column that shows `lanes` lanes.
pub fn graph_width(lanes: u16) -> Pixels {
    upx(LANE_WIDTH * lanes.clamp(1, MAX_LANES) as f32 + 4.)
}

/// The narrowest and widest the graph column can be dragged to.
pub fn graph_width_range() -> (Pixels, Pixels) {
    (graph_width(1), graph_width(MAX_LANES))
}

/// One row's graph in a column `width` wide; lanes past its edge are cut
/// off. `background` fills merge dots, so they read as rings.
pub fn graph_cell(row: &GraphRow, width: Pixels, background: Hsla) -> impl IntoElement {
    let lanes = row.width;
    let row = row.clone();
    let graph = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let x = |lane: u16| bounds.origin.x + upx(2. + LANE_WIDTH * (lane as f32 + 0.5));
            let top = bounds.origin.y;
            let mid = top + bounds.size.height / 2.;
            let bottom = top + bounds.size.height;
            let shown = |lane: u16| lane < MAX_LANES;

            for line in &row.lines {
                if !shown(line.from) || !shown(line.to) {
                    continue;
                }
                let (y0, y1) = match line.half {
                    Half::Top => (top, mid),
                    Half::Bottom => (mid, bottom),
                };
                let color = lane_color(line.color);
                let (x0, x1) = (x(line.from), x(line.to));
                if line.from == line.to {
                    // Straight lines are quads, which are cheaper than paths.
                    let left = x0 - upx(LINE_WIDTH / 2.);
                    window.paint_quad(fill(
                        Bounds::new(point(left, y0), size(upx(LINE_WIDTH), y1 - y0)),
                        color,
                    ));
                    continue;
                }
                let bend = (y0 + y1) / 2.;
                let mut path = PathBuilder::stroke(upx(LINE_WIDTH));
                path.move_to(point(x0, y0));
                path.cubic_bezier_to(point(x1, y1), point(x0, bend), point(x1, bend));
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }

            if shown(row.node) {
                let color = lane_color(row.color);
                let r = upx(DOT_RADIUS);
                let dot = Bounds::new(point(x(row.node) - r, mid - r), size(r * 2., r * 2.));
                let quad = fill(dot, if row.merge { background } else { color }).corner_radii(r);
                let quad = if row.merge {
                    quad.border_widths(upx(2.)).border_color(color)
                } else {
                    quad
                };
                window.paint_quad(quad);
            }
        },
    )
    .flex_none()
    .w(graph_width(lanes))
    .h_full();
    div()
        .flex_none()
        .w(width)
        .h_full()
        .overflow_hidden()
        .child(graph)
}
