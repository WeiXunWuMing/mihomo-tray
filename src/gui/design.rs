//! Native visual language for Mihomo Dock.
//!
//! The tokens and rules are documented in `docs/DESIGN.md`. This module only
//! changes presentation: it must never alter polling, visibility, or input logic.

use eframe::egui::class::HasClasses as _;
use eframe::egui::style::{ScrollAnimation, WidgetVisuals};
use eframe::egui::widget_style::{ButtonStyle, StyleArgs, TextEditStyle, WidgetState};
use eframe::egui::{
    self, Button, Color32, Context, CornerRadius, FontFamily, FontId, FontInsert, FontPriority,
    RichText, Shadow, Stroke, TextEdit, TextStyle,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock};

const UI_FONT_FAMILY: &str = "Mihomo UI";
const UI_EMPHASIS_FONT_FAMILY: &str = "Mihomo UI Semibold";
const REGULAR_FONT_FILE: &str = "segoeui.ttf";
const SEMIBOLD_FONT_FILE: &str = "seguisb.ttf";
static FONTS_INSTALLED_ID: LazyLock<egui::Id> =
    LazyLock::new(|| egui::Id::unique("mihomo-dock/design/fonts-installed"));
static HIGH_CONTRAST_ID: LazyLock<egui::Id> =
    LazyLock::new(|| egui::Id::unique("mihomo-dock/design/high-contrast"));

/// The font faces already installed by Windows. They are read at runtime into
/// process memory, never bundled or redistributed. Missing/unreadable faces
/// leave egui's defaults and the eframe system-font provider intact.
static SYSTEM_FONTS: OnceLock<Vec<FontInsert>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Online,
    Connecting,
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub canvas: Color32,
    pub surface: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub hairline: Color32,
    pub control_line: Color32,
    pub strong_line: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub subtle: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_text: Color32,
    pub on_accent: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub error: Color32,
}

impl Palette {
    pub fn status(self, status: Status) -> Color32 {
        match status {
            Status::Online => self.success,
            Status::Connecting => self.warning,
            Status::Offline => self.subtle,
        }
    }
}

pub fn palette(dark_mode: bool) -> Palette {
    if dark_mode {
        Palette {
            canvas: rgb(0x0f, 0x10, 0x11),
            surface: rgb(0x19, 0x19, 0x19),
            raised: rgb(0x23, 0x25, 0x2a),
            hover: rgb(0x29, 0x2c, 0x31),
            pressed: rgb(0x1d, 0x20, 0x24),
            hairline: rgb(0x2c, 0x2f, 0x35),
            control_line: rgb(0x73, 0x7d, 0x8a),
            strong_line: rgb(0x7d, 0x86, 0x93),
            ink: rgb(0xf7, 0xf8, 0xf8),
            muted: rgb(0xd0, 0xd6, 0xe0),
            subtle: rgb(0x8a, 0x8f, 0x98),
            accent: rgb(0x5e, 0x6a, 0xd2),
            accent_hover: rgb(0x62, 0x6c, 0xd4),
            accent_text: rgb(0x9a, 0xa5, 0xff),
            on_accent: Color32::WHITE,
            success: rgb(0x3f, 0xb9, 0x50),
            warning: rgb(0xd2, 0x99, 0x22),
            error: rgb(0xff, 0x7b, 0x72),
        }
    } else {
        Palette {
            canvas: rgb(0xf5, 0xf6, 0xf6),
            surface: Color32::WHITE,
            raised: rgb(0xf6, 0xf7, 0xf7),
            hover: rgb(0xee, 0xf0, 0xf2),
            pressed: rgb(0xe7, 0xea, 0xee),
            hairline: rgb(0xe2, 0xe4, 0xe7),
            control_line: rgb(0x73, 0x7d, 0x8a),
            strong_line: rgb(0x56, 0x5c, 0x66),
            ink: rgb(0x1d, 0x20, 0x24),
            muted: rgb(0x4e, 0x55, 0x60),
            subtle: rgb(0x62, 0x6a, 0x75),
            accent: rgb(0x4f, 0x5b, 0xc0),
            accent_hover: rgb(0x5e, 0x6a, 0xd2),
            accent_text: rgb(0x4b, 0x56, 0xb8),
            on_accent: Color32::WHITE,
            success: rgb(0x15, 0x75, 0x36),
            warning: rgb(0x7a, 0x52, 0x00),
            error: rgb(0xbb, 0x1e, 0x29),
        }
    }
}

/// Apply both themes. Calling this again is safe after the first font
/// installation; theme changes do not reread font files or queue duplicate fonts.
pub fn apply(ctx: &Context) {
    apply_with_high_contrast(ctx, windows_high_contrast_enabled());
}

