//! The rows of the pages' lists. Each list is a model that lives as long as the app, bound once to
//! a property of its page's rows global (`InputRows.layouts`), and each render changes its rows
//! in place: a row that stays keeps its instance in the UI, and with it a drag or a press on it.
//!
//! A list is never a field of a page's view struct, which is set again on every render: Slint
//! 1.18 tracks a struct as one value, so every `for` over one of its fields is dirty after each
//! render, and a row changed while it's dirty is marked but never looked at again (the repeater's
//! `row_changed` doesn't mark itself dirty then). The row stayed as it was until it changed again
//! (R1-2 of the third review; Slint's issue is T-285). A model bound once is never dirty.

use std::rc::Rc;

use slint::{Model, ModelRc, VecModel};

/// A list's model: made empty, bound once with `model()`, changed with `show`.
pub type List<T> = Rc<VecModel<T>>;

/// The model to bind a rows global's property to, once.
pub fn model<T: Clone + 'static>(list: &List<T>) -> ModelRc<T> {
    ModelRc::from(list.clone())
}

/// `rows` in `list`, matched by place: the rows that changed are replaced, the others left as
/// they are. For rows without an identity of their own (a form's settings, a dialog's choices).
pub fn show<T: Clone + PartialEq + 'static>(list: &List<T>, rows: Vec<T>) {
    if list.row_count() == rows.len() {
        for (i, row) in rows.into_iter().enumerate() {
            if list.row_data(i).as_ref() != Some(&row) {
                list.set_row_data(i, row);
            }
        }
    } else {
        list.set_vec(rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows<T: Clone + 'static>(list: &List<T>) -> Vec<T> {
        list.iter().collect()
    }

    /// Matched by place: a changed row is replaced in place; another count starts over.
    #[test]
    fn rows_by_place() {
        let list: List<&str> = List::default();
        show(&list, vec!["a", "b"]);
        show(&list, vec!["a", "c"]);
        assert_eq!(rows(&list), ["a", "c"]);
        show(&list, vec!["x"]);
        assert_eq!(rows(&list), ["x"]);
    }
}
