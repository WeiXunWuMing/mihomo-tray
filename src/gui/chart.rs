//! Small two-series traffic chart. Unknown samples stay as gaps and are also
//! available as text in the hover tooltip and data table.

use crate::traffic::{format_optional_bytes_per_second, TrafficPoint};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, Vec2};
use std::ops::Range;

#[derive(Debug, Clone, Copy)]
pub struct ChartColors {
    pub up: Color32,
    pub down: Color32,
    pub surface: Color32,
    pub axis: Color32,
}

pub fn draw(ui: &mut egui::Ui, points: &[TrafficPoint]) -> Response {
    draw_with_colors(ui, points, colors(ui))
}

pub fn colors(ui: &egui::Ui) -> ChartColors {
    let style = ui.style();
    if super::design::is_high_contrast(ui.ctx()) {
        // Forced-colors mode keeps the system palette and uses the chart's
        // existing dash/marker/legend/table encodings for series identity.
        let ink = style.visuals.text_color();
        ChartColors {
            up: ink,
            down: ink,
            surface: style.visuals.panel_fill,
            axis: ink,
        }
    } else {
        colors_for_mode(style.visuals.dark_mode)
    }
}

pub(crate) fn colors_for_mode(dark_mode: bool) -> ChartColors {
    if dark_mode {
        ChartColors {
            up: Color32::from_rgb(0xe7, 0x66, 0x24),
            down: Color32::from_rgb(0x33, 0x8c, 0xed),
            surface: Color32::from_rgb(0x19, 0x19, 0x19),
            axis: Color32::from_rgb(0x47, 0x47, 0x47),
        }
    } else {
        ChartColors {
            up: Color32::from_rgb(0xf4, 0x72, 0x30),
            down: Color32::from_rgb(0x25, 0x7d, 0xe0),
            surface: Color32::WHITE,
            axis: Color32::from_rgb(0xe7, 0xe7, 0xe7),
        }
    }
}

fn draw_with_colors(ui: &mut egui::Ui, points: &[TrafficPoint], colors: ChartColors) -> Response {
    let height = ui.style().spacing.interact_size.y.max(58.0);
    let (rect, response) = ui.allocate_at_least(
        Vec2::new(ui.available_width().max(80.0), height),
        Sense::hover(),
    );
    ui.painter()
        .rect_filled(rect, CornerRadius::same(4), colors.surface);
    if points.is_empty() {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "等待流量采样…",
            egui::FontId::proportional(12.0),
            ui.style().visuals.weak_text_color(),
        );
        return response;
    }

    let peak = chart_peak(points);
    let position =
        |index: usize, value: f32| sample_position(rect, index, points.len(), value, peak);

    ui.painter().line_segment(
        [
            Pos2::new(rect.left() + 3.0, rect.bottom() - 5.0),
            Pos2::new(rect.right() - 3.0, rect.bottom() - 5.0),
        ],
        Stroke::new(1.0, colors.axis),
    );

    for (series, color, dashed) in [
        (
            points
                .iter()
                .map(|point| known_value(point.down))
                .collect::<Vec<_>>(),
            colors.down,
            false,
        ),
        (
            points
                .iter()
                .map(|point| known_value(point.up))
                .collect::<Vec<_>>(),
            colors.up,
            true,
        ),
    ] {
        for run in known_runs(&series) {
            let vertices = run
                .clone()
                .map(|index| position(index, series[index].expect("known run")))
                .collect::<Vec<_>>();
            if vertices.len() == 1 {
                draw_marker(ui.painter(), vertices[0], color, colors.surface);
            } else {
                let last = *vertices.last().expect("nonempty run");
                if dashed {
                    dashed_line(ui.painter(), &vertices, Stroke::new(2.0, color));
                } else {
                    ui.painter().line(vertices, Stroke::new(2.0, color));
                }
                if run.end == series.len() {
                    draw_marker(ui.painter(), last, color, colors.surface);
                }
            }
        }
    }

    if let Some(pointer) = response.hover_pos() {
        let left = rect.left() + 3.0;
        let plot_width = (rect.width() - 6.0).max(1.0);
        let ratio = ((pointer.x - left) / plot_width).clamp(0.0, 1.0);
        let index = (ratio * (points.len() - 1) as f32).round() as usize;
        let point = points[index];
        let x = sample_x(rect, index, points.len());
        ui.painter().line_segment(
            [
                Pos2::new(x, rect.top() + 4.0),
                Pos2::new(x, rect.bottom() - 5.0),
            ],
            Stroke::new(1.0, colors.axis),
        );
        for (value, color) in [(point.down, colors.down), (point.up, colors.up)] {
            if let Some(value) = known_value(value) {
                let center = position(index, value);
                draw_marker(ui.painter(), center, color, colors.surface);
            }
        }
        let samples_ago = points.len() - 1 - index;
        response
            .clone()
            .on_hover_text(hover_text(point, samples_ago));
    }
    response
}

fn known_value(value: Option<f32>) -> Option<f32> {
    value.filter(|value| value.is_finite())
}

fn chart_peak(points: &[TrafficPoint]) -> f32 {
    points
        .iter()
        .filter_map(|point| known_value(point.up))
        .chain(points.iter().filter_map(|point| known_value(point.down)))
        .fold(1.0, f32::max)
}