/// Reapply when Windows changes its high-contrast setting. Theme changes still
/// go through [`apply`], while ordinary logic passes only read the setting.
pub fn refresh(ctx: &Context) -> bool {
    let high_contrast = windows_high_contrast_enabled();
    if is_high_contrast(ctx) == high_contrast {
        return false;
    }
    apply_with_high_contrast(ctx, high_contrast);
    true
}

pub fn is_high_contrast(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<bool>(*HIGH_CONTRAST_ID))
        .unwrap_or(false)
}

fn apply_with_high_contrast(ctx: &Context, high_contrast: bool) {
    let custom_fonts = install_system_fonts_once(ctx);
    install_widget_themes(ctx);
    ctx.data_mut(|data| data.insert_temp(*HIGH_CONTRAST_ID, high_contrast));
    ctx.all_styles_mut(|style| configure_style(style, custom_fonts, high_contrast));
}

fn install_system_fonts_once(ctx: &Context) -> bool {
    let fonts = SYSTEM_FONTS.get_or_init(load_system_fonts);
    install_fonts_once(ctx, fonts)
}

fn install_fonts_once(ctx: &Context, fonts: &[FontInsert]) -> bool {
    if fonts.is_empty() {
        return false;
    }
    let already_installed = ctx
        .data(|data| data.get_temp::<bool>(*FONTS_INSTALLED_ID))
        .unwrap_or(false);
    if already_installed {
        return true;
    }
    for font in fonts {
        // `add_font` preserves eframe's system fallback provider and does not
        // replace the complete font definitions.
        ctx.add_font(font.clone());
    }
    ctx.data_mut(|data| {
        data.insert_temp(*FONTS_INSTALLED_ID, true);
    });
    true
}

fn load_system_fonts() -> Vec<FontInsert> {
    let windows_dir = std::env::var_os("WINDIR")
        .or_else(|| std::env::var_os("SystemRoot"))
        .map(PathBuf::from);
    windows_dir
        .map(|directory| font_inserts_from_dir(&directory.join("Fonts")))
        .unwrap_or_default()
}

fn font_inserts_from_dir(directory: &Path) -> Vec<FontInsert> {
    let regular = fs::read(directory.join(REGULAR_FONT_FILE)).ok();
    let semibold = fs::read(directory.join(SEMIBOLD_FONT_FILE)).ok();
    font_inserts_from_optional(regular, semibold)
}

fn font_inserts_from_optional(
    regular: Option<Vec<u8>>,
    semibold: Option<Vec<u8>>,
) -> Vec<FontInsert> {
    let (Some(regular), Some(semibold)) = (regular, semibold) else {
        return Vec::new();
    };
    vec![
        font_insert(UI_FONT_FAMILY, regular, UI_FONT_FAMILY),
        font_insert(UI_EMPHASIS_FONT_FAMILY, semibold, UI_EMPHASIS_FONT_FAMILY),
    ]
}

fn font_insert(name: &str, bytes: Vec<u8>, family: &str) -> FontInsert {
    FontInsert::new(
        name,
        egui::FontData::from_owned(bytes),
        vec![egui::InsertFontFamily {
            family: FontFamily::Name(family.into()),
            priority: FontPriority::Highest,
        }],
    )
}

fn configure_style(style: &mut egui::Style, custom_fonts: bool, high_contrast: bool) {
    if high_contrast {
        configure_high_contrast_style(style, custom_fonts);
    } else {
        configure_custom_style(style, custom_fonts);
    }
}

fn configure_common_style(style: &mut egui::Style, custom_fonts: bool) {
    style.animation_time = 0.0;
    style.scroll_animation = ScrollAnimation::none();
    style.override_font_id = None;
    style.override_text_style = None;
    style.explanation_tooltips = false;
    configure_text_styles(style, custom_fonts);

    style.spacing.item_spacing = egui::vec2(8.0, 4.0);
    style.spacing.window_margin = egui::Margin::same(12);
    style.spacing.menu_margin = egui::Margin::same(6);
    style.spacing.button_padding = egui::vec2(10.0, 4.0);
    style.spacing.interact_size = egui::vec2(40.0, 28.0);
    style.spacing.slider_width = 120.0;
    style.spacing.slider_rail_height = 4.0;
    style.spacing.combo_width = 140.0;
    style.spacing.text_edit_width = 240.0;
    style.spacing.icon_width = 14.0;
    style.spacing.icon_width_inner = 8.0;
    style.spacing.tooltip_width = 280.0;
    style.spacing.menu_width = 240.0;
    style.spacing.combo_height = 180.0;
    style.spacing.scroll.floating_allocated_width = 4.0;
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.floating_width = 2.0;
    style.spacing.scroll.handle_min_length = 24.0;
    style.spacing.scroll.foreground_color = true;
    style.spacing.scroll.dormant_handle_opacity = 0.55;
    style.spacing.scroll.active_handle_opacity = 0.8;
    style.spacing.scroll.fade.strength = 0.0;
    style.spacing.scroll.kinetic.decay_time = 0.0;
    style.spacing.scroll.kinetic.rubber_band = false;

    style.interaction.tooltip_delay = 0.35;
    style.interaction.tooltip_grace_time = 0.15;

    let visuals = &mut style.visuals;
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.window_shadow = Shadow::NONE;
    visuals.window_highlight_topmost = false;
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.popup_shadow = Shadow::NONE;
    visuals.resize_corner_size = 8.0;
    visuals.button_frame = true;
    visuals.slider_trailing_fill = true;
    visuals.handle_shape = egui::style::HandleShape::Circle;
    visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    visuals.image_loading_spinners = false;
}

