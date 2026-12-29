//! View-only state of the later 表格 features, kept in one field so the
//! view literal stays short, and their dialogs behind one [`Dlg::X`]
//! variant (title, width, body and 确定 are dispatched here).

use super::*;
use pureoffice_sheet::calc::types::Style;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct ViewExt {
    /// 格式刷: the picked styles and whether it stays on (double-click).
    pub brush: Option<(Vec<Vec<Style>>, bool)>,
    /// The selected picture / shape (index into `wb.x.drawings`).
    pub drawing: Option<usize>,
    pub draw_drag: Option<super::drawings_ui::DrawDrag>,
    /// Decoded pictures by (data pointer, length).
    pub images: HashMap<(usize, usize), Option<Arc<RenderImage>>>,
    /// 追踪引用 / 从属单元格 arrows (gone with the next edit).
    pub arrows: Vec<super::audit_ui::Arrow>,
    /// What the status note says about the last thing typed (gone with the next entry).
    pub input_note: Option<gpui::SharedString>,
    /// The selected 切片器 and its drag.
    pub slicer: Option<usize>,
    pub slicer_drag: Option<super::slicers_ui::SlicerDrag>,
    /// 分页预览: a boundary being dragged, and the last laid-out rows / columns.
    pub break_drag: Option<super::pagebreak_ui::BreakDrag>,
    pub laid: (Vec<(i32, f32, f32)>, Vec<(i32, f32, f32)>),
    /// 拼写检查: the dialog, the right-click menu and the squiggled cells.
    pub spell: super::spell_ui::SpellUi,
    /// 查找 and the numbers in the status bar.
    pub scans: super::scans::Scans,
}

/// The dialogs of the later features.
pub enum XDialog {
    ShapeText(super::drawings_ui::ShapeTextDialog),
    PrintSetup(super::layout_ui::PrintSetupDialog),
    Protect(super::protect_ui::ProtectDialog),
    Unprotect(super::protect_ui::UnprotectDialog),
    Subtotal(super::outline_ui::SubtotalDialog),
    Table(super::tables_ui::TableDialog),
    Errors(super::audit_ui::ErrorsDialog),
    AdvFilter(super::whatif_ui::AdvFilterDialog),
    GoalSeek(super::whatif_ui::GoalSeekDialog),
    DataTable(super::whatif_ui::DataTableDialog),
    Spark(super::sparklines_ui::SparkDialog),
    Slicer(super::slicers_ui::SlicerDialog),
}

impl XDialog {
    pub(super) fn title(&self) -> &'static str {
        match self {
            XDialog::ShapeText(_) => crate::settings::tr("编辑文字", "Edit text"),
            XDialog::PrintSetup(_) => crate::settings::tr("打印标题和页眉页脚", "Print Titles, Header & Footer"),
            XDialog::Protect(d) if d.book() => crate::settings::tr("保护工作簿", "Protect Workbook"),
            XDialog::Protect(_) => crate::settings::tr("保护工作表", "Protect Sheet"),
            XDialog::Unprotect(d) if d.book() => crate::settings::tr("撤销工作簿保护", "Unprotect Workbook"),
            XDialog::Unprotect(_) => crate::settings::tr("撤销工作表保护", "Unprotect Sheet"),
            XDialog::Subtotal(_) => crate::settings::tr("分类汇总", "Subtotal"),
            XDialog::Table(_) => crate::settings::tr("创建表", "Create Table"),
            XDialog::Errors(_) => crate::settings::tr("错误检查", "Error Checking"),
            XDialog::AdvFilter(_) => crate::settings::tr("高级筛选", "Advanced Filter"),
            XDialog::GoalSeek(_) => crate::settings::tr("单变量求解", "Goal Seek"),
            XDialog::DataTable(_) => crate::settings::tr("模拟运算表", "Data Table"),
            XDialog::Spark(_) => crate::settings::tr("创建迷你图", "Create Sparklines"),
            XDialog::Slicer(_) => crate::settings::tr("插入切片器", "Insert Slicers"),
        }
    }
    pub(super) fn ok_id(&self) -> &'static str {
        match self {
            XDialog::ShapeText(_) => "shape-text-ok",
            XDialog::PrintSetup(_) => "print-setup-ok",
            XDialog::Protect(_) => "protect-ok",
            XDialog::Unprotect(_) => "unprotect-ok",
            XDialog::Subtotal(_) => "subtotal-ok",
            XDialog::Table(_) => "table-ok",
            XDialog::Errors(_) => "errors-ok",
            XDialog::AdvFilter(_) => "adv-filter-ok",
            XDialog::GoalSeek(_) => "goal-seek-ok",
            XDialog::DataTable(_) => "data-table-ok",
            XDialog::Spark(_) => "spark-ok",
            XDialog::Slicer(_) => "slicer-ok",
        }
    }
    pub(super) fn width(&self, _viewport: f32) -> f32 {
        match self {
            XDialog::ShapeText(_) => 420.,
            XDialog::PrintSetup(_) => (_viewport - 32.).min(600.),
            XDialog::Protect(d) if !d.book() => (_viewport - 32.).min(560.),
            XDialog::Protect(_) | XDialog::Unprotect(_) => 400.,
            XDialog::Subtotal(_) => (_viewport - 32.).min(520.),
            XDialog::Table(_) => 400.,
            XDialog::Errors(_) => (_viewport - 32.).min(560.),
            XDialog::AdvFilter(_) => (_viewport - 32.).min(480.),
            XDialog::GoalSeek(_) | XDialog::DataTable(_) => 360.,
            XDialog::Spark(_) => 400.,
            XDialog::Slicer(_) => 320.,
        }
    }
    pub(super) fn ok_label(&self) -> &'static str {
        crate::settings::tr("确定", "OK")
    }
}

