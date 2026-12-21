//! Routes `DialogResult::Form` (the declared dialogs of the newer 文字
//! commands) to the feature that opened it, by dialog id.

use super::WriterView;
use super::dialogs::FormValues;
use gpui::*;

impl WriterView {
    pub(super) fn apply_form(&mut self, v: &FormValues, window: &mut Window, cx: &mut Context<Self>) {
        match v.id {
            "dlg-shape" => self.apply_shape_form(v, cx),
            "dlg-chart" => self.apply_chart_form(v, cx),
            "dlg-watermark" => self.apply_watermark_form(v, cx),
            "dlg-page-borders" => self.apply_borders_form(v, cx),
            "dlg-columns" => self.apply_columns_form(v, cx),
            "dlg-style" => self.apply_style_form(v, cx),
            "dlg-tabs" => self.apply_tabs_form(v, window, cx),
            "dlg-bookmark" => self.apply_bookmark_form(v, window, cx),
            "dlg-crossref" => self.apply_crossref_form(v, window, cx),
            "dlg-caption-x" => self.apply_caption_x_form(v, cx),
            "dlg-para-border" => self.apply_para_border_form(v, cx),
            "dlg-drop-cap" => self.apply_drop_cap_form(v, cx),
            "dlg-char-spacing" => self.apply_char_spacing_form(v, cx),
            "dlg-index-mark" => self.apply_mark_index_form(v, cx),
            "dlg-index" => self.apply_insert_index_form(v, cx),
            "dlg-autocorrect" => self.apply_autocorrect_form(v, cx),
            "dlg-ruby" => self.apply_ruby_form(v, cx),
            "dlg-enclose" => self.apply_enclose_form(v, cx),
            _ => {}
        }
    }
}