fn configure_custom_style(style: &mut egui::Style, custom_fonts: bool) {
    configure_common_style(style, custom_fonts);
    let p = palette(style.visuals.dark_mode);

    let visuals = &mut style.visuals;
    visuals.override_text_color = None;
    visuals.weak_text_alpha = 1.0;
    visuals.weak_text_color = Some(p.subtle);
    visuals.hyperlink_color = p.accent_text;
    visuals.faint_bg_color = p.raised;
    visuals.extreme_bg_color = p.canvas;
    visuals.text_edit_bg_color = Some(p.surface);
    visuals.warn_fg_color = p.warning;
    visuals.error_fg_color = p.error;
    visuals.window_fill = p.canvas;
    visuals.window_stroke = Stroke::new(1.0, p.hairline);
    visuals.panel_fill = p.canvas;
    visuals.text_cursor.stroke = Stroke::new(1.5, p.accent_text);
    visuals.selection.bg_fill = p.accent;
    // This is also the selected-text foreground on the accent fill, so it must
    // remain `on_accent`. The button provider adds a separate neutral outline.
    visuals.selection.stroke = Stroke::new(1.0, p.on_accent);
    visuals.grid.striped = true;
    visuals.grid.stripe_fill = Some(p.raised);
    visuals.table.striped = true;
    visuals.table.stripe_fill = Some(p.raised);
    visuals.table.header_fill = p.raised;
    visuals.table.hovered_row_fill = Some(p.hover);
    visuals.table.selected_row_fill = Some(p.accent);
    visuals.table.outer_stroke = Stroke::new(1.0, p.hairline);
    visuals.table.corner_radius = CornerRadius::same(6);
    visuals.table.header_stroke = Stroke::new(1.0, p.hairline);
    visuals.table.row_stroke = Stroke::NONE;
    visuals.table.column_stroke = Stroke::NONE;
    visuals.table.resize_stroke = Some(Stroke::new(1.0, p.strong_line));
    visuals.table.cell_margin = egui::Margin::symmetric(6, 3);

    visuals.widgets.noninteractive = widget(p.surface, p.hairline, p.ink, 6);
    visuals.widgets.inactive = widget(p.raised, p.control_line, p.ink, 6);
    visuals.widgets.hovered = widget(p.hover, p.strong_line, p.ink, 6);
    visuals.widgets.active = widget(p.pressed, p.accent_text, p.ink, 6);
    visuals.widgets.open = widget(p.surface, p.accent_text, p.ink, 6);
}

#[derive(Clone, Copy)]
struct SystemColors {
    surface: Color32,
    ink: Color32,
    control: Color32,
    control_ink: Color32,
    accent: Color32,
    on_accent: Color32,
}

#[cfg(windows)]
fn system_colors() -> SystemColors {
    use windows_sys::Win32::Graphics::Gdi::{
        GetSysColor, COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT,
        COLOR_WINDOW, COLOR_WINDOWTEXT,
    };

    let sys_color = |index: i32| {
        // GetSysColor packs Windows COLORMODEL colors as 0x00BBGGRR.
        let color = unsafe { GetSysColor(index) };
        Color32::from_rgb(color as u8, (color >> 8) as u8, (color >> 16) as u8)
    };
    SystemColors {
        surface: sys_color(COLOR_WINDOW),
        ink: sys_color(COLOR_WINDOWTEXT),
        control: sys_color(COLOR_BTNFACE),
        control_ink: sys_color(COLOR_BTNTEXT),
        accent: sys_color(COLOR_HIGHLIGHT),
        on_accent: sys_color(COLOR_HIGHLIGHTTEXT),
    }
}

