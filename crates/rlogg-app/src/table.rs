//! Virtualized log table.
//!
//! egui's `ScrollArea` uses `f32` offsets, which loses precision with tens of millions of rows.
//! This widget keeps the scroll position as a fractional row index (`f64`), paints only the
//! visible rows and draws its own scrollbars (with search hit and bookmark markers).

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Pos2, Rect, Sense, Stroke, Ui,
    pos2, text::LayoutJob, vec2,
};
use rlogg_core::dataset::{LINE_COLUMN, SOURCE_COLUMN};
use rlogg_core::filter::{ColumnFilter, FilterOp};
use rlogg_core::highlight::Style;

use crate::tab::{CachedRow, Tab};
use crate::theme::{Palette, rule_bg, rule_fg};

/// Things the table asks its owner to do.
pub enum Action {
    /// Add a column filter.
    Filter(ColumnFilter),
    /// Add a quick highlight for a text.
    QuickHighlight(String),
    /// Search for a text.
    Search(String),
    /// Show the detail pane.
    ShowDetail,
    /// Copy the selection.
    Copy,
}

const SCROLLBAR: f32 = 10.0;
const GUTTER: f32 = 6.0;
const MAX_CELL_CHARS: usize = 2000;

/// Distinct color per merged file.
pub fn source_color(member: usize) -> Color32 {
    const COLORS: [Color32; 8] = [
        Color32::from_rgb(0x5b, 0x8d, 0xef),
        Color32::from_rgb(0xe0, 0x8f, 0x3c),
        Color32::from_rgb(0x3d, 0xc2, 0x8c),
        Color32::from_rgb(0xc5, 0x6c, 0xf0),
        Color32::from_rgb(0xef, 0x5b, 0x8d),
        Color32::from_rgb(0x2f, 0xc6, 0xd6),
        Color32::from_rgb(0xd6, 0xc8, 0x2f),
        Color32::from_rgb(0x9a, 0xa5, 0xb1),
    ];
    COLORS[member % COLORS.len()]
}

/// Row height for a font size.
pub fn row_height(ui: &Ui, font_size: f32) -> f32 {
    let font = FontId::monospace(font_size);
    (ui.fonts_mut(|f| f.row_height(&font)) + 6.0).round()
}

#[derive(Clone)]
struct ContextTarget {
    column: String,
    value: String,
}

