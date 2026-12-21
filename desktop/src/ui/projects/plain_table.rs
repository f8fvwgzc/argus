//! Tables of one-line texts: the tables of a database, the columns of one of them, the functions of a
//! profile. What differs is the columns ([`Kind`]); a text that is cut is whole at the mouse.

use std::marker::PhantomData;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};
use gpui_component::table::{Column, TableDelegate, TableState};

use crate::theme;
use crate::ui::sheet::{self, Col, Fit, Fitted, middle};
use crate::ui::widgets::wide_tip;

/// Which table it is.
pub trait Kind: 'static {
    const ID: &'static str;
    const COLS: &'static [Col];
    const EMPTY: &'static str;
}

/// A text, and what the mouse shows over it when that is more than the text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cell {
    pub text: SharedString,
    pub tip: Option<SharedString>,
    /// Less important than the others.
    pub quiet: bool,
}

impl<T: Into<SharedString>> From<T> for Cell {
    fn from(text: T) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

impl Cell {
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// A file with its line. Its end says more than its first folders, so a long one loses these.
    pub fn place(whole: impl Into<SharedString>) -> Self {
        let whole = whole.into();
        Self::from(end_of_path(&whole)).tip(whole).quiet()
    }
}

/// Letters of a path that fit in a column at the smallest width of the window.
const LONG_PATH: usize = 26;

fn end_of_path(path: &str) -> String {
    let mut end = path;
    while end.chars().count() > LONG_PATH
        && let Some((_, rest)) = end.split_once('/')
    {
        end = rest;
    }
    if end.len() == path.len() {
        path.into()
    } else {
        format!("…/{end}")
    }
}

pub struct PlainTable<K> {
    rows: Vec<Vec<Cell>>,
    fit: Fit,
    kind: PhantomData<K>,
}

impl<K> Default for PlainTable<K> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            fit: Fit::default(),
            kind: PhantomData,
        }
    }
}

impl<K: Kind> PlainTable<K> {
    /// Each row has a cell for each column.
    pub fn set(table: &mut TableState<Self>, rows: Vec<Vec<Cell>>, cx: &mut Context<TableState<Self>>) {
        let delegate = table.delegate_mut();
        if delegate.rows != rows {
            delegate.rows = rows;
            table.refresh(cx);
            cx.notify();
        }
    }
}

impl<K: Kind> Fitted for PlainTable<K> {
    const COLS: &'static [Col] = K::COLS;

    fn fit(&self) -> &Fit {
        &self.fit
    }

    fn fit_mut(&mut self) -> &mut Fit {
        &mut self.fit
    }

    fn total(&self) -> usize {
        self.rows.len()
    }
}

impl<K: Kind> TableDelegate for PlainTable<K> {
    fn columns_count(&self, _: &App) -> usize {
        K::COLS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.fit.rows(self.rows.len())
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        sheet::column::<Self>(&self.fit, col_ix)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(cell) = self.rows.get(row_ix).and_then(|row| row.get(col_ix)) else {
            return div().into_any_element();
        };
        let tip = cell.tip.clone().unwrap_or_else(|| cell.text.clone());
        middle(
            div()
                .id((K::ID, row_ix * K::COLS.len() + col_ix))
                .w_full()
                .truncate()
                .when(K::COLS[col_ix].number, |s| s.font_features(theme::tabular()))
                .when(col_ix == 0, |s| s.font_weight(FontWeight::MEDIUM))
                .when(cell.quiet, |s| s.text_color(p.dim))
                .when(!tip.is_empty(), |s| s.tooltip(wide_tip(tip)))
                .child(cell.text.clone()),
        )
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        Some(self.rows.get(row_ix)?.get(col_ix)?.text.clone())
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        crate::ui::cache::empty_row(K::EMPTY.into(), &theme::palette(cx))
    }

    /// The columns take the whole width; the library's spacer after them would let it scroll.
    fn render_last_empty_col(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_path_keeps_its_end_and_is_whole_in_the_tip() {
        for (path, shown) in [
            ("db/schema.sql:4", "db/schema.sql:4"),
            ("db/migrations/001_accounts.sql:11", "…/001_accounts.sql:11"),
            (
                "a_name_that_is_longer_than_the_column.sql:1",
                "a_name_that_is_longer_than_the_column.sql:1",
            ),
            ("", ""),
        ] {
            let cell = Cell::place(path);
            assert_eq!((cell.text.as_ref(), cell.tip.as_deref()), (shown, Some(path)));
        }
    }
}