#[cfg(not(windows))]
fn system_colors() -> SystemColors {
    SystemColors {
        surface: Color32::WHITE,
        ink: Color32::BLACK,
        control: rgb(0xf0, 0xf0, 0xf0),
        control_ink: Color32::BLACK,
        accent: rgb(0x00, 0x78, 0xd4),
        on_accent: Color32::WHITE,
    }
}

#[cfg(windows)]
fn configure_high_contrast_style(style: &mut egui::Style, custom_fonts: bool) {
    configure_high_contrast_style_with_colors(style, custom_fonts, system_colors());
}

#[cfg(not(windows))]
fn configure_high_contrast_style(style: &mut egui::Style, custom_fonts: bool) {
    configure_high_contrast_style_with_colors(style, custom_fonts, system_colors());
}

fn configure_high_contrast_style_with_colors(
    style: &mut egui::Style,
    custom_fonts: bool,
    colors: SystemColors,
) {
    configure_common_style(style, custom_fonts);

    let visuals = &mut style.visuals;
    visuals.override_text_color = None;
    visuals.weak_text_alpha = 1.0;
    visuals.weak_text_color = Some(colors.ink);
    visuals.hyperlink_color = colors.control_ink;
    visuals.faint_bg_color = colors.control;
    visuals.extreme_bg_color = colors.surface;
    visuals.text_edit_bg_color = Some(colors.surface);
    visuals.warn_fg_color = colors.control_ink;
    visuals.error_fg_color = colors.control_ink;
    visuals.window_fill = colors.surface;
    visuals.window_stroke = Stroke::new(1.0, colors.ink);
    visuals.panel_fill = colors.surface;
    visuals.text_cursor.stroke = Stroke::new(1.5, colors.control_ink);
    visuals.selection.bg_fill = colors.accent;
    visuals.selection.stroke = Stroke::new(1.0, colors.on_accent);
    visuals.grid.striped = true;
    visuals.grid.stripe_fill = Some(colors.control);
    visuals.table.striped = true;
    visuals.table.stripe_fill = Some(colors.control);
    visuals.table.header_fill = colors.control;
    visuals.table.hovered_row_fill = Some(colors.accent);
    visuals.table.selected_row_fill = Some(colors.accent);
    visuals.table.outer_stroke = Stroke::new(1.0, colors.ink);
    visuals.table.corner_radius = CornerRadius::same(6);
    visuals.table.header_stroke = Stroke::new(1.0, colors.ink);
    visuals.table.row_stroke = Stroke::NONE;
    visuals.table.column_stroke = Stroke::NONE;
    visuals.table.resize_stroke = Some(Stroke::new(1.0, colors.ink));
    visuals.table.cell_margin = egui::Margin::symmetric(6, 3);
    visuals.widgets.noninteractive = widget(colors.surface, colors.ink, colors.ink, 6);
    visuals.widgets.inactive = widget(colors.control, colors.ink, colors.control_ink, 6);
    visuals.widgets.hovered = widget(colors.accent, colors.on_accent, colors.on_accent, 6);
    visuals.widgets.active = widget(colors.accent, colors.on_accent, colors.on_accent, 6);
    visuals.widgets.open = widget(colors.control, colors.ink, colors.control_ink, 6);
}

#[cfg(windows)]
fn windows_high_contrast_enabled() -> bool {
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST};

    let mut settings = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let api_result = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            0,
            (&mut settings as *mut HIGHCONTRASTW).cast(),
            0,
        )
    };
    api_result != 0 && settings.dwFlags & HCF_HIGHCONTRASTON != 0
}

#[cfg(not(windows))]
fn windows_high_contrast_enabled() -> bool {
    false
}

fn install_widget_themes(ctx: &Context) {
    ctx.replace_widget_theme::<TextEditStyle>(TextEditFocusStyle);
    ctx.replace_widget_theme::<ButtonStyle>(SelectedButtonStyle);
}

#[derive(Clone, Copy)]
struct TextEditFocusStyle;

impl egui::theme::StyleProvider<TextEditStyle> for TextEditFocusStyle {
    fn style(&mut self, modifiers: &StyleArgs<'_>) -> TextEditStyle {
        let mut style: TextEditStyle = egui::theme::DefaultStyle.style(modifiers);
        if modifiers.state == WidgetState::Active
            && !modifiers.classes.has_class(&TextEdit::CLASS_READ_ONLY)
        {
            // `selection.stroke` is selected-text foreground and cannot double
            // as a focus boundary. The caret color is the dedicated focus token.
            let caret = modifiers.style.visuals.text_cursor.stroke;
            style.atom_layout.frame = style
                .atom_layout
                .frame
                .apply_stroke_and_expansion_without_layout_shift(caret, 0.0);
        }
        style
    }
}

#[derive(Clone, Copy)]
struct SelectedButtonStyle;