/// Show the table for `tab`. Returns requested actions.
pub fn show(ui: &mut Ui, tab: &mut Tab, pal: &Palette, font_size: f32) -> Vec<Action> {
    let mut actions = Vec::new();
    let full = ui.available_rect_before_wrap();
    ui.advance_cursor_after_rect(full);
    let id = Id::unique(("log-table", tab.id));
    let font = FontId::monospace(font_size);
    let header_font = FontId::proportional(font_size);
    let row_h = row_height(ui, font_size);
    let header_h = row_h + 4.0;
    let painter_full = ui.painter_at(full);
    painter_full.rect_filled(full, CornerRadius::ZERO, pal.table_bg);

    let Some(ds) = tab.dataset().cloned() else {
        painter_full.text(
            full.center(),
            Align2::CENTER_CENTER,
            "Loading…",
            FontId::proportional(16.0),
            pal.weak,
        );
        return actions;
    };
    let n = tab.row_count();
    let names = ds.column_names().to_vec();

    // --- layout ---------------------------------------------------------------------------
    let visible: Vec<usize> = (0..tab.columns.len())
        .filter(|&i| tab.columns[i].visible)
        .collect();
    let avail_w = full.width() - SCROLLBAR;
    let mut widths: Vec<f32> = visible
        .iter()
        .map(|&i| tab.columns[i].width.max(24.0))
        .collect();
    let sum: f32 = widths.iter().sum();
    if let Some(last) = widths.last_mut()
        && sum < avail_w
    {
        *last += avail_w - sum;
    }
    let total_w: f32 = widths.iter().sum();
    let need_h = total_w > avail_w + 0.5;
    let header = Rect::from_min_max(
        full.min,
        pos2(full.max.x - SCROLLBAR, full.min.y + header_h),
    );
    let body = Rect::from_min_max(
        pos2(full.min.x, header.max.y),
        pos2(
            full.max.x - SCROLLBAR,
            full.max.y - if need_h { SCROLLBAR } else { 0.0 },
        ),
    );
    let vbar = Rect::from_min_max(pos2(body.max.x, body.min.y), pos2(full.max.x, body.max.y));
    let hbar = Rect::from_min_max(pos2(full.min.x, body.max.y), pos2(body.max.x, full.max.y));
    let max_h = (total_w - body.width()).max(0.0);
    tab.table.h_offset = tab.table.h_offset.clamp(0.0, max_h);

    // --- scrolling ------------------------------------------------------------------------
    let vis_rows = f64::from((body.height() / row_h).max(1.0));
    let max_top = (n as f64 - vis_rows.floor()).max(0.0);
    let body_resp = ui.interact(body, id.with("body"), Sense::click_and_drag());
    let pointer_over = ui.rect_contains_pointer(full);
    if pointer_over {
        let (delta, shift) = ui.input(|i| (i.smooth_scroll_delta, i.modifiers.shift));
        let (dx, dy) = if shift && delta.x == 0.0 {
            (delta.y, 0.0)
        } else {
            (delta.x, delta.y)
        };
        if dy != 0.0 {
            tab.table.top -= f64::from(dy / row_h);
            if dy > 0.0 {
                tab.table.follow = false;
            }
        }
        if dx != 0.0 {
            tab.table.h_offset = (tab.table.h_offset - dx).clamp(0.0, max_h);
        }
    }
    if let Some(p) = tab.table.scroll_to.take() {
        let p = p as f64;
        if p < tab.table.top {
            tab.table.top = p;
        } else if p + 1.0 > tab.table.top + vis_rows.floor() {
            tab.table.top = p + 1.0 - vis_rows.floor();
        }
    }
    if tab.table.follow {
        tab.table.top = max_top;
    }
    tab.table.top = tab.table.top.clamp(0.0, max_top);
    if tab.tail && !tab.table.follow && max_top > 0.0 && tab.table.top >= max_top - 0.001 {
        // scrolled to the end again: resume following
        tab.table.follow = true;
    }

    // --- rows -----------------------------------------------------------------------------
    let first = tab.table.top.floor() as u64;
    let frac = (tab.table.top - first as f64) as f32;
    let count = (vis_rows.ceil() as u64 + 2).min(n.saturating_sub(first));
    let rows = tab.rows(first, count);
    let col_index: Vec<Option<usize>> = visible
        .iter()
        .map(|&i| names.iter().position(|n| *n == tab.columns[i].name))
        .collect();
    let selection = tab.selection();
    let painter = ui.painter_at(body);
    let x0 = body.left() - tab.table.h_offset;
    let last_vi = visible.len().saturating_sub(1);
    for (k, row) in rows.iter().enumerate() {
        let pos = first + k as u64;
        let y = body.top() + (k as f32 - frac) * row_h;
        let rrect = Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), row_h));
        if pos % 2 == 1 {
            painter.rect_filled(rrect, CornerRadius::ZERO, pal.stripe);
        }
        let Some(row) = row else { continue };
        let style = row.row_style.unwrap_or_default();
        if let Some(bg) = style.bg {
            painter.rect_filled(rrect, CornerRadius::ZERO, rule_bg(bg));
        }
        if selection.as_ref().is_some_and(|s| s.contains(&pos)) {
            painter.rect_filled(rrect, CornerRadius::ZERO, pal.selection);
        }
        if tab
            .bookmarks
            .contains(&(row.record.row.member, row.record.first_line))
        {
            painter.rect_filled(
                Rect::from_min_size(rrect.min, vec2(3.0, row_h)),
                CornerRadius::ZERO,
                pal.bookmark,
            );
            painter.rect_filled(rrect, CornerRadius::ZERO, pal.bookmark.gamma_multiply(0.12));
        }
        let mut x = x0;
        for (vi, &w) in widths.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(x, y), vec2(w, row_h));
            x += w;
            if cell.right() < body.left() || cell.left() > body.right() {
                continue;
            }
            let Some(ci) = col_index[vi] else { continue };
            let suffix = (vi == last_vi && row.record.line_count > 1)
                .then(|| format!("   ↵ +{}", row.record.line_count - 1));
            if names[ci] == SOURCE_COLUMN {
                // per-file color tag
                let tag = source_color(row.record.row.member);
                painter.rect_filled(
                    Rect::from_min_size(pos2(cell.left() + 5.0, y + 4.0), vec2(3.0, row_h - 8.0)),
                    CornerRadius::same(1),
                    tag,
                );
            }
            paint_cell(
                &painter,
                cell,
                row,
                ci,
                names[ci] == LINE_COLUMN,
                names[ci] == SOURCE_COLUMN,
                &style,
                suffix.as_deref(),
                &font,
                pal,
            );
        }
    }
    if n == 0 {
        let msg = if !ds.is_ready() {
            "Indexing…"
        } else if tab.result.rows.is_some() {
            if tab.result.complete {
                "No matching rows"
            } else {
                "Filtering…"
            }
        } else {
            "Empty file"
        };
        painter.text(
            body.center(),
            Align2::CENTER_CENTER,
            msg,
            FontId::proportional(15.0),
            pal.weak,
        );
    }

    // --- body interaction -----------------------------------------------------------------
    let row_at = |p: Pos2| -> u64 {
        let r = tab.table.top + f64::from((p.y - body.top()) / row_h);
        r.max(0.0) as u64
    };
    let col_at = |p: Pos2| -> Option<usize> {
        let mut x = x0;
        for (vi, &w) in widths.iter().enumerate() {
            if p.x >= x && p.x < x + w {
                return col_index[vi];
            }
            x += w;
        }
        None
    };
    if body_resp.clicked() || body_resp.secondary_clicked() || body_resp.drag_started() {
        tab.table.focus = true;
    }
    if body_resp.clicked_elsewhere() && !body_resp.context_menu_opened() {
        tab.table.focus = false;
    }
    if let Some(p) = body_resp.interact_pointer_pos() {
        let r = row_at(p);
        if r < n {
            let shift = ui.input(|i| i.modifiers.shift);
            if body_resp.clicked() {
                if p.x < body.left() + GUTTER {
                    tab.select(r, false);
                    tab.toggle_bookmarks();
                } else {
                    tab.select(r, shift);
                }
            } else if body_resp.secondary_clicked() {
                if !tab.selection().is_some_and(|s| s.contains(&r)) {
                    tab.select(r, false);
                }
                let target = col_at(p).and_then(|ci| {
                    let rows = tab.rows(r, 1);
                    let row = rows.first()?.as_ref()?;
                    Some(ContextTarget {
                        column: names[ci].clone(),
                        value: row.record.cells[ci].clone(),
                    })
                });
                ui.data_mut(|d| d.insert_temp(id.with("ctx"), target));
            } else if body_resp.drag_started() {
                tab.select(r, shift);
            } else if body_resp.dragged() {
                tab.select(r, true);
            }
            if body_resp.double_clicked() {
                actions.push(Action::ShowDetail);
            }
        }
        if body_resp.dragged() {
            // auto-scroll while selecting beyond the edges
            if p.y < body.top() {
                tab.table.top -= 1.0;
            } else if p.y > body.bottom() {
                tab.table.top += 1.0;
            }
        }
    }
    body_resp.context_menu(|ui| {
        let target: Option<ContextTarget> = ui.data(|d| d.get_temp(id.with("ctx"))).flatten();
        if ui.button("Copy").clicked() {
            actions.push(Action::Copy);
            ui.close();
        }
        if let Some(t) = &target
            && ui.button("Copy cell value").clicked()
        {
            ui.ctx().copy_text(t.value.clone());
            ui.close();
        }
        if ui.button("Toggle bookmark").clicked() {
            tab.toggle_bookmarks();
            ui.close();
        }
        if ui.button("Show details").clicked() {
            actions.push(Action::ShowDetail);
            ui.close();
        }
        if let Some(t) = target.filter(|t| !t.value.trim().is_empty()) {
            ui.separator();
            let short: String = t.value.chars().take(40).collect();
            if ui
                .button(format!("Show only {} = \"{short}\"", t.column))
                .clicked()
            {
                actions.push(Action::Filter(ColumnFilter {
                    column: t.column.clone(),
                    op: FilterOp::Equals,
                    value: t.value.clone(),
                    case_sensitive: true,
                    enabled: true,
                }));
                ui.close();
            }
            if ui
                .button(format!("Hide {} = \"{short}\"", t.column))
                .clicked()
            {
                actions.push(Action::Filter(ColumnFilter {
                    column: t.column.clone(),
                    op: FilterOp::NotEquals,
                    value: t.value.clone(),
                    case_sensitive: true,
                    enabled: true,
                }));
                ui.close();
            }
            if ui.button(format!("Highlight \"{short}\"")).clicked() {
                actions.push(Action::QuickHighlight(t.value.clone()));
                ui.close();
            }
            if ui.button(format!("Search \"{short}\"")).clicked() {
                actions.push(Action::Search(t.value.clone()));
                ui.close();
            }
        }
    });

    // --- header ---------------------------------------------------------------------------
    painter_full.rect_filled(header, CornerRadius::ZERO, pal.header_bg);
    painter_full.line_segment(
        [
            pos2(full.left(), header.bottom()),
            pos2(full.right(), header.bottom()),
        ],
        Stroke::new(1.0, pal.grid),
    );
    let hpainter = ui.painter_at(header);
    let mut x = x0;
    let mut bounds = Vec::with_capacity(visible.len());
    for (vi, &ci) in visible.iter().enumerate() {
        let w = widths[vi];
        let cell = Rect::from_min_size(pos2(x, header.top()), vec2(w, header_h));
        bounds.push((x, x + w));
        x += w;
        if cell.right() < header.left() || cell.left() > header.right() {
            continue;
        }
        let name = tab.columns[ci].name.clone();
        let sort_mark = match &tab.sort {
            Some((s, false)) if *s == name => "  ▲",
            Some((s, true)) if *s == name => "  ▼",
            _ => "",
        };
        let label = if name == LINE_COLUMN {
            "#".to_string()
        } else {
            name.clone()
        };
        let clip = cell.shrink2(vec2(4.0, 0.0)).intersect(header);
        hpainter.with_clip_rect(clip).text(
            pos2(cell.left() + 8.0, cell.center().y),
            Align2::LEFT_CENTER,
            format!("{label}{sort_mark}"),
            header_font.clone(),
            if sort_mark.is_empty() {
                pal.weak
            } else {
                pal.accent
            },
        );
        hpainter.line_segment(
            [
                pos2(cell.right(), cell.top() + 5.0),
                pos2(cell.right(), cell.bottom() - 5.0),
            ],
            Stroke::new(1.0, pal.grid),
        );
        let resp = ui.interact(
            cell.intersect(header),
            id.with(("hdr", &name)),
            Sense::click_and_drag(),
        );
        let handle = Rect::from_min_max(
            pos2(cell.right() - 4.0, cell.top()),
            pos2(cell.right() + 4.0, cell.bottom()),
        );
        let hresp = ui.interact(handle, id.with(("resize", &name)), Sense::click_and_drag());
        if hresp.hovered() || hresp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeColumn);
        }
        if hresp.dragged() {
            let base = if vi == last_vi {
                w
            } else {
                tab.columns[ci].width
            };
            tab.columns[ci].width = (base + hresp.drag_delta().x).max(30.0);
        }
        if hresp.double_clicked() {
            tab.columns[ci].width = autofit(ui, &rows, col_index[vi], &font, &header_font, &label);
        }
        if resp.clicked() {
            tab.sort = match &tab.sort {
                Some((s, false)) if *s == name => Some((name.clone(), true)),
                Some((s, true)) if *s == name => None,
                _ => Some((name.clone(), false)),
            };
        }
        if resp.drag_started() {
            tab.table.drag_col = Some(vi);
        }
        if resp.hovered() && tab.table.drag_col.is_none() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        resp.context_menu(|ui| header_menu(ui, tab, ci));
    }
    // column drag & drop
    if let Some(src) = tab.table.drag_col {
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let released = ui.input(|i| i.pointer.any_released());
        if let Some(p) = pointer {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            let target = bounds
                .iter()
                .position(|(a, b)| p.x < (a + b) / 2.0)
                .unwrap_or(bounds.len());
            let line_x = bounds
                .get(target)
                .map_or_else(|| bounds.last().map_or(x0, |b| b.1), |b| b.0);
            painter_full.line_segment(
                [pos2(line_x, header.top()), pos2(line_x, body.bottom())],
                Stroke::new(2.0, pal.accent),
            );
            if released {
                let from = visible[src];
                let to_vis = target.min(visible.len());
                if to_vis != src && to_vis != src + 1 {
                    let col = tab.columns.remove(from);
                    // translate visible target index into an index of `columns`
                    let insert_at = if to_vis >= visible.len() {
                        tab.columns.len()
                    } else {
                        let t = visible[to_vis];
                        if t > from { t - 1 } else { t }
                    };
                    tab.columns.insert(insert_at, col);
                }
                tab.table.drag_col = None;
            }
        } else if released {
            tab.table.drag_col = None;
        }
        if !ui.input(|i| i.pointer.primary_down()) && !released {
            tab.table.drag_col = None;
        }
    }

    // --- scrollbars -----------------------------------------------------------------------
    painter_full.rect_filled(vbar, CornerRadius::ZERO, pal.header_bg.gamma_multiply(0.6));
    if n > 0 {
        let h = vbar.height();
        let mark = |pos: u64| vbar.top() + (pos as f32 / n as f32) * h;
        // overview markers: search hits and bookmarks
        let hits = &tab.result.hits;
        let step = (hits.len() / 400).max(1);
        for p in hits.iter().step_by(step) {
            let y = mark(*p);
            painter_full.rect_filled(
                Rect::from_min_size(pos2(vbar.left(), y), vec2(SCROLLBAR, 2.0)),
                CornerRadius::ZERO,
                pal.search_bg,
            );
        }
        for p in tab.bookmark_positions() {
            let y = mark(p);
            painter_full.rect_filled(
                Rect::from_min_size(pos2(vbar.left(), y), vec2(SCROLLBAR, 2.0)),
                CornerRadius::ZERO,
                pal.bookmark,
            );
        }
    }
    if max_top > 0.0 {
        let track = vbar.height();
        let thumb_h = (track * (vis_rows / n as f64) as f32).clamp(24.0, track);
        let t = (tab.table.top / max_top) as f32;
        let thumb = Rect::from_min_size(
            pos2(vbar.left() + 2.0, vbar.top() + (track - thumb_h) * t),
            vec2(SCROLLBAR - 4.0, thumb_h),
        );
        let resp = ui.interact(vbar, id.with("vbar"), Sense::click_and_drag());
        if let Some(p) = resp.interact_pointer_pos() {
            if resp.drag_started() || resp.clicked() {
                tab.table.v_grab = Some(if thumb.contains(p) {
                    p.y - thumb.top()
                } else {
                    thumb_h / 2.0
                });
            }
            if let Some(g) = tab.table.v_grab
                && (resp.dragged() || resp.clicked())
            {
                let tt = ((p.y - g - vbar.top()) / (track - thumb_h)).clamp(0.0, 1.0);
                tab.table.top = f64::from(tt) * max_top;
                tab.table.follow = tab.tail && tt >= 1.0;
            }
        }
        if resp.drag_stopped() {
            tab.table.v_grab = None;
        }
        let active = resp.hovered() || resp.dragged();
        painter_full.rect_filled(
            thumb,
            CornerRadius::same(4),
            pal.weak.gamma_multiply(if active { 0.9 } else { 0.55 }),
        );
    }
    if need_h {
        painter_full.rect_filled(hbar, CornerRadius::ZERO, pal.header_bg.gamma_multiply(0.6));
        let track = hbar.width();
        let thumb_w = (track * body.width() / total_w).clamp(24.0, track);
        let t = if max_h > 0.0 {
            tab.table.h_offset / max_h
        } else {
            0.0
        };
        let thumb = Rect::from_min_size(
            pos2(hbar.left() + (track - thumb_w) * t, hbar.top() + 2.0),
            vec2(thumb_w, SCROLLBAR - 4.0),
        );
        let resp = ui.interact(hbar, id.with("hbar"), Sense::click_and_drag());
        if let Some(p) = resp.interact_pointer_pos() {
            if resp.drag_started() || resp.clicked() {
                tab.table.h_grab = Some(if thumb.contains(p) {
                    p.x - thumb.left()
                } else {
                    thumb_w / 2.0
                });
            }
            if let Some(g) = tab.table.h_grab
                && (resp.dragged() || resp.clicked())
            {
                let tt = ((p.x - g - hbar.left()) / (track - thumb_w)).clamp(0.0, 1.0);
                tab.table.h_offset = tt * max_h;
            }
        }
        if resp.drag_stopped() {
            tab.table.h_grab = None;
        }
        let active = resp.hovered() || resp.dragged();
        painter_full.rect_filled(
            thumb,
            CornerRadius::same(4),
            pal.weak.gamma_multiply(if active { 0.9 } else { 0.55 }),
        );
    }
    actions
}

