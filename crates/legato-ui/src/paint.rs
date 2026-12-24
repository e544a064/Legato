use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap};
use glyphon::{
	Cache,
	Color as GlyphonColor,
	Resolution,
	TextArea,
	TextAtlas,
	TextBounds,
	TextRenderer,
	Viewport,
};
use lyon::math::point;
use lyon::path::Path;
use lyon::tessellation::{
	BuffersBuilder,
	FillOptions,
	FillTessellator,
	FillVertex,
	LineCap,
	LineJoin,
	StrokeOptions,
	StrokeTessellator,
	StrokeVertex,
	VertexBuffers,
};

const MAX_TEXT_WIDTH: f32 = 1_000_000.0;
const ROUNDED_RECT_PERIMETER_MAX: usize = 4 * 13;
const SAMPLE_COUNT: u32 = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
	pub x: f32,
	pub y: f32,
	pub w: f32,
	pub h: f32,
}

impl Rect {
	pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
		Self { x, y, w, h }
	}

	pub fn right(&self) -> f32 {
		self.x + self.w
	}

	pub fn bottom(&self) -> f32 {
		self.y + self.h
	}

	pub fn contains(&self, x: f32, y: f32) -> bool {
		x >= self.x && y >= self.y && x <= self.right() && y <= self.bottom()
	}

	pub fn inset(&self, by: f32) -> Self {
		Self::new(
			self.x + by,
			self.y + by,
			(self.w - by * 2.0).max(0.0),
			(self.h - by * 2.0).max(0.0),
		)
	}

	pub fn inset_xy(&self, x_by: f32, y_by: f32) -> Self {
		Self::new(
			self.x + x_by,
			self.y + y_by,
			(self.w - x_by * 2.0).max(0.0),
			(self.h - y_by * 2.0).max(0.0),
		)
	}

	pub fn intersect(&self, other: &Rect) -> Rect {
		let x = self.x.max(other.x);
		let y = self.y.max(other.y);
		let right = self.right().min(other.right());
		let bottom = self.bottom().min(other.bottom());
		Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
	}

	pub fn clamp_within(&self, width: f32, height: f32) -> Rect {
		let x = self.x.min((width - self.w).max(0.0)).max(0.0);
		let y = self.y.min((height - self.h).max(0.0)).max(0.0);
		Rect::new(x, y, self.w.min(width), self.h.min(height))
	}
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
	pub r: f32,
	pub g: f32,
	pub b: f32,
	pub a: f32,
}