/// Split a series into contiguous known runs so no line crosses an unknown slot.
fn known_runs(values: &[Option<f32>]) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut start = None;
    for (index, value) in values.iter().enumerate() {
        match (start, value.is_some()) {
            (None, true) => start = Some(index),
            (Some(run_start), false) => {
                runs.push(run_start..index);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(run_start) = start {
        runs.push(run_start..values.len());
    }
    runs
}

fn draw_marker(painter: &egui::Painter, center: Pos2, color: Color32, surface: Color32) {
    painter.circle_filled(center, 6.0, surface);
    painter.circle_filled(center, 4.0, color);
}

fn hover_text(point: TrafficPoint, samples_ago: usize) -> String {
    format!(
        "{samples_ago} 个采样前\n↓ 下载 {}\n↑ 上传 {}",
        format_optional_bytes_per_second(point.down),
        format_optional_bytes_per_second(point.up)
    )
}

fn sample_x(rect: Rect, index: usize, count: usize) -> f32 {
    debug_assert!(count > 0 && index < count);
    let left = rect.left() + 3.0;
    let right = rect.right() - 3.0;
    let ratio = if count <= 1 {
        1.0
    } else {
        index as f32 / (count - 1) as f32
    };
    left + ratio * (right - left).max(1.0)
}

fn sample_position(rect: Rect, index: usize, count: usize, value: f32, peak: f32) -> Pos2 {
    debug_assert!(count > 0 && index < count);
    let top = rect.top() + 4.0;
    let bottom = rect.bottom() - 5.0;
    let normalized = if value.is_finite() {
        (value.max(0.0) / peak.max(f32::MIN_POSITIVE))
            .sqrt()
            .clamp(0.0, 1.0)
    } else {
        0.0
    };
    Pos2::new(
        sample_x(rect, index, count),
        bottom - normalized * (bottom - top).max(1.0),
    )
}

fn dashed_line(painter: &egui::Painter, vertices: &[Pos2], stroke: Stroke) {
    let draw_segment = |from: Pos2, to: Pos2| {
        let length = (to - from).length();
        if length < 0.001 {
            return;
        }
        let direction = (to - from) / length;
        let mut offset = 0.0;
        while offset < length {
            let end = (offset + 6.0).min(length);
            painter.line_segment([from + direction * offset, from + direction * end], stroke);
            offset += 10.0;
        }
    };
    for pair in vertices.windows(2) {
        draw_segment(pair[0], pair[1]);
    }
}

pub fn data_table(ui: &mut egui::Ui, points: &[TrafficPoint]) {
    if points.is_empty() {
        ui.label("暂无采样数据");
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("traffic-history-table")
        .max_height(220.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new("traffic-history-grid")
                .striped(true)
                .num_columns(3)
                .show(ui, |ui| {
                    ui.label("采样");
                    ui.label("下载");
                    ui.label("上传");
                    ui.end_row();
                    for (index, point) in points.iter().enumerate().rev() {
                        ui.label(format!("#{}", index + 1));
                        ui.label(format_optional_bytes_per_second(point.down));
                        ui.label(format_optional_bytes_per_second(point.up));
                        ui.end_row();
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_geometry_stays_in_bounds() {
        let rect = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(200.0, 80.0));
        for index in 0..4 {
            for value in [0.0, 1.0, 100.0, f32::NAN, f32::INFINITY] {
                let point = sample_position(rect, index, 4, value, 100.0);
                assert!(rect.contains(point), "{point:?} is outside {rect:?}");
            }
        }
    }

    #[test]
    fn single_zero_sample_sits_at_baseline_on_the_right() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 80.0));
        let point = sample_position(rect, 0, 1, 0.0, 100.0);
        assert_eq!(point.x, rect.right() - 3.0);
        assert_eq!(point.y, rect.bottom() - 5.0);
    }

    #[test]
    fn peak_reaches_the_top_without_overflowing() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 80.0));
        let point = sample_position(rect, 0, 1, 100.0, 100.0);
        assert_eq!(point.y, rect.top() + 4.0);
    }

    #[test]
    fn unknown_samples_split_known_runs() {
        let values = [Some(1.0), Some(2.0), None, Some(3.0), None, None, Some(4.0)];
        assert_eq!(known_runs(&values), vec![0..2, 3..4, 6..7]);
    }

    #[test]
    fn all_unknown_samples_have_no_known_runs() {
        assert!(known_runs(&[None, None, None]).is_empty());
    }

    #[test]
    fn isolated_known_sample_forms_a_one_sample_run() {
        assert_eq!(known_runs(&[None, Some(2.0), None]), vec![1..2]);
    }

    #[test]
    fn hover_text_reports_unknown_rates_as_text() {
        let text = hover_text(
            TrafficPoint {
                up: None,
                down: Some(0.0),
            },
            2,
        );
        assert_eq!(text, "2 个采样前\n↓ 下载 0.00 B/s\n↑ 上传 未知");
    }

    #[test]
    fn both_unknown_rates_remain_visible_as_text() {
        let text = hover_text(
            TrafficPoint {
                up: None,
                down: None,
            },
            0,
        );
        assert_eq!(text, "0 个采样前\n↓ 下载 未知\n↑ 上传 未知");
    }

    #[test]
    fn chart_peak_uses_known_values_and_ignores_non_finite_values() {
        let points = [
            TrafficPoint {
                up: Some(10.0),
                down: None,
            },
            TrafficPoint {
                up: None,
                down: Some(4.0),
            },
            TrafficPoint {
                up: Some(f32::NAN),
                down: Some(f32::INFINITY),
            },
        ];
        assert_eq!(chart_peak(&points), 10.0);
        assert_eq!(
            chart_peak(&[TrafficPoint {
                up: None,
                down: None,
            }]),
            1.0
        );
    }

    #[test]
    fn unknown_samples_do_not_reuse_the_previous_sample_position() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 80.0));
        let left = sample_x(rect, 0, 3);
        let gap = sample_x(rect, 1, 3);
        let right = sample_x(rect, 2, 3);
        assert!(left < gap && gap < right);
        assert_eq!(gap - left, right - gap);
    }
}