fn header_menu(ui: &mut Ui, tab: &mut Tab, ci: usize) {
    let name = tab.columns[ci].name.clone();
    if ui.button("Sort ascending").clicked() {
        tab.sort = Some((name.clone(), false));
        ui.close();
    }
    if ui.button("Sort descending").clicked() {
        tab.sort = Some((name.clone(), true));
        ui.close();
    }
    if tab.sort.is_some() && ui.button("Clear sort").clicked() {
        tab.sort = None;
        ui.close();
    }
    ui.separator();
    if ui.button(format!("Hide \"{name}\"")).clicked() {
        if tab.columns.iter().filter(|c| c.visible).count() > 1 {
            tab.columns[ci].visible = false;
        }
        ui.close();
    }
    ui.menu_button("Columns", |ui| columns_menu(ui, tab));
    if ui.button("Filter on this column…").clicked() {
        tab.new_filter.column = name;
        ui.data_mut(|d| d.insert_temp(Id::unique(("open-filter", tab.id)), true));
        ui.close();
    }
}

/// Checkbox list of all columns plus reset.
pub fn columns_menu(ui: &mut Ui, tab: &mut Tab) {
    let visible_count = tab.columns.iter().filter(|c| c.visible).count();
    for i in 0..tab.columns.len() {
        let c = &mut tab.columns[i];
        let label = if c.name == LINE_COLUMN {
            "# (line)".to_string()
        } else {
            c.name.clone()
        };
        let was = c.visible;
        ui.checkbox(&mut c.visible, label);
        if was && !c.visible && visible_count <= 1 {
            c.visible = true;
        }
    }
    ui.separator();
    if ui.button("Reset layout").clicked() {
        tab.reset_columns();
        ui.close();
    }
}