impl egui::theme::StyleProvider<ButtonStyle> for SelectedButtonStyle {
    fn style(&mut self, modifiers: &StyleArgs<'_>) -> ButtonStyle {
        let mut style: ButtonStyle = egui::theme::DefaultStyle.style(modifiers);
        let classes = modifiers.classes;
        let has_frame = classes.has_class(&Button::CLASS_FRAME)
            || (!classes.has_class(&Button::CLASS_NO_FRAME)
                && modifiers.style.visuals.button_frame);
        let hidden_frame = classes.has_class(&Button::CLASS_HIDE_FRAME_WHEN_INACTIVE)
            && modifiers.state == WidgetState::Inactive;
        if classes.has_class(&Button::CLASS_SELECTED) && has_frame && !hidden_frame {
            // egui's default selected state changes fill and text but leaves the
            // border untouched. Add a neutral outline that is distinguishable
            // from both the selected fill and the surrounding surface.
            let outline = selection_outline(
                modifiers.style.visuals.selection.bg_fill,
                modifiers.style.visuals.widgets.noninteractive.weak_bg_fill,
            );
            style.atom_layout.frame = style
                .atom_layout
                .frame
                .apply_stroke_and_expansion_without_layout_shift(Stroke::new(1.0, outline), 0.0);
        }
        style
    }
}

fn selection_outline(fill: Color32, surrounding: Color32) -> Color32 {
    let score = |candidate: Color32| {
        contrast_ratio(candidate, fill).min(contrast_ratio(candidate, surrounding))
    };
    (0u16..=16)
        .map(|step| {
            let value = (step * 255 / 16) as u8;
            rgb(value, value, value)
        })
        .max_by(|left, right| score(*left).total_cmp(&score(*right)))
        .unwrap_or(Color32::WHITE)
}

fn configure_text_styles(style: &mut egui::Style, custom_fonts: bool) {
    let body = if custom_fonts {
        FontFamily::Name(UI_FONT_FAMILY.into())
    } else {
        FontFamily::Proportional
    };
    let emphasis = if custom_fonts {
        FontFamily::Name(UI_EMPHASIS_FONT_FAMILY.into())
    } else {
        FontFamily::Proportional
    };
    for (text_style, size) in [
        (TextStyle::Small, 11.0),
        (TextStyle::Body, 13.0),
        (TextStyle::Button, 13.0),
    ] {
        style
            .text_styles
            .insert(text_style, FontId::new(size, body.clone()));
    }
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::new(20.0, emphasis));
    style.drag_value_text_style = TextStyle::Button;
}

fn widget(background: Color32, border: Color32, foreground: Color32, radius: u8) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill: background,
        weak_bg_fill: background,
        bg_stroke: Stroke::new(1.0, border),
        corner_radius: CornerRadius::same(radius),
        fg_stroke: Stroke::new(1.0, foreground),
        expansion: 0.0,
    }
}

pub fn card_frame(style: &egui::Style) -> egui::Frame {
    frame_from_style(style)
}

pub fn group_frame(style: &egui::Style) -> egui::Frame {
    frame_from_style(style)
}

fn frame_from_style(style: &egui::Style) -> egui::Frame {
    let visuals = style.visuals.widgets.noninteractive;
    egui::Frame::new()
        .fill(visuals.weak_bg_fill)
        .stroke(visuals.bg_stroke)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(12))
}

/// Status colors are supplemental to text. In high-contrast mode every status
/// uses the system text ink instead of overriding the user's color scheme.
pub fn status_color(ctx: &Context, status: Status) -> Color32 {
    let style = ctx.global_style();
    if is_high_contrast(ctx) {
        style.visuals.text_color()
    } else {
        palette(style.visuals.dark_mode).status(status)
    }
}

/// Real font weight when the optional system faces are available. `strong()`
/// alone only changes text color in egui, so it is not a typographic substitute.
pub fn emphasis(text: impl Into<String>, size: f32) -> RichText {
    let text = text.into();
    if SYSTEM_FONTS.get().is_some_and(|fonts| !fonts.is_empty()) {
        RichText::new(text).font(FontId::new(
            size,
            FontFamily::Name(UI_EMPHASIS_FONT_FAMILY.into()),
        ))
    } else {
        RichText::new(text).size(size).strong()
    }
}

pub fn page_title(text: impl Into<String>) -> RichText {
    emphasis(text, 20.0)
}

pub fn card_title(text: impl Into<String>) -> RichText {
    emphasis(text, 13.0)
}

pub fn metric(text: impl Into<String>) -> RichText {
    emphasis(text, 18.0)
}

const fn rgb(red: u8, green: u8, blue: u8) -> Color32 {
    Color32::from_rgb(red, green, blue)
}