impl SheetView {
    pub(super) fn x_dialog(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::X(d)) = &self.dlg else { return div().into_any_element() };
        match d {
            XDialog::ShapeText(_) => self.shape_text_dialog(cx),
            XDialog::PrintSetup(_) => self.print_setup_dialog(cx),
            XDialog::Protect(_) | XDialog::Unprotect(_) => self.protect_dialog(cx),
            XDialog::Subtotal(_) => self.subtotal_dialog(cx),
            XDialog::Table(_) => self.table_dialog(cx),
            XDialog::Errors(_) => self.errors_dialog(cx),
            XDialog::AdvFilter(_) => self.adv_filter_dialog(cx),
            XDialog::GoalSeek(_) => self.goal_seek_dialog(cx),
            XDialog::DataTable(_) => self.data_table_dialog(cx),
            XDialog::Spark(_) => self.spark_dialog(cx),
            XDialog::Slicer(_) => self.slicer_dialog(cx),
        }
    }

    pub(super) fn apply_x_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::X(d)) = &self.dlg else { return };
        match d {
            XDialog::ShapeText(_) => self.apply_shape_text(window, cx),
            XDialog::PrintSetup(_) => self.apply_print_setup(window, cx),
            XDialog::Protect(_) | XDialog::Unprotect(_) => self.apply_protect(window, cx),
            XDialog::Subtotal(_) => self.apply_subtotal(window, cx),
            XDialog::Table(_) => self.apply_table(window, cx),
            XDialog::Errors(_) => self.close_dlg(window, cx),
            XDialog::AdvFilter(_) => self.apply_adv_filter(window, cx),
            XDialog::GoalSeek(_) => self.apply_goal_seek(window, cx),
            XDialog::DataTable(_) => self.apply_data_table(window, cx),
            XDialog::Spark(_) => self.apply_sparklines(window, cx),
            XDialog::Slicer(_) => self.apply_slicer(window, cx),
        }
    }

    /// A dialog text field that submits / cancels the dialog.
    pub(super) fn x_field(&mut self, placeholder: &'static str, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextField> {
        let f = cx.new(|cx| { let mut f = TextField::new(placeholder, cx); f.set_text(text, cx); f });
        self._subs.push(cx.subscribe_in(&f, window, |v, _, ev: &TextFieldEvent, w, cx| match ev {
            TextFieldEvent::Submit => v.apply_x_dialog(w, cx),
            TextFieldEvent::Cancel => v.close_dlg(w, cx),
            _ => cx.notify(),
        }));
        f
    }
}
