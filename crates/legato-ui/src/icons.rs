use std::f32::consts::{PI, TAU};

use crate::paint::{Color, Painter, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
	Queue,
	Library,
	Folder,
	Locate,
	Cloud,
	Settings,
	Plus,
	ChevronRight,
	Refresh,
	MusicNote,
	CClef,
	FileAudio,
	Play,
	Pause,
	Previous,
	Next,
	Shuffle,
	Repeat,
	RepeatOne,
	PauseAfterCurrent,
	Volume,
	VolumeMute,
	Close,
	More,
	MoreVertical,
	Check,
	ArrowLeft,
	ArrowRight,
	Warning,
	Drag,
	ListPlus,
	PlayNext,
	Edit,
	Trash,
	Wifi,
	Disk,
	Speaker,
	Info,
	Coffee,
}

const C_CLEF_BODY: [(f32, f32); 76] = [
	(-0.2191, -0.4400), (-0.1696, -0.4400), (-0.1696, -0.0062), (-0.0943, -0.0787),
	(-0.0718, -0.1229), (-0.0657, -0.1635), (-0.0157, -0.1635), (0.0192, -0.1094),
	(0.0743, -0.0916), (0.1323, -0.1090), (0.1652, -0.1592), (0.1742, -0.2253),
	(0.1678, -0.2841), (0.1428, -0.3362), (0.1055, -0.3682), (0.0625, -0.3810),
	(0.0752, -0.3113), (0.0608, -0.2825), (0.0321, -0.2586), (-0.0288, -0.2495),
	(-0.0766, -0.2764), (-0.0934, -0.3088), (-0.0946, -0.3467), (-0.0793, -0.3825),
	(-0.0511, -0.4105), (0.0315, -0.4392), (0.1224, -0.4287), (0.1923, -0.3883),
	(0.2445, -0.3136), (0.2589, -0.2473), (0.2543, -0.1824), (0.2360, -0.1247),
	(0.2019, -0.0788), (0.1501, -0.0476), (0.0711, -0.0366), (0.0130, -0.0495),
	(-0.0275, -0.0826), (-0.0584, -0.0326), (-0.0932, -0.0006), (-0.0584, 0.0323),
	(-0.0275, 0.0826), (0.0286, 0.0438), (0.1062, 0.0383), (0.1756, 0.0644),
	(0.2312, 0.1246), (0.2574, 0.2069), (0.2495, 0.3003), (0.2032, 0.3790),
	(0.1369, 0.4237), (0.0501, 0.4400), (-0.0202, 0.4266), (-0.0789, 0.3825),
	(-0.0959, 0.3249), (-0.0856, 0.2891), (-0.0650, 0.2655), (-0.0346, 0.2508),
	(0.0061, 0.2494), (0.0457, 0.2674), (0.0718, 0.3011), (0.0766, 0.3361),
	(0.0625, 0.3810), (0.1205, 0.3596), (0.1566, 0.3159), (0.1727, 0.2591),
	(0.1692, 0.1861), (0.1465, 0.1321), (0.1084, 0.0990), (0.0558, 0.0932),
	(0.0105, 0.1167), (-0.0157, 0.1635), (-0.0657, 0.1635), (-0.0718, 0.1231),
	(-0.0942, 0.0792), (-0.1696, 0.0056), (-0.1696, 0.4400), (-0.2191, 0.4400),
];

const C_CLEF_BAR: [(f32, f32); 4] = [
	(-0.4191, -0.4400), (-0.2871, -0.4400), (-0.2871, 0.4400), (-0.4191, 0.4400),
];