fn relative_luminance(color: Color32) -> f32 {
    fn linear(channel: u8) -> f32 {
        let channel = channel as f32 / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

fn contrast_ratio(foreground: Color32, background: Color32) -> f32 {
    let foreground = relative_luminance(foreground);
    let background = relative_luminance(background);
    (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::class::Classes;
    use eframe::egui::theme::StyleProvider as _;
    use eframe::egui::{Direction, FontDefinitions, Pos2, Rect, UiStack, UiStackInfo};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    fn configured_style(dark_mode: bool) -> egui::Style {
        let mut style = egui::Style::default();
        style.visuals.dark_mode = dark_mode;
        configure_custom_style(&mut style, false);
        style
    }

    fn test_stack() -> UiStack {
        UiStack {
            unique_id: egui::Id::unique("mihomo-dock/design/test"),
            scope_id: egui::Id::unique("mihomo-dock/design/test"),
            info: UiStackInfo::default(),
            layout_direction: Direction::TopDown,
            min_rect: Rect::ZERO,
            max_rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(200.0, 100.0)),
            parent: None,
            classes: Classes::default(),
        }
    }

    fn style_args<'a>(
        ctx: &'a Context,
        style: &'a egui::Style,
        classes: &'a Classes,
        stack: &'a UiStack,
        state: WidgetState,
    ) -> StyleArgs<'a> {
        StyleArgs {
            classes,
            state,
            stack,
            style,
            ctx,
        }
    }

    fn valid_font_bytes() -> Vec<u8> {
        FontDefinitions::default()
            .font_data
            .get("Ubuntu-Light")
            .expect("egui default fonts must include Ubuntu-Light")
            .bytes()
            .to_vec()
    }

    #[test]
    fn theme_text_and_filled_controls_meet_contrast_targets() {
        for dark_mode in [false, true] {
            let p = palette(dark_mode);
            for background in [p.canvas, p.surface, p.raised, p.hover, p.pressed] {
                for (name, foreground) in [
                    ("ink", p.ink),
                    ("muted", p.muted),
                    ("accent text", p.accent_text),
                    ("success", p.success),
                    ("warning", p.warning),
                    ("error", p.error),
                ] {
                    assert!(
                        contrast_ratio(foreground, background) >= 4.5,
                        "{name} on {background:?} is below 4.5:1"
                    );
                }
            }
            assert!(
                contrast_ratio(p.subtle, p.surface) >= 4.5
                    && contrast_ratio(p.subtle, p.raised) >= 4.5
                    && contrast_ratio(p.subtle, p.canvas) >= 4.5,
                "secondary text must remain readable on standard content surfaces"
            );
            assert!(contrast_ratio(p.on_accent, p.accent) >= 4.5);
            assert!(contrast_ratio(p.on_accent, p.accent_hover) >= 4.5);
        }
    }

    #[test]
    fn design_surfaces_match_the_validated_chart_surfaces() {
        assert_eq!(
            palette(true).surface,
            super::super::chart::colors_for_mode(true).surface
        );
        assert_eq!(
            palette(false).surface,
            super::super::chart::colors_for_mode(false).surface
        );
    }

    #[test]
    fn both_themes_are_compact_and_motion_is_disabled() {
        for dark_mode in [false, true] {
            let style = configured_style(dark_mode);
            assert_eq!(style.animation_time, 0.0);
            assert_eq!(style.scroll_animation, ScrollAnimation::none());
            assert_eq!(style.spacing.item_spacing, egui::vec2(8.0, 4.0));
            assert_eq!(style.spacing.interact_size.y, 28.0);
            assert_eq!(style.visuals.window_corner_radius, CornerRadius::same(12));
            assert_eq!(style.visuals.window_shadow, Shadow::NONE);
            assert_eq!(style.visuals.popup_shadow, Shadow::NONE);
            assert_eq!(style.spacing.scroll.fade.strength, 0.0);
        }
    }

    #[test]
    fn controls_have_distinct_rest_hover_and_pressed_states() {
        for dark_mode in [false, true] {
            let style = configured_style(dark_mode);
            let widgets = style.visuals.widgets;
            assert_ne!(widgets.inactive.bg_fill, widgets.hovered.bg_fill);
            assert_ne!(widgets.hovered.bg_fill, widgets.active.bg_fill);
            assert_ne!(widgets.inactive.bg_stroke, widgets.hovered.bg_stroke);
            assert_ne!(widgets.hovered.bg_stroke, widgets.active.bg_stroke);
            assert_ne!(widgets.inactive.bg_stroke, widgets.open.bg_stroke);
            assert!(
                contrast_ratio(widgets.inactive.bg_stroke.color, widgets.inactive.bg_fill) >= 3.0,
                "inactive control boundary must be distinguishable"
            );
            assert!(
                contrast_ratio(widgets.hovered.bg_stroke.color, widgets.hovered.bg_fill) >= 3.0,
                "hovered control boundary must be distinguishable"
            );
            assert!(
                contrast_ratio(widgets.active.bg_stroke.color, widgets.active.bg_fill) >= 3.0,
                "pressed control boundary must be distinguishable"
            );
        }
    }

    #[test]
    fn focused_text_edit_uses_a_visible_non_selection_outline() {
        for dark_mode in [false, true] {
            let style = configured_style(dark_mode);
            let ctx = Context::default();
            let stack = test_stack();
            let classes = Classes::default();
            let focused = TextEditFocusStyle.style(&style_args(
                &ctx,
                &style,
                &classes,
                &stack,
                WidgetState::Active,
            ));
            let p = palette(dark_mode);
            assert_eq!(
                focused.atom_layout.frame.stroke,
                Stroke::new(1.5, p.accent_text)
            );
            assert!(
                contrast_ratio(focused.atom_layout.frame.stroke.color, p.surface) >= 3.0,
                "focus outline must contrast with the input surface"
            );
            assert_eq!(
                style.visuals.selection.stroke,
                Stroke::new(1.0, p.on_accent)
            );

            let mut read_only = Classes::default();
            read_only.add_class(TextEdit::CLASS_READ_ONLY);
            let read_only = TextEditFocusStyle.style(&style_args(
                &ctx,
                &style,
                &read_only,
                &stack,
                WidgetState::Active,
            ));
            assert_eq!(
                read_only.atom_layout.frame.stroke,
                style.visuals.widgets.inactive.bg_stroke
            );
            assert_eq!(read_only.atom_layout.frame.fill, Color32::TRANSPARENT);
        }
    }

    #[test]
    fn selected_buttons_have_a_non_color_outline() {
        for dark_mode in [false, true] {
            let style = configured_style(dark_mode);
            let ctx = Context::default();
            let stack = test_stack();
            let mut classes = Classes::default();
            classes.add_class(Button::CLASS_SELECTED);
            classes.add_class(Button::CLASS_FRAME);
            let selected = SelectedButtonStyle.style(&style_args(
                &ctx,
                &style,
                &classes,
                &stack,
                WidgetState::Inactive,
            ));
            let frame = selected.atom_layout.frame;
            assert_eq!(frame.fill, style.visuals.selection.bg_fill);
            assert_eq!(
                selected.atom_layout.text_style.color,
                style.visuals.selection.stroke.color
            );
            assert!(
                contrast_ratio(frame.stroke.color, frame.fill) >= 3.0,
                "selected outline must contrast with the selected fill"
            );
            assert!(
                contrast_ratio(
                    frame.stroke.color,
                    style.visuals.widgets.noninteractive.weak_bg_fill
                ) >= 3.0,
                "selected outline must contrast with the surrounding surface"
            );
        }
    }

    #[test]
    fn frameless_selected_buttons_do_not_gain_a_border() {
        let style = configured_style(false);
        let ctx = Context::default();
        let stack = test_stack();
        let mut classes = Classes::default();
        classes.add_class(Button::CLASS_SELECTED);
        classes.add_class(Button::CLASS_NO_FRAME);
        let selected = SelectedButtonStyle.style(&style_args(
            &ctx,
            &style,
            &classes,
            &stack,
            WidgetState::Inactive,
        ));
        assert_eq!(selected.atom_layout.frame.stroke.width, 0.0);
    }

    #[test]
    fn high_contrast_style_uses_system_colors_and_keeps_typography() {
        let colors = SystemColors {
            surface: Color32::BLACK,
            ink: Color32::WHITE,
            control: rgb(0x20, 0x20, 0x20),
            control_ink: Color32::WHITE,
            accent: rgb(0xff, 0xff, 0x00),
            on_accent: Color32::BLACK,
        };
        let mut style = egui::Style::default();
        configure_high_contrast_style_with_colors(&mut style, true, colors);
        assert_eq!(
            style.visuals.widgets.noninteractive.weak_bg_fill,
            colors.surface
        );
        assert_eq!(
            style.visuals.widgets.noninteractive.bg_stroke.color,
            colors.ink
        );
        assert_eq!(style.visuals.selection.bg_fill, colors.accent);
        assert_eq!(
            style.text_styles[&TextStyle::Body].family,
            FontFamily::Name(UI_FONT_FAMILY.into())
        );
        let frame = card_frame(&style);
        assert_eq!(frame.fill, colors.surface);
        assert_eq!(frame.stroke, Stroke::new(1.0, colors.ink));
    }

    #[test]
    fn high_contrast_selected_outline_contrasts_fill_and_surface() {
        let colors = SystemColors {
            surface: Color32::BLACK,
            ink: Color32::WHITE,
            control: rgb(0x20, 0x20, 0x20),
            control_ink: Color32::WHITE,
            accent: rgb(0xff, 0xff, 0x00),
            on_accent: Color32::BLACK,
        };
        let mut style = egui::Style::default();
        configure_high_contrast_style_with_colors(&mut style, false, colors);
        let ctx = Context::default();
        let stack = test_stack();
        let mut classes = Classes::default();
        classes.add_class(Button::CLASS_SELECTED);
        classes.add_class(Button::CLASS_FRAME);
        let selected = SelectedButtonStyle.style(&style_args(
            &ctx,
            &style,
            &classes,
            &stack,
            WidgetState::Inactive,
        ));
        let outline = selected.atom_layout.frame.stroke.color;
        assert!(contrast_ratio(outline, colors.accent) >= 3.0);
        assert!(contrast_ratio(outline, colors.surface) >= 3.0);
    }

    #[test]
    fn optional_fonts_use_separate_regular_and_semibold_families() {
        let bytes = valid_font_bytes();
        let fonts = font_inserts_from_optional(Some(bytes.clone()), Some(bytes));
        assert_eq!(fonts.len(), 2);
        assert_eq!(
            fonts[0].families[0].family,
            FontFamily::Name(UI_FONT_FAMILY.into())
        );
        assert_eq!(
            fonts[1].families[0].family,
            FontFamily::Name(UI_EMPHASIS_FONT_FAMILY.into())
        );
        assert_eq!(fonts[0].families[0].priority, FontPriority::Highest);
        assert_eq!(fonts[1].families[0].priority, FontPriority::Highest);

        let ctx = Context::default();
        assert!(install_fonts_once(&ctx, &fonts));
        ctx.fonts_mut(|installed| {
            assert!(installed.has_glyph(
                &FontId::new(13.0, FontFamily::Name(UI_FONT_FAMILY.into())),
                'A'
            ));
            assert!(installed.has_glyph(
                &FontId::new(13.0, FontFamily::Name(UI_EMPHASIS_FONT_FAMILY.into())),
                'A'
            ));
        });
    }

    #[test]
    fn partial_font_availability_skips_the_entire_custom_plan() {
        let bytes = valid_font_bytes();
        assert!(font_inserts_from_optional(Some(bytes.clone()), None).is_empty());
        assert!(font_inserts_from_optional(None, Some(bytes)).is_empty());
    }

    #[test]
    fn missing_system_fonts_leave_the_default_font_plan_available() {
        let missing = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/gui/design.rs/tests/fonts");
        assert!(font_inserts_from_dir(&missing).is_empty());
        let mut style = egui::Style::default();
        configure_text_styles(&mut style, false);
        assert_eq!(
            style.text_styles[&TextStyle::Body].family,
            FontFamily::Proportional
        );
        assert_eq!(style.text_styles[&TextStyle::Small].size, 11.0);
        assert_eq!(style.text_styles[&TextStyle::Heading].size, 20.0);
    }

    #[test]
    fn repeated_apply_does_not_duplicate_fonts_before_the_first_pass() {
        let ctx = Context::default();
        apply(&ctx);
        let font_count = ctx.fonts(|fonts| fonts.definitions().font_data.len());
        apply(&ctx);
        assert_eq!(
            ctx.fonts(|fonts| fonts.definitions().font_data.len()),
            font_count
        );
    }

    #[cfg(windows)]
    #[test]
    fn mock_system_font_provider_handles_cjk_after_custom_font_install() {
        let windows_dir = std::env::var_os("WINDIR")
            .or_else(|| std::env::var_os("SystemRoot"))
            .map(PathBuf::from)
            .expect("Windows must provide a system directory");
        let Ok(cjk_bytes) = fs::read(windows_dir.join("Fonts").join("msyh.ttc")) else {
            return;
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let provider_calls = Arc::clone(&calls);
        let ctx = Context::default();
        ctx.add_font_provider(Arc::new(move |request: &egui::FallbackRequest<'_>| {
            if request.cluster.starts_with('中') {
                provider_calls.fetch_add(1, Ordering::Relaxed);
                Some(font_insert("Mock CJK", cjk_bytes.clone(), "Mock CJK"))
            } else {
                None
            }
        }));
        let fonts = font_inserts_from_optional(Some(valid_font_bytes()), Some(valid_font_bytes()));
        assert!(install_fonts_once(&ctx, &fonts));
        ctx.fonts_mut(|installed| {
            assert!(installed.has_glyph(
                &FontId::new(13.0, FontFamily::Name(UI_FONT_FAMILY.into())),
                '中'
            ));
        });
        assert!(calls.load(Ordering::Relaxed) > 0);
    }
}