fn autofit(
    ui: &Ui,
    rows: &[Option<std::sync::Arc<CachedRow>>],
    col: Option<usize>,
    font: &FontId,
    header_font: &FontId,
    label: &str,
) -> f32 {
    let mut w = ui.fonts_mut(|f| {
        f.layout_no_wrap(label.to_string(), header_font.clone(), Color32::WHITE)
            .size()
            .x
    }) + 36.0;
    if let Some(c) = col {
        for r in rows.iter().flatten() {
            let text: String = r.record.cells[c].chars().take(300).collect();
            let tw = ui.fonts_mut(|f| {
                f.layout_no_wrap(text, font.clone(), Color32::WHITE)
                    .size()
                    .x
            });
            w = w.max(tw + 16.0);
        }
    }
    w.clamp(30.0, 1200.0)
}

#[allow(clippy::too_many_arguments)]
fn paint_cell(
    painter: &egui::Painter,
    cell: Rect,
    row: &CachedRow,
    ci: usize,
    is_line: bool,
    is_source: bool,
    row_style: &Style,
    suffix: Option<&str>,
    font: &FontId,
    pal: &Palette,
) {
    let full_text = &row.record.cells[ci];
    let text: &str = match full_text.char_indices().nth(MAX_CELL_CHARS) {
        Some((i, _)) => &full_text[..i],
        None => full_text,
    };
    let base_fg = row_style
        .fg
        .map_or(if is_line { pal.weak } else { pal.text }, |c| {
            rule_fg(c, pal.dark)
        });
    let spans = &row.spans[ci];
    let search = &row.search[ci];

    // segment boundaries
    let mut cuts = vec![0, text.len()];
    for (r, _) in spans {
        cuts.push(r.start.min(text.len()));
        cuts.push(r.end.min(text.len()));
    }
    for r in search {
        cuts.push(r.start.min(text.len()));
        cuts.push(r.end.min(text.len()));
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut job = LayoutJob::default();
    let mut bold_job = LayoutJob::default();
    let mut any_bold = row_style.bold;
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b || !text.is_char_boundary(a) || !text.is_char_boundary(b) {
            continue;
        }
        let span = spans
            .iter()
            .find(|(r, _)| r.start <= a && b <= r.end)
            .map(|(_, s)| *s);
        let in_search = search.iter().any(|r| r.start <= a && b <= r.end);
        let st = span.unwrap_or_default();
        let fg = st.fg.map_or(base_fg, |c| rule_fg(c, pal.dark));
        let bg = if in_search {
            pal.search_bg
        } else {
            st.bg.map_or(Color32::TRANSPARENT, rule_bg)
        };
        let bold = row_style.bold || st.bold;
        any_bold |= bold;
        let underline = if row_style.underline || st.underline {
            Stroke::new(1.0, fg)
        } else {
            Stroke::NONE
        };
        let fmt = egui::TextFormat {
            font_id: font.clone(),
            color: fg,
            background: bg,
            italics: row_style.italic || st.italic,
            underline,
            ..Default::default()
        };
        bold_job.append(
            &text[a..b],
            0.0,
            egui::TextFormat {
                color: if bold { fg } else { Color32::TRANSPARENT },
                background: Color32::TRANSPARENT,
                underline: Stroke::NONE,
                ..fmt.clone()
            },
        );
        job.append(&text[a..b], 0.0, fmt);
    }
    if let Some(s) = suffix {
        job.append(
            s,
            0.0,
            egui::TextFormat::simple(font.clone(), pal.accent.gamma_multiply(0.8)),
        );
    }
    job.wrap.max_rows = 1;
    let galley = painter.layout_job(job);
    let y = cell.center().y - galley.size().y / 2.0;
    let x = if is_line {
        cell.right() - 8.0 - galley.size().x
    } else if is_source {
        cell.left() + 14.0
    } else {
        cell.left() + 8.0
    };
    let clip = cell.shrink2(vec2(4.0, 0.0)).intersect(painter.clip_rect());
    let p = painter.with_clip_rect(clip);
    p.galley(pos2(x, y), galley, base_fg);
    if any_bold {
        let g = painter.layout_job(bold_job);
        p.galley(pos2(x + 0.7, y), g, base_fg);
    }
}