impl Color {
	pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
		Self {
			r: r as f32 / 255.0,
			g: g as f32 / 255.0,
			b: b as f32 / 255.0,
			a: 1.0,
		}
	}

	pub const fn hex(value: u32) -> Self {
		Self::rgb(((value >> 16) & 0xff) as u8, ((value >> 8) & 0xff) as u8, (value & 0xff) as u8)
	}

	pub const fn alpha(value: u32, alpha: f32) -> Self {
		let mut color = Self::hex(value);
		color.a = alpha;
		color
	}

	pub const fn with_alpha(self, alpha: f32) -> Self {
		Self {
			r: self.r,
			g: self.g,
			b: self.b,
			a: alpha,
		}
	}

	pub fn mix(self, other: Color, amount: f32) -> Color {
		let t = amount.clamp(0.0, 1.0);
		Color {
			r: self.r + (other.r - self.r) * t,
			g: self.g + (other.g - self.g) * t,
			b: self.b + (other.b - self.b) * t,
			a: self.a + (other.a - self.a) * t,
		}
	}

	pub fn array(self) -> [f32; 4] {
		[self.r, self.g, self.b, self.a]
	}

	fn byte_channels(self) -> (u8, u8, u8, u8) {
		(
			(self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
			(self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
			(self.b.clamp(0.0, 1.0) * 255.0).round() as u8,
			(self.a.clamp(0.0, 1.0) * 255.0).round() as u8,
		)
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
	Left,
	Center,
	Right,
}

#[derive(Clone, Copy, Debug)]
pub struct TextStyle {
	pub size: f32,
	pub weight: u16,
	pub color: Color,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
	pos: [f32; 2],
	color: [f32; 4],
	clip: [f32; 4],
}

struct TextDraw {
	buffer_index: usize,
	left: f32,
	top: f32,
	scale: f32,
	bounds: TextBounds,
	color: GlyphonColor,
	layer: TextLayer,
}

#[derive(Clone, Copy, Debug)]
struct Layer {
	offset_x: f32,
	offset_y: f32,
	scale: f32,
	pivot_x: f32,
	pivot_y: f32,
	alpha: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextLayer {
	Base,
	Overlay,
}

impl TextLayer {
	fn index(self) -> usize {
		match self {
			TextLayer::Base => 0,
			TextLayer::Overlay => 1,
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShapeLayer {
	Base,
	Foreground,
	Overlay,
}

impl ShapeLayer {
	const ALL: [Self; 3] = [Self::Base, Self::Foreground, Self::Overlay];

	fn index(self) -> usize {
		match self {
			ShapeLayer::Base => 0,
			ShapeLayer::Foreground => 1,
			ShapeLayer::Overlay => 2,
		}
	}
}

/// Returns the horizontal pieces of `line` that remain visible inside `clip`
/// after opaque overlay rectangles are removed.
fn visible_text_spans(clip: Rect, line: Rect, occluders: &[Rect]) -> Vec<(f32, f32)> {
	let left = clip.x.max(line.x);
	let right = clip.right().min(line.right());
	if right - left <= 0.25 {
		return Vec::new();
	}
	let mut spans = vec![(left, right)];
	for occluder in occluders {
		if occluder.bottom() <= line.y || occluder.y >= line.bottom() {
			continue;
		}
		let cut_left = occluder.x.max(left);
		let cut_right = occluder.right().min(right);
		if cut_right <= cut_left {
			continue;
		}
		let mut next = Vec::with_capacity(spans.len() + 1);
		for (span_left, span_right) in spans {
			if cut_right <= span_left || cut_left >= span_right {
				next.push((span_left, span_right));
				continue;
			}
			if cut_left > span_left {
				next.push((span_left, cut_left.min(span_right)));
			}
			if cut_right < span_right {
				next.push((cut_right.max(span_left), span_right));
			}
		}
		spans = next;
	}
	spans.into_iter().filter(|(start, end)| *end - *start > 0.5).collect()
}

const SHADER: &str = r#"
struct Uniforms {
	viewport: vec4<f32>,
};

@group(0) @binding(0) var<uniform> uniforms: Uniforms;

struct VertexInput {
	@location(0) pos: vec2<f32>,
	@location(1) color: vec4<f32>,
	@location(2) clip: vec4<f32>,
};

struct VertexOutput {
	@builtin(position) position: vec4<f32>,
	@location(0) color: vec4<f32>,
	@location(1) clip: vec4<f32>,
	@location(2) logical: vec2<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
	var output: VertexOutput;
	let viewport = uniforms.viewport.xy;
	let ndc_x = (input.pos.x / viewport.x) * 2.0 - 1.0;
	let ndc_y = 1.0 - (input.pos.y / viewport.y) * 2.0;
	output.position = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
	output.color = input.color;
	output.clip = input.clip;
	output.logical = input.pos;
	return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
	if (
		input.logical.x < input.clip.x
		|| input.logical.y < input.clip.y
		|| input.logical.x > input.clip.z
		|| input.logical.y > input.clip.w
	) {
		discard;
	}
	return input.color;
}
"#;

pub struct Painter {
	format: wgpu::TextureFormat,
	pipeline: wgpu::RenderPipeline,
	uniform_buffer: wgpu::Buffer,
	bind_group: wgpu::BindGroup,
	vertex_buffer: wgpu::Buffer,
	index_buffer: wgpu::Buffer,
	vertex_capacity: u64,
	index_capacity: u64,
	vertices: Vec<Vertex>,
	indices: [Vec<u32>; 3],
	ordered_indices: Vec<u32>,
	index_ranges: [(u32, u32); 3],
	shape_layer: ShapeLayer,
	clip_stack: Vec<Rect>,
	layer_stack: Vec<Layer>,
	viewport_width: f32,
	viewport_height: f32,
	scale: f32,
	physical_width: u32,
	physical_height: u32,
	msaa: Option<(wgpu::TextureView, u32, u32)>,

	font_system: FontSystem,
	swash_cache: SwashCache,
	_cache: Cache,
	atlas: TextAtlas,
	text_renderers: [TextRenderer; 2],
	text_viewport: Viewport,
	text_buffers: Vec<Buffer>,
	text_draws: Vec<TextDraw>,
	text_layer: TextLayer,
	text_occluders: Vec<Rect>,
	measure_cache: HashMap<(String, u32, u16), f32>,
}

impl Painter {
	pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
		let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
			label: Some("legato shapes shader"),
			source: wgpu::ShaderSource::Wgsl(SHADER.into()),
		});
		let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("legato shapes bind group layout"),
			entries: &[wgpu::BindGroupLayoutEntry {
				binding: 0,
				visibility: wgpu::ShaderStages::VERTEX,
				ty: wgpu::BindingType::Buffer {
					ty: wgpu::BufferBindingType::Uniform,
					has_dynamic_offset: false,
					min_binding_size: None,
				},
				count: None,
			}],
		});
		let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("legato shapes uniforms"),
			size: 16,
			usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
			mapped_at_creation: false,
		});
		let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("legato shapes bind group"),
			layout: &bind_group_layout,
			entries: &[wgpu::BindGroupEntry {
				binding: 0,
				resource: uniform_buffer.as_entire_binding(),
			}],
		});
		let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
			label: Some("legato shapes pipeline layout"),
			bind_group_layouts: &[&bind_group_layout],
			push_constant_ranges: &[],
		});
		let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
			label: Some("legato shapes pipeline"),
			layout: Some(&pipeline_layout),
			vertex: wgpu::VertexState {
				module: &shader,
				entry_point: "vs_main",
				compilation_options: wgpu::PipelineCompilationOptions::default(),
				buffers: &[wgpu::VertexBufferLayout {
					array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
					step_mode: wgpu::VertexStepMode::Vertex,
					attributes: &[
						wgpu::VertexAttribute {
							format: wgpu::VertexFormat::Float32x2,
							offset: 0,
							shader_location: 0,
						},
						wgpu::VertexAttribute {
							format: wgpu::VertexFormat::Float32x4,
							offset: 8,
							shader_location: 1,
						},
						wgpu::VertexAttribute {
							format: wgpu::VertexFormat::Float32x4,
							offset: 24,
							shader_location: 2,
						},
					],
				}],
			},
			fragment: Some(wgpu::FragmentState {
				module: &shader,
				entry_point: "fs_main",
				compilation_options: wgpu::PipelineCompilationOptions::default(),
				targets: &[Some(wgpu::ColorTargetState {
					format,
					blend: Some(wgpu::BlendState::ALPHA_BLENDING),
					write_mask: wgpu::ColorWrites::ALL,
				})],
			}),
			primitive: wgpu::PrimitiveState {
				topology: wgpu::PrimitiveTopology::TriangleList,
				strip_index_format: None,
				front_face: wgpu::FrontFace::Ccw,
				cull_mode: None,
				polygon_mode: wgpu::PolygonMode::Fill,
				unclipped_depth: false,
				conservative: false,
			},
			depth_stencil: None,
			multisample: wgpu::MultisampleState {
				count: SAMPLE_COUNT,
				mask: !0,
				alpha_to_coverage_enabled: false,
			},
			multiview: None,
			cache: None,
		});

		let vertex_capacity = 8192_u64;
		let index_capacity = 12288_u64;
		let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("legato shape vertices"),
			size: vertex_capacity,
			usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
			mapped_at_creation: false,
		});
		let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("legato shape indices"),
			size: index_capacity,
			usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
			mapped_at_creation: false,
		});

		let mut font_system = FontSystem::new();
		for bytes in [
			&include_bytes!("../assets/fonts/Inter-Regular.ttf")[..],
			&include_bytes!("../assets/fonts/Inter-Medium.ttf")[..],
			&include_bytes!("../assets/fonts/Inter-SemiBold.ttf")[..],
			&include_bytes!("../assets/fonts/Inter-Bold.ttf")[..],
		] {
			font_system.db_mut().load_font_data(bytes.to_vec());
		}
		font_system.db_mut().set_sans_serif_family("Inter");
		let swash_cache = SwashCache::new();
		let cache = Cache::new(device);
		let text_viewport = Viewport::new(device, &cache);
		let mut atlas = TextAtlas::new(device, queue, &cache, format);
		let text_multisample = || wgpu::MultisampleState {
			count: SAMPLE_COUNT,
			mask: !0,
			alpha_to_coverage_enabled: false,
		};
		let base_text_renderer = TextRenderer::new(
			&mut atlas,
			device,
			text_multisample(),
			None,
		);
		let overlay_text_renderer = TextRenderer::new(
			&mut atlas,
			device,
			text_multisample(),
			None,
		);

		Self {
			format,
			pipeline,
			uniform_buffer,
			bind_group,
			vertex_buffer,
			index_buffer,
			vertex_capacity,
			index_capacity,
			vertices: Vec::new(),
			indices: std::array::from_fn(|_| Vec::new()),
			ordered_indices: Vec::new(),
			index_ranges: [(0, 0); 3],
			shape_layer: ShapeLayer::Base,
			clip_stack: Vec::new(),
			layer_stack: Vec::new(),
			viewport_width: 0.0,
			viewport_height: 0.0,
			scale: 1.0,
			physical_width: 0,
			physical_height: 0,
			msaa: None,
			font_system,
			swash_cache,
			_cache: cache,
			atlas,
			text_renderers: [base_text_renderer, overlay_text_renderer],
			text_viewport,
			text_buffers: Vec::new(),
			text_draws: Vec::new(),
			text_layer: TextLayer::Base,
			text_occluders: Vec::new(),
			measure_cache: HashMap::new(),
		}
	}

	pub fn begin_frame(
		&mut self,
		queue: &wgpu::Queue,
		logical_width: f32,
		logical_height: f32,
		scale: f32,
		physical_width: u32,
		physical_height: u32,
	) {
		self.viewport_width = logical_width;
		self.viewport_height = logical_height;
		self.scale = scale.max(0.25);
		self.physical_width = physical_width;
		self.physical_height = physical_height;
		self.vertices.clear();
		for indices in &mut self.indices {
			indices.clear();
		}
		self.ordered_indices.clear();
		self.index_ranges = [(0, 0); 3];
		self.shape_layer = ShapeLayer::Base;
		self.text_buffers.clear();
		self.text_draws.clear();
		self.text_layer = TextLayer::Base;
		self.text_occluders.clear();
		self.clip_stack.clear();
		self.layer_stack.clear();
		self.text_viewport.update(
			queue,
			Resolution {
				width: physical_width,
				height: physical_height,
			},
		);
		let viewport = [logical_width.max(1.0), logical_height.max(1.0), 0.0, 0.0];
		queue.write_buffer(&self.uniform_buffer, 0, bytemuck::cast_slice(&viewport));
		if self.measure_cache.len() > 4096 {
			self.measure_cache.clear();
		}
	}

	/// Opaque overlay rectangles that base-layer text must not paint over.
	/// Overlay-layer text is exempt and draws normally on top of its panels.
	pub fn set_text_occluders(&mut self, occluders: Vec<Rect>) {
		self.text_occluders.clear();
		self.text_occluders.extend(occluders);
	}

	pub fn set_overlay_layer(&mut self, overlay: bool) {
		if overlay {
			self.text_layer = TextLayer::Overlay;
			self.shape_layer = ShapeLayer::Overlay;
		} else {
			self.text_layer = TextLayer::Base;
			self.shape_layer = ShapeLayer::Base;
		}
	}

	pub fn set_foreground_layer(&mut self, foreground: bool) {
		self.shape_layer = if foreground {
			ShapeLayer::Foreground
		} else if self.text_layer == TextLayer::Overlay {
			ShapeLayer::Overlay
		} else {
			ShapeLayer::Base
		};
	}

	pub fn push_layer(
		&mut self,
		offset_x: f32,
		offset_y: f32,
		scale: f32,
		pivot: (f32, f32),
		alpha: f32,
	) {
		self.layer_stack.push(Layer {
			offset_x,
			offset_y,
			scale,
			pivot_x: pivot.0,
			pivot_y: pivot.1,
			alpha: alpha.clamp(0.0, 1.0),
		});
	}

	pub fn pop_layer(&mut self) {
		self.layer_stack.pop();
	}

	fn transform_point(&self, x: f32, y: f32) -> (f32, f32) {
		let mut x = x;
		let mut y = y;
		for layer in self.layer_stack.iter().rev() {
			x = layer.pivot_x + (x - layer.pivot_x) * layer.scale + layer.offset_x;
			y = layer.pivot_y + (y - layer.pivot_y) * layer.scale + layer.offset_y;
		}
		(x, y)
	}

	fn transform_rect(&self, rect: Rect) -> Rect {
		if self.layer_stack.is_empty() {
			return rect;
		}
		let (x1, y1) = self.transform_point(rect.x, rect.y);
		let (x2, y2) = self.transform_point(rect.right(), rect.bottom());
		Rect::new(
			x1.min(x2),
			y1.min(y2),
			(x1 - x2).abs(),
			(y1 - y2).abs(),
		)
	}

	fn layer_scale(&self) -> f32 {
		self
		. layer_stack
		. iter()
		. map(|layer| layer.scale)
		. product::<f32>()
		. max(0.01)
	}

	fn layer_alpha(&self) -> f32 {
		self
		. layer_stack
		. iter()
		. map(|layer| layer.alpha)
		. product::<f32>()
		. clamp(0.0, 1.0)
	}

	fn has_layer(&self) -> bool {
		!self.layer_stack.is_empty()
	}

	pub fn push_clip(&mut self, rect: Rect) {
		let rect = self.transform_rect(rect);
		let clipped = match self.clip_stack.last() {
			Some(current) => current.intersect(&rect),
			None => rect,
		};
		self.clip_stack.push(clipped);
	}

	pub fn pop_clip(&mut self) {
		self.clip_stack.pop();
	}

	fn current_clip(&self) -> Rect {
		self.clip_stack.last().copied().unwrap_or(
			Rect::new(0.0, 0.0, self.viewport_width, self.viewport_height),
		)
	}

	pub fn clip_rect(&self) -> Rect {
		self.current_clip()
	}

	fn push_vertex(&mut self, x: f32, y: f32, color: Color, clip: [f32; 4]) -> u32 {
		let index = self.vertices.len() as u32;
		let (x, y) = self.transform_point(x, y);
		let mut color = color;
		color.a = (color.a * self.layer_alpha()).clamp(0.0, 1.0);
		self.vertices.push(Vertex {
			pos: [x, y],
			color: color.array(),
			clip,
		});
		index
	}

	fn push_shape_indices(&mut self, indices: &[u32]) {
		self.indices[self.shape_layer.index()].extend_from_slice(indices);
	}

	fn push_shape_index(&mut self, index: u32) {
		self.indices[self.shape_layer.index()].push(index);
	}

	fn push_triangle(
		&mut self,
		a: (f32, f32),
		b: (f32, f32),
		c: (f32, f32),
		color: Color,
		clip: [f32; 4],
	) {
		let base = self.vertices.len() as u32;
		self.push_vertex(a.0, a.1, color, clip);
		self.push_vertex(b.0, b.1, color, clip);
		self.push_vertex(c.0, c.1, color, clip);
		self.push_shape_indices(&[base, base + 1, base + 2]);
	}

	fn clip_array(&self) -> [f32; 4] {
		let clip = self.current_clip();
		[clip.x, clip.y, clip.right(), clip.bottom()]
	}

	pub fn rect(&mut self, rect: Rect, color: Color) {
		if rect.w <= 0.0 || rect.h <= 0.0 || color.a <= 0.0 {
			return;
		}
		let clip = self.clip_array();
		self.push_triangle(
			(rect.x, rect.y),
			(rect.right(), rect.y),
			(rect.right(), rect.bottom()),
			color,
			clip,
		);
		self.push_triangle(
			(rect.x, rect.y),
			(rect.right(), rect.bottom()),
			(rect.x, rect.bottom()),
			color,
			clip,
		);
	}

	pub fn rounded_rect(&mut self, rect: Rect, radius: f32, color: Color) {
		self.rounded_rect_gradient(rect, radius, color, color);
	}

	pub fn rounded_rect_gradient(&mut self, rect: Rect, radius: f32, top: Color, bottom: Color) {
		if rect.w <= 0.0 || rect.h <= 0.0 || (top.a <= 0.0 && bottom.a <= 0.0) {
			return;
		}
		let clip = self.clip_array();
		let radius = radius.clamp(0.0, rect.w.min(rect.h) * 0.5);
		if radius <= 0.25 {
			let top_clip = clip;
			let mid = Color {
				r: (top.r + bottom.r) * 0.5,
				g: (top.g + bottom.g) * 0.5,
				b: (top.b + bottom.b) * 0.5,
				a: (top.a + bottom.a) * 0.5,
			};
			let base = self.vertices.len() as u32;
			self.push_vertex(rect.x, rect.y, top, top_clip);
			self.push_vertex(rect.right(), rect.y, top, top_clip);
			self.push_vertex(rect.right(), rect.bottom(), bottom, top_clip);
			self.push_vertex(rect.x, rect.bottom(), bottom, top_clip);
			let _ = mid;
			self.push_shape_indices(&[base, base + 1, base + 2, base, base + 2, base + 3]);
			return;
		}
		let segments = if radius >= 18.0 { 12 } else { 8 };
		let corners = [
			(
				rect.x + radius,
				rect.y + radius,
				std::f32::consts::PI,
				1.5 * std::f32::consts::PI,
			),
			(
				rect.right() - radius,
				rect.y + radius,
				1.5 * std::f32::consts::PI,
				2.0 * std::f32::consts::PI,
			),
			(
				rect.right() - radius,
				rect.bottom() - radius,
				0.0,
				0.5 * std::f32::consts::PI,
			),
			(
				rect.x + radius,
				rect.bottom() - radius,
				0.5 * std::f32::consts::PI,
				std::f32::consts::PI,
			),
		];
		let mut perimeter = [(0.0_f32, 0.0_f32); ROUNDED_RECT_PERIMETER_MAX];
		let mut perimeter_len = 0;
		for (cx, cy, start, end) in corners {
			for step in 0..=segments {
				let t = step as f32 / segments as f32;
				let angle = start + (end - start) * t;
				perimeter[perimeter_len] = (
					cx + angle.cos() * radius,
					cy + angle.sin() * radius,
				);
				perimeter_len += 1;
			}
		}
		let perimeter = &perimeter[..perimeter_len];
		let center = Color {
			r: (top.r + bottom.r) * 0.5,
			g: (top.g + bottom.g) * 0.5,
			b: (top.b + bottom.b) * 0.5,
			a: (top.a + bottom.a) * 0.5,
		};
		let color_at = |y: f32| -> Color {
			let t = ((y - rect.y) / rect.h).clamp(0.0, 1.0);
			top.mix(bottom, t)
		};
		let center_index = self.push_vertex(
			rect.x + rect.w * 0.5,
			rect.y + rect.h * 0.5,
			center,
			clip,
		);
		let start_index = self.vertices.len() as u32;
		for (x, y) in perimeter {
			self.push_vertex(*x, *y, color_at(*y), clip);
		}
		for index in 0..perimeter.len() - 1 {
			self.push_shape_indices(
				&[center_index, start_index + index as u32, start_index + index as u32 + 1],
			);
		}
		let last = start_index + perimeter.len() as u32 - 1;
		self.push_shape_indices(&[center_index, last, start_index]);
	}

	pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, color: Color) {
		self.rounded_rect(
			Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0),
			radius,
			color,
		);
	}

	pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Color) {
		let dx = x2 - x1;
		let dy = y2 - y1;
		let length = (dx * dx + dy * dy).sqrt();
		if length <= 0.001 || width <= 0.0 {
			return;
		}
		let nx = -dy / length * width * 0.5;
		let ny = dx / length * width * 0.5;
		let clip = self.clip_array();
		let base = self.vertices.len() as u32;
		self.push_vertex(x1 + nx, y1 + ny, color, clip);
		self.push_vertex(x2 + nx, y2 + ny, color, clip);
		self.push_vertex(x2 - nx, y2 - ny, color, clip);
		self.push_vertex(x1 - nx, y1 - ny, color, clip);
		self.push_shape_indices(&[base, base + 1, base + 2, base, base + 2, base + 3]);
	}

	pub fn triangle(&mut self, a: (f32, f32), b: (f32, f32), c: (f32, f32), color: Color) {
		let clip = self.clip_array();
		self.push_triangle(a, b, c, color, clip);
	}

	/// Tessellates a rounded stroke through a polyline. Used for vector icons.
	pub fn polyline(&mut self, points: &[(f32, f32)], width: f32, color: Color, closed: bool) {
		if points.len() < 2 {
			return;
		}
		let clip = self.clip_array();
		let mut builder = Path::builder();
		builder.begin(point(points[0].0, points[0].1));
		for (x, y) in &points[1..] {
			builder.line_to(point(*x, *y));
		}
		if closed {
			builder.close();
		} else {
			builder.end(false);
		}
		let path = builder.build();
		let mut geometry: VertexBuffers<lyon::math::Point, u32> = VertexBuffers::new();
		let mut tessellator = StrokeTessellator::new();
		let options = (
			StrokeOptions::default()
			. with_line_width(width)
			. with_line_cap(LineCap::Round)
			. with_line_join(LineJoin::Round)
		);
		let result = tessellator.tessellate_path(
			&path,
			&options,
			&mut BuffersBuilder::new(&mut geometry, |vertex: StrokeVertex| vertex.position()),
		);
		if result.is_err() {
			return;
		}
		let base = self.vertices.len() as u32;
		for vertex in geometry.vertices {
			self.push_vertex(vertex.x, vertex.y, color, clip);
		}
		for index in geometry.indices {
			self.push_shape_index(base + index);
		}
	}

	pub fn fill_polygon(&mut self, points: &[(f32, f32)], color: Color) {
		if points.len() < 3 {
			return;
		}
		let clip = self.clip_array();
		let mut builder = Path::builder();
		builder.begin(point(points[0].0, points[0].1));
		for (x, y) in &points[1..] {
			builder.line_to(point(*x, *y));
		}
		builder.close();
		let path = builder.build();
		let mut geometry: VertexBuffers<lyon::math::Point, u32> = VertexBuffers::new();
		let mut tessellator = FillTessellator::new();
		let result = tessellator.tessellate_path(
			&path,
			&FillOptions::default(),
			&mut BuffersBuilder::new(&mut geometry, |vertex: FillVertex| vertex.position()),
		);
		if result.is_err() {
			return;
		}
		let base = self.vertices.len() as u32;
		for vertex in geometry.vertices {
			self.push_vertex(vertex.x, vertex.y, color, clip);
		}
		for index in geometry.indices {
			self.push_shape_index(base + index);
		}
	}

	pub fn shadow(&mut self, rect: Rect, radius: f32) {
		self.rounded_rect(
			Rect::new(rect.x - 2.0, rect.y + 5.0, rect.w + 4.0, rect.h + 4.0),
			radius + 3.0,
			Color::alpha(0x000000, 0.10),
		);
		self.rounded_rect(
			Rect::new(rect.x - 1.0, rect.y + 2.0, rect.w + 2.0, rect.h + 3.0),
			radius + 2.0,
			Color::alpha(0x000000, 0.16),
		);
	}

	fn shape_temp(&mut self, text: &str, size: f32, weight: u16) -> (Buffer, f32) {
		let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(size, size * 1.35));
		buffer.set_wrap(&mut self.font_system, Wrap::None);
		buffer.set_size(&mut self.font_system, Some(MAX_TEXT_WIDTH), None);
		let attrs = Attrs::new().family(Family::SansSerif).weight(Weight(weight));
		buffer.set_text(&mut self.font_system, text, attrs, Shaping::Advanced);
		buffer.shape_until_scroll(&mut self.font_system, false);
		let width = buffer.layout_runs().map(|run| run.line_w).fold(0.0_f32, f32::max);
		(buffer, width)
	}

	pub fn measure_text(&mut self, text: &str, size: f32, weight: u16) -> f32 {
		if text.is_empty() {
			return 0.0;
		}
		let key = (text.to_string(), size.to_bits(), weight);
		if let Some(width) = self.measure_cache.get(&key) {
			return *width;
		}
		let (_, width) = self.shape_temp(text, size, weight);
		self.measure_cache.insert(key, width);
		width
	}

	fn ellipsize(
		&mut self,
		text: &str,
		size: f32,
		weight: u16,
		max_width: f32,
		full_width: f32,
	) -> (String, f32) {
		if full_width <= max_width || max_width <= 0.0 {
			return (text.to_string(), full_width);
		}
		let ellipsis_width = self.measure_text("…", size, weight);
		let available = (max_width - ellipsis_width).max(0.0);
		let chars: Vec<char> = text.chars().collect();
		let ratio = available / full_width.max(1.0);
		let approximate = (ratio * chars.len() as f32).floor() as usize;
		let mut count = approximate.min(chars.len());
		if count == 0 && available > 0.0 && !chars.is_empty() {
			count = 1;
		}
		loop {
			let mut candidate: String = chars[..count].iter().collect();
			candidate.push('…');
			let width = self.measure_text(&candidate, size, weight);
			if width <= max_width || count == 0 {
				return (candidate, width);
			}
			let excess_ratio = (width - max_width) / width.max(1.0);
			let scaled = (count as f32 * (1.0 - excess_ratio)).floor() as usize;
			let next = scaled.min(count - 1);
			count = next;
			if count == 0 {
				let mut only = String::new();
				only.push('…');
				let width = self.measure_text(&only, size, weight);
				return (only, width);
			}
		}
	}

	fn queue_line(
		&mut self,
		x: f32,
		y: f32,
		text: &str,
		style: TextStyle,
		max_width: Option<f32>,
		align: Align,
	) -> f32 {
		if text.is_empty() {
			return 0.0;
		}
		let full_width = self.measure_text(text, style.size, style.weight);
		let (final_text, width) = match max_width {
			Some(limit) => self.ellipsize(text, style.size, style.weight, limit, full_width),
			None => (text.to_string(), full_width),
		};
		let left = match align {
			Align::Left => x,
			Align::Center => x - width * 0.5,
			Align::Right => x - width,
		};
		let (buffer, shaped_width) = self.shape_temp(&final_text, style.size, style.weight);
		let width = if max_width.is_some() {
			shaped_width.min(full_width.max(width))
		} else {
			shaped_width
		};
		let draw_left = match align {
			Align::Left => left,
			Align::Center => x - width * 0.5,
			Align::Right => x - width,
		};
		let clip = self.current_clip();
		let has_layer = self.has_layer();
		let layer_scale = self.layer_scale();
		let layer_alpha = self.layer_alpha();
		let device_scale = self.scale;
		let glyph_scale = device_scale * layer_scale;
		let (screen_left, screen_top) = self.transform_point(draw_left, y);
		let physical_left = screen_left * device_scale;
		let physical_top = screen_top * device_scale;
		let bounds_for = |span_left: f32, span_right: f32| -> TextBounds {
			TextBounds {
				left: (span_left * device_scale).floor() as i32,
				top: (clip.y * device_scale).floor() as i32,
				right: (span_right * device_scale).ceil() as i32,
				bottom: (clip.bottom() * device_scale).ceil() as i32,
			}
		};
		let spans = if (
			self.text_layer == TextLayer::Base
			&& !has_layer
			&& !self.text_occluders.is_empty()
		) {
			let line = Rect::new(draw_left - 2.0, y - 2.0, width + 4.0, style.size * 1.35 + 4.0);
			let spans = visible_text_spans(clip, line, &self.text_occluders);
			if spans.is_empty() {
				return width;
			}
			Some(spans)
		} else {
			None
		};
		let buffer_index = self.text_buffers.len();
		let mut color = style.color;
		color.a = (color.a * layer_alpha).clamp(0.0, 1.0);
		let (r, g, b, a) = color.byte_channels();
		let color = GlyphonColor::rgba(r, g, b, a);
		self.text_buffers.push(buffer);
		match spans {
			Some(spans) => {
				for (span_left, span_right) in spans {
					self.text_draws.push(TextDraw {
						buffer_index,
						left: physical_left,
						top: physical_top,
						scale: glyph_scale,
						bounds: bounds_for(span_left, span_right),
						color,
						layer: self.text_layer,
					});
				}
			}
			None => {
				self.text_draws.push(TextDraw {
					buffer_index,
					left: physical_left,
					top: physical_top,
					scale: glyph_scale,
					bounds: bounds_for(clip.x, clip.right()),
					color,
					layer: self.text_layer,
				});
			}
		}
		width
	}

	/// Draws a single line with its top-left at (x, y) and returns its width.
	pub fn text(&mut self, x: f32, y: f32, text: &str, style: TextStyle) -> f32 {
		self.queue_line(x, y, text, style, None, Align::Left)
	}

	/// Draws a single line clipped and ellipsized to a rectangle.
	pub fn text_in(&mut self, rect: Rect, text: &str, style: TextStyle, align: Align) -> f32 {
		let y = rect.y + (rect.h - style.size * 1.35) * 0.5;
		let x = match align {
			Align::Left => rect.x,
			Align::Center => rect.x + rect.w * 0.5,
			Align::Right => rect.right(),
		};
		self.queue_line(x, y, text, style, Some(rect.w.max(0.0)), align)
	}

	fn ensure_buffers(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
		let total_indices: usize = self.indices.iter().map(Vec::len).sum();
		if self.vertices.is_empty() || total_indices == 0 {
			self.index_ranges = [(0, 0); 3];
			return;
		}
		self.ordered_indices.clear();
		if self.ordered_indices.capacity() < total_indices {
			self.ordered_indices.reserve(total_indices);
		}
		for layer in ShapeLayer::ALL {
			let start = self.ordered_indices.len() as u32;
			self.ordered_indices.extend_from_slice(&self.indices[layer.index()]);
			let end = self.ordered_indices.len() as u32;
			self.index_ranges[layer.index()] = (start, end);
		}
		let vertex_bytes: &[u8] = bytemuck::cast_slice(&self.vertices);
		let index_bytes: &[u8] = bytemuck::cast_slice(&self.ordered_indices);
		if vertex_bytes.len() as u64 > self.vertex_capacity {
			self.vertex_capacity = (vertex_bytes.len() as u64).next_power_of_two().max(8192);
			self.vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("legato shape vertices"),
				size: self.vertex_capacity,
				usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			});
		}
		if index_bytes.len() as u64 > self.index_capacity {
			self.index_capacity = (index_bytes.len() as u64).next_power_of_two().max(12288);
			self.index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("legato shape indices"),
				size: self.index_capacity,
				usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			});
		}
		queue.write_buffer(&self.vertex_buffer, 0, vertex_bytes);
		queue.write_buffer(&self.index_buffer, 0, index_bytes);
	}

	fn draw_shape_layer<'pass>(
		&'pass self,
		pass: &mut wgpu::RenderPass<'pass>,
		layer: ShapeLayer,
	) {
		let (start, end) = self.index_ranges[layer.index()];
		if end <= start {
			return;
		}
		pass.set_pipeline(&self.pipeline);
		pass.set_bind_group(0, &self.bind_group, &[]);
		pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
		pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
		pass.draw_indexed(start..end, 0, 0..1);
	}

	fn ensure_msaa(&mut self, device: &wgpu::Device) -> &wgpu::TextureView {
		let needs_new = (
			self
			. msaa
			. as_ref()
			. map(|(_, width, height)| {
				*width != self.physical_width
				|| *height != self.physical_height
			})
			. unwrap_or(true)
		);
		if needs_new {
			let texture = device.create_texture(&wgpu::TextureDescriptor {
				label: Some("legato msaa target"),
				size: wgpu::Extent3d {
					width: self.physical_width.max(1),
					height: self.physical_height.max(1),
					depth_or_array_layers: 1,
				},
				mip_level_count: 1,
				sample_count: SAMPLE_COUNT,
				dimension: wgpu::TextureDimension::D2,
				format: self.format,
				usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
				view_formats: &[],
			});
			self.msaa = Some(
				(texture.create_view(
					&wgpu::TextureViewDescriptor::default(),
				), self.physical_width, self.physical_height),
			);
		}
		&self
		. msaa
		. as_ref()
		. map(|(view, _, _)| view)
		. expect("msaa view")
	}

	pub fn paint(
		&mut self,
		device: &wgpu::Device,
		queue: &wgpu::Queue,
		encoder: &mut wgpu::CommandEncoder,
		target: &wgpu::TextureView,
	) {
		if self.physical_width == 0 || self.physical_height == 0 {
			return;
		}
		// Prepare each text layer before starting any render pass.
		{
			let Self {
				font_system,
				swash_cache,
				atlas,
				text_renderers,
				text_viewport,
				text_buffers,
				text_draws,
				..
			} = self;
			for layer in [TextLayer::Base, TextLayer::Overlay] {
				let areas: Vec<TextArea<'_>> = (
					text_draws
					. iter()
					. filter(|draw| draw.layer == layer)
					. map(|draw| TextArea {
						buffer: &text_buffers[draw.buffer_index],
						left: draw.left,
						top: draw.top,
						scale: draw.scale,
						bounds: draw.bounds,
						default_color: draw.color,
						custom_glyphs: &[],
					})
					. collect()
				);
				if let Err(error) = text_renderers[layer.index()].prepare(
					device,
					queue,
					font_system,
					atlas,
					text_viewport,
					areas,
					swash_cache,
				) {
					log::warn!("could not prepare UI text: {error}");
				}
			}
		}

		self.ensure_buffers(device, queue);
		let msaa_view = self.ensure_msaa(device);

		{
			let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
				label: Some("legato ui pass"),
				color_attachments: &[Some(wgpu::RenderPassColorAttachment {
					view: &msaa_view,
					resolve_target: Some(target),
					ops: wgpu::Operations {
						load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
						store: wgpu::StoreOp::Store,
					},
				})],
				depth_stencil_attachment: None,
				timestamp_writes: None,
				occlusion_query_set: None,
			});
			self.draw_shape_layer(&mut pass, ShapeLayer::Base);
			if let Err(error) = self.text_renderers[TextLayer::Base.index()].render(
				&self.atlas,
				&self.text_viewport,
				&mut pass,
			) {
				log::warn!("could not render UI text: {error}");
			}
			self.draw_shape_layer(&mut pass, ShapeLayer::Foreground);
			self.draw_shape_layer(&mut pass, ShapeLayer::Overlay);
			if let Err(error) = self.text_renderers[TextLayer::Overlay.index()].render(
				&self.atlas,
				&self.text_viewport,
				&mut pass,
			) {
				log::warn!("could not render UI text: {error}");
			}
		}
		self.atlas.trim();
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
		Rect::new(x, y, w, h)
	}

	fn assert_spans(actual: Vec<(f32, f32)>, expected: &[(f32, f32)]) {
		assert_eq!(actual.len(), expected.len(), "spans were {actual:?}");
		for ((actual_left, actual_right), (expected_left, expected_right)) in actual.iter().zip(
			expected.iter(),
		) {
			assert!((actual_left - expected_left).abs() < 0.01, "spans were {actual:?}");
			assert!((actual_right - expected_right).abs() < 0.01, "spans were {actual:?}");
		}
	}

	#[test]
	fn text_line_is_split_around_a_covering_overlay() {
		let clip = rect(0.0, 0.0, 800.0, 600.0);
		let line = rect(100.0, 20.0, 200.0, 18.0);
		let overlay = rect(200.0, 0.0, 50.0, 100.0);
		assert_spans(visible_text_spans(clip, line, &[overlay]), &[(100.0, 200.0), (250.0, 300.0)]);
	}

	#[test]
	fn text_fully_covered_by_overlays_has_no_visible_spans() {
		let clip = rect(0.0, 0.0, 800.0, 600.0);
		let line = rect(100.0, 20.0, 200.0, 18.0);
		assert!(visible_text_spans(clip, line, &[rect(80.0, 0.0, 250.0, 100.0)]).is_empty());
		assert!(visible_text_spans(clip, line, &[rect(100.0, 20.0, 200.0, 18.0)]).is_empty());
	}

	#[test]
	fn multiple_overlays_keep_each_visible_segment() {
		let clip = rect(0.0, 0.0, 800.0, 600.0);
		let line = rect(100.0, 20.0, 300.0, 18.0);
		let overlays = [rect(150.0, 0.0, 50.0, 100.0), rect(300.0, 0.0, 50.0, 100.0)];
		assert_spans(
			visible_text_spans(clip, line, &overlays),
			&[(100.0, 150.0), (200.0, 300.0), (350.0, 400.0)],
		);
	}

	#[test]
	fn text_is_not_cut_by_overlays_outside_its_line_or_clip() {
		let clip = rect(0.0, 0.0, 300.0, 600.0);
		let line = rect(100.0, 20.0, 300.0, 18.0);
		// Above the line: no interference.
		assert_spans(
			visible_text_spans(clip, line, &[rect(180.0, 0.0, 50.0, 10.0)]),
			&[(100.0, 300.0)],
		);
		// Below the line: no interference.
		assert_spans(
			visible_text_spans(clip, line, &[rect(180.0, 50.0, 50.0, 10.0)]),
			&[(100.0, 300.0)],
		);
		// To the right of the line's visible range: no interference.
		assert_spans(
			visible_text_spans(clip, line, &[rect(500.0, 0.0, 50.0, 100.0)]),
			&[(100.0, 300.0)],
		);
		// Overlay crosses the clip boundary and cuts the clipped line.
		assert_spans(
			visible_text_spans(clip, line, &[rect(250.0, 0.0, 100.0, 100.0)]),
			&[(100.0, 250.0)],
		);
	}
}