/// Draws a vector icon centered at (cx, cy) inside an s by s box.
pub fn draw(painter: &mut Painter, cx: f32, cy: f32, icon: Icon, s: f32, color: Color) {
	let w = (s * 0.105).clamp(1.35, 2.4);
	let at = |nx: f32, ny: f32| -> (f32, f32) { (cx + nx * s, cy + ny * s) };
	match icon {
		Icon::Queue => {
			for index in 0..3 {
				let y = -0.26 + index as f32 * 0.26;
				painter.line(cx - 0.34 * s, cy + y * s, cx + 0.30 * s, cy + y * s, w, color);
			}
			painter.triangle(at(0.38, -0.36), at(0.38, -0.01), at(0.62, -0.185), color);
		}
		Icon::Library => {
			for row in 0..2 {
				for column in 0..2 {
					let x = cx + (-0.34 + column as f32 * 0.38) * s;
					let y = cy + (-0.34 + row as f32 * 0.38) * s;
					painter.rounded_rect(Rect::new(x, y, s * 0.30, s * 0.30), s * 0.06, color);
				}
			}
		}
		Icon::Folder => {
			let points = [
				at(-0.44, -0.28),
				at(-0.06, -0.28),
				at(0.04, -0.16),
				at(0.44, -0.16),
				at(0.44, 0.34),
				at(-0.44, 0.34),
			];
			painter.polyline(&points, w, color, true);
		}
		Icon::Locate => {
			let ring: Vec<(f32, f32)> = (0..=16).map(|step| {
				let angle = TAU * step as f32 / 16.0;
				(cx + angle.cos() * 0.23 * s, cy + angle.sin() * 0.23 * s)
			}).collect();
			painter.polyline(&ring, w, color, true);
			painter.circle(cx, cy, 0.065 * s, color);
			for (dx, dy) in [(1.0_f32, 0.0_f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
				painter.line(
					cx + dx * 0.31 * s,
					cy + dy * 0.31 * s,
					cx + dx * 0.45 * s,
					cy + dy * 0.45 * s,
					w,
					color,
				);
			}
		}
		Icon::Cloud => {
			let points_cloud = [
				at(-0.38, 0.25),
				at(-0.38, 0.17),
				at(-0.27, 0.04),
				at(-0.12, 0.0),
				at(-0.02, -0.13),
				at(0.15, -0.23),
				at(0.31, -0.15),
				at(0.38, -0.02),
				at(0.46, 0.14),
				at(0.42, 0.25),
			];
			painter.polyline(&points_cloud, w, color, false);
			painter.line(cx - 0.38 * s, cy + 0.25 * s, cx + 0.42 * s, cy + 0.25 * s, w, color);
		}
		Icon::Settings => {
			let outer = 0.30 * s;
			let inner = 0.13 * s;
			let ring: Vec<(f32, f32)> = (0..=20).map(|step| {
				let angle = TAU * step as f32 / 20.0;
				(cx + angle.cos() * outer, cy + angle.sin() * outer)
			}).collect();
			painter.polyline(&ring, w, color, true);
			let center_ring: Vec<(f32, f32)> = (0..=16).map(|step| {
				let angle = TAU * step as f32 / 16.0;
				(cx + angle.cos() * inner, cy + angle.sin() * inner)
			}).collect();
			painter.polyline(&center_ring, w, color, true);
			for tooth in 0..8 {
				let angle = TAU * tooth as f32 / 8.0 + PI / 8.0;
				let (dx, dy) = (angle.cos(), angle.sin());
				painter.line(
					cx + dx * 0.30 * s,
					cy + dy * 0.30 * s,
					cx + dx * 0.43 * s,
					cy + dy * 0.43 * s,
					w * 1.15,
					color,
				);
			}
		}
		Icon::Plus => {
			painter.line(cx - 0.32 * s, cy, cx + 0.32 * s, cy, w, color);
			painter.line(cx, cy - 0.32 * s, cx, cy + 0.32 * s, w, color);
		}
		Icon::ChevronRight => {
			painter.polyline(&[at(-0.18, -0.30), at(0.14, 0.0), at(-0.18, 0.30)], w, color, false);
		}
		Icon::Refresh => {
			let radius = 0.28 * s;
			let arc: Vec<(f32, f32)> = (0..=18).map(|step| {
				let angle = -PI * 0.35 + TAU * 0.82 * step as f32 / 18.0;
				(cx + angle.cos() * radius, cy + angle.sin() * radius)
			}).collect();
			painter.polyline(&arc, w, color, false);
			let end = arc[arc.len() - 1];
			painter.triangle(
				(end.0 + 0.02 * s, end.1 + 0.02 * s),
				(end.0 - 0.18 * s, end.1 + 0.02 * s),
				(end.0 - 0.06 * s, end.1 + 0.16 * s),
				color,
			);
		}
		Icon::MusicNote => {
			painter.circle(cx - 0.18 * s, cy + 0.26 * s, 0.14 * s, color);
			painter.circle(cx + 0.26 * s, cy + 0.16 * s, 0.14 * s, color);
			painter.line(cx - 0.045 * s, cy + 0.25 * s, cx - 0.045 * s, cy - 0.34 * s, w, color);
			painter.line(cx + 0.395 * s, cy + 0.15 * s, cx + 0.395 * s, cy - 0.43 * s, w, color);
			painter.line(
				cx - 0.045 * s,
				cy - 0.34 * s,
				cx + 0.395 * s,
				cy - 0.43 * s,
				w * 1.25,
				color,
			);
		}
		Icon::CClef => {
			let body: Vec<(f32, f32)> = (
				C_CLEF_BODY
				. iter()
				. map(|(x, y)| at(*x, *y))
				. collect()
			);
			let bar: Vec<(f32, f32)> = (
				C_CLEF_BAR
				. iter()
				. map(|(x, y)| at(*x, *y))
				. collect()
			);
			painter.fill_polygon(&body, color);
			painter.fill_polygon(&bar, color);
		}
		Icon::FileAudio => {
			painter.rounded_rect(
				Rect::new(cx - 0.33 * s, cy - 0.40 * s, 0.66 * s, 0.80 * s),
				0.10 * s,
				color.with_alpha(color.a * 0.0),
			);
			painter.polyline(
				&[at(
					-0.30,
					-0.38,
				), at(
					0.30,
					-0.38,
				), at(
					0.34,
					-0.34,
				), at(
					0.34,
					0.34,
				), at(0.30, 0.38), at(-0.30, 0.38), at(-0.34, 0.34), at(-0.34, -0.34)],
				w,
				color,
				true,
			);
			painter.triangle(at(-0.10, -0.15), at(-0.10, 0.15), at(0.17, 0.0), color);
		}
		Icon::Play => {
			painter.triangle(at(-0.26, -0.38), at(-0.26, 0.38), at(0.40, 0.0), color);
		}
		Icon::Pause => {
			painter.rounded_rect(
				Rect::new(cx - 0.29 * s, cy - 0.38 * s, 0.20 * s, 0.76 * s),
				0.045 * s,
				color,
			);
			painter.rounded_rect(
				Rect::new(cx + 0.09 * s, cy - 0.38 * s, 0.20 * s, 0.76 * s),
				0.045 * s,
				color,
			);
		}
		Icon::Previous => {
			painter.rounded_rect(
				Rect::new(cx - 0.36 * s, cy - 0.30 * s, 0.11 * s, 0.60 * s),
				0.03 * s,
				color,
			);
			painter.triangle(at(0.34, -0.34), at(0.34, 0.34), at(-0.22, 0.0), color);
		}
		Icon::Next => {
			painter.rounded_rect(
				Rect::new(cx + 0.25 * s, cy - 0.30 * s, 0.11 * s, 0.60 * s),
				0.03 * s,
				color,
			);
			painter.triangle(at(-0.34, -0.34), at(-0.34, 0.34), at(0.22, 0.0), color);
		}
		Icon::Shuffle => {
			painter.polyline(
				&[at(-0.42, -0.24), at(-0.18, -0.24), at(0.20, 0.24), at(0.42, 0.24)],
				w,
				color,
				false,
			);
			painter.polyline(
				&[at(-0.42, 0.24), at(-0.18, 0.24), at(0.20, -0.24), at(0.42, -0.24)],
				w,
				color,
				false,
			);
			painter.polyline(&[at(0.25, -0.36), at(0.42, -0.24), at(0.25, -0.12)], w, color, false);
			painter.polyline(&[at(0.25, 0.12), at(0.42, 0.24), at(0.25, 0.36)], w, color, false);
		}
		Icon::Repeat => {
			painter.polyline(
				&[at(-0.26, -0.25), at(0.24, -0.25), at(0.36, -0.13), at(0.36, 0.08)],
				w,
				color,
				false,
			);
			painter.polyline(
				&[at(-0.22, -0.37), at(-0.36, -0.25), at(-0.22, -0.13)],
				w,
				color,
				false,
			);
			painter.polyline(
				&[at(0.26, 0.25), at(-0.24, 0.25), at(-0.36, 0.13), at(-0.36, -0.08)],
				w,
				color,
				false,
			);
			painter.polyline(&[at(0.22, 0.37), at(0.36, 0.25), at(0.22, 0.13)], w, color, false);
		}
		Icon::RepeatOne => {
			draw(painter, cx, cy, Icon::Repeat, s, color);
			painter.rounded_rect(
				Rect::new(cx - 0.07 * s, cy - 0.02 * s, 0.12 * s, 0.22 * s),
				0.05 * s,
				Color::hex(0x1c1c1f),
			);
			painter.line(cx - 0.02 * s, cy - 0.13 * s, cx + 0.0 * s, cy - 0.16 * s, w, color);
			painter.line(cx, cy - 0.16 * s, cx, cy + 0.15 * s, w, color);
			painter.line(cx - 0.06 * s, cy + 0.15 * s, cx + 0.07 * s, cy + 0.15 * s, w, color);
		}
		Icon::PauseAfterCurrent => {
			draw(painter, cx, cy, Icon::Repeat, s, color);
			painter.rounded_rect(
				Rect::new(cx - 0.16 * s, cy - 0.17 * s, 0.32 * s, 0.34 * s),
				0.08 * s,
				Color::hex(0x1c1c1f),
			);
			let bar_width = 0.075 * s;
			let bar_height = 0.24 * s;
			let gap = 0.07 * s;
			painter.rounded_rect(
				Rect::new(cx - gap * 0.5 - bar_width, cy - bar_height * 0.5, bar_width, bar_height),
				0.03 * s,
				color,
			);
			painter.rounded_rect(
				Rect::new(cx + gap * 0.5, cy - bar_height * 0.5, bar_width, bar_height),
				0.03 * s,
				color,
			);
		}
		Icon::Volume | Icon::VolumeMute => {
			painter.triangle(at(-0.44, -0.14), at(-0.44, 0.14), at(-0.26, 0.14), color);
			painter.triangle(at(-0.44, -0.14), at(-0.26, 0.14), at(-0.26, -0.14), color);
			painter.triangle(at(-0.28, -0.14), at(-0.28, 0.14), at(-0.08, 0.32), color);
			painter.triangle(at(-0.28, -0.14), at(-0.08, 0.32), at(-0.08, -0.32), color);
			if icon == Icon::Volume {
				for radius in [0.16_f32, 0.31] {
					let arc: Vec<(f32, f32)> = (0..=7).map(|step| {
						let angle = -PI * 0.27 + PI * 0.54 * step as f32 / 7.0;
						(cx + (0.06 + angle.cos() * radius) * s, cy + angle.sin() * radius * s)
					}).collect();
					painter.polyline(&arc, w, color, false);
				}
			} else {
				painter.line(cx + 0.12 * s, cy - 0.12 * s, cx + 0.38 * s, cy + 0.12 * s, w, color);
				painter.line(cx + 0.38 * s, cy - 0.12 * s, cx + 0.12 * s, cy + 0.12 * s, w, color);
			}
		}
		Icon::Close => {
			painter.line(cx - 0.28 * s, cy - 0.28 * s, cx + 0.28 * s, cy + 0.28 * s, w, color);
			painter.line(cx + 0.28 * s, cy - 0.28 * s, cx - 0.28 * s, cy + 0.28 * s, w, color);
		}
		Icon::More => {
			for offset in [-0.26_f32, 0.0, 0.26] {
				painter.circle(cx + offset * s, cy, 0.075 * s, color);
			}
		}
		Icon::MoreVertical => {
			for offset in [-0.26_f32, 0.0, 0.26] {
				painter.circle(cx, cy + offset * s, 0.075 * s, color);
			}
		}
		Icon::Check => {
			painter.polyline(
				&[at(-0.32, 0.02), at(-0.08, 0.26), at(0.34, -0.24)],
				w * 1.1,
				color,
				false,
			);
		}
		Icon::ArrowLeft => {
			painter.line(cx - 0.32 * s, cy, cx + 0.32 * s, cy, w, color);
			painter.polyline(&[at(-0.14, -0.22), at(-0.34, 0.0), at(-0.14, 0.22)], w, color, false);
		}
		Icon::ArrowRight => {
			painter.line(cx - 0.32 * s, cy, cx + 0.32 * s, cy, w, color);
			painter.polyline(&[at(0.14, -0.22), at(0.34, 0.0), at(0.14, 0.22)], w, color, false);
		}
		Icon::Warning => {
			painter.polyline(&[at(0.0, -0.38), at(0.42, 0.34), at(-0.42, 0.34)], w, color, true);
			painter.line(cx, cy - 0.12 * s, cx, cy + 0.10 * s, w, color);
			painter.circle(cx, cy + 0.22 * s, 0.045 * s, color);
		}
		Icon::Drag => {
			for row in 0..3 {
				for column in 0..2 {
					let x = cx + (-0.12 + column as f32 * 0.24) * s;
					let y = cy + (-0.26 + row as f32 * 0.26) * s;
					painter.circle(x, y, 0.065 * s, color);
				}
			}
		}
		Icon::ListPlus => {
			painter.line(cx - 0.38 * s, cy - 0.26 * s, cx + 0.16 * s, cy - 0.26 * s, w, color);
			painter.line(cx - 0.38 * s, cy, cx + 0.06 * s, cy, w, color);
			painter.line(cx - 0.38 * s, cy + 0.26 * s, cx - 0.04 * s, cy + 0.26 * s, w, color);
			painter.line(cx + 0.26 * s, cy - 0.02 * s, cx + 0.26 * s, cy + 0.34 * s, w, color);
			painter.line(cx + 0.08 * s, cy + 0.16 * s, cx + 0.44 * s, cy + 0.16 * s, w, color);
		}
		Icon::PlayNext => {
			painter.line(cx - 0.38 * s, cy - 0.26 * s, cx + 0.14 * s, cy - 0.26 * s, w, color);
			painter.line(cx - 0.38 * s, cy, cx + 0.02 * s, cy, w, color);
			painter.line(cx - 0.38 * s, cy + 0.26 * s, cx - 0.08 * s, cy + 0.26 * s, w, color);
			painter.triangle(at(0.16, 0.03), at(0.16, 0.40), at(0.42, 0.215), color);
		}
		Icon::Edit => {
			painter.polyline(&[at(-0.34, -0.34), at(-0.34, 0.32), at(0.34, 0.32)], w, color, false);
			painter.line(
				cx - 0.12 * s,
				cy + 0.20 * s,
				cx + 0.30 * s,
				cy - 0.22 * s,
				w * 1.2,
				color,
			);
			painter.triangle(at(-0.26, 0.02), at(-0.18, 0.26), at(-0.02, 0.10), color);
			painter.triangle(at(0.22, -0.36), at(0.36, -0.22), at(0.42, -0.28), color);
		}
		Icon::Trash => {
			painter.line(cx - 0.36 * s, cy - 0.26 * s, cx + 0.36 * s, cy - 0.26 * s, w, color);
			painter.polyline(
				&[at(-0.12, -0.26), at(-0.08, -0.38), at(0.08, -0.38), at(0.12, -0.26)],
				w,
				color,
				false,
			);
			painter.polyline(
				&[at(-0.26, -0.26), at(-0.22, 0.34), at(0.22, 0.34), at(0.26, -0.26)],
				w,
				color,
				false,
			);
			painter.line(
				cx - 0.08 * s,
				cy - 0.08 * s,
				cx - 0.06 * s,
				cy + 0.20 * s,
				w * 0.8,
				color,
			);
			painter.line(
				cx + 0.08 * s,
				cy - 0.08 * s,
				cx + 0.06 * s,
				cy + 0.20 * s,
				w * 0.8,
				color,
			);
		}
		Icon::Wifi => {
			for radius in [0.18_f32, 0.34, 0.50] {
				let arc: Vec<(f32, f32)> = (0..=10).map(|step| {
					let angle = -PI * 0.75 + PI * 0.5 * step as f32 / 10.0;
					(cx + angle.cos() * radius * s, cy + 0.26 * s + angle.sin() * radius * s)
				}).collect();
				painter.polyline(&arc, w, color, false);
			}
			painter.circle(cx, cy + 0.30 * s, 0.075 * s, color);
		}
		Icon::Disk => {
			painter.rounded_rect(
				Rect::new(cx - 0.38 * s, cy - 0.34 * s, 0.76 * s, 0.68 * s),
				0.10 * s,
				color,
			);
			let inner = Rect::new(cx - 0.30 * s, cy - 0.26 * s, 0.60 * s, 0.52 * s);
			painter.rounded_rect(inner, 0.06 * s, Color::hex(0x1c1c1f));
			painter.circle(cx, cy, 0.14 * s, color);
			painter.circle(cx, cy, 0.055 * s, Color::hex(0x1c1c1f));
		}
		Icon::Speaker => {
			painter.polyline(
				&[at(
					-0.36,
					-0.18,
				), at(
					-0.36,
					0.18,
				), at(0.12, 0.18), at(0.40, 0.36), at(0.40, -0.36), at(0.12, -0.18)],
				w,
				color,
				true,
			);
			painter.circle(cx - 0.10 * s, cy, 0.065 * s, color);
			painter.circle(cx + 0.16 * s, cy, 0.065 * s, color);
		}
		Icon::Info => {
			let ring: Vec<(f32, f32)> = (0..=20).map(|step| {
				let angle = TAU * step as f32 / 20.0;
				(cx + angle.cos() * 0.36 * s, cy + angle.sin() * 0.36 * s)
			}).collect();
			painter.polyline(&ring, w, color, true);
			painter.circle(cx, cy - 0.16 * s, 0.05 * s, color);
			painter.line(cx, cy - 0.03 * s, cx, cy + 0.20 * s, w, color);
		}
		Icon::Coffee => {
			painter.polyline(
				&[
					at(-0.32, -0.18),
					at(0.22, -0.18),
					at(0.18, 0.12),
					at(0.10, 0.24),
					at(-0.20, 0.24),
					at(-0.28, 0.12),
				],
				w,
				color,
				true,
			);
			painter.polyline(
				&[
					at(0.22, -0.08),
					at(0.38, -0.06),
					at(0.42, 0.06),
					at(0.34, 0.16),
					at(0.19, 0.14),
				],
				w,
				color,
				false,
			);
			painter.line(
				cx - 0.36 * s,
				cy + 0.36 * s,
				cx + 0.32 * s,
				cy + 0.36 * s,
				w,
				color,
			);
			painter.polyline(
				&[
					at(-0.14, -0.27),
					at(-0.07, -0.32),
					at(-0.14, -0.37),
					at(-0.07, -0.42),
				],
				w * 0.85,
				color,
				false,
			);
			painter.polyline(
				&[
					at(0.04, -0.27),
					at(0.11, -0.32),
					at(0.04, -0.37),
					at(0.11, -0.42),
				],
				w * 0.85,
				color,
				false,
			);
		}
	}
}
