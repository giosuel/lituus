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

/// A list's model: made empty, bound once with `model()`, changed with `show`/`show_by`.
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

/// `rows` in `list`, matched by `key` rather than by place: a row that stays keeps its row in the
/// model, and with it its instance in the UI and a drag or press on it; one that's gone is
/// removed, a new one inserted where it goes, and one that moved is taken out and put in again
/// (a model has no move). Matched by place, rows that come and go above the one in use (an app
/// that starts playing goes first in the quick popup) carried a drag on to another app's row
/// (R6-3).
pub fn show_by<T, K>(list: &List<T>, rows: Vec<T>, key: impl Fn(&T) -> K)
where
    T: Clone + PartialEq + 'static,
    K: PartialEq,
{
    let keys: Vec<K> = rows.iter().map(&key).collect();
    // From the end, so the places before stay right.
    for i in (0..list.row_count()).rev() {
        if list.row_data(i).is_none_or(|row| !keys.contains(&key(&row))) {
            list.remove(i);
        }
    }
    for (i, row) in rows.into_iter().enumerate() {
        let at = (i..list.row_count()).find(|&j| list.row_data(j).is_some_and(|r| key(&r) == keys[i]));
        match at {
            Some(j) if j == i => {
                if list.row_data(i).as_ref() != Some(&row) {
                    list.set_row_data(i, row);
                }
            }
            Some(j) => {
                list.remove(j);
                list.insert(i, row);
            }
            None => list.insert(i, row),
        }
    }
    // Two rows with one key leave one behind.
    while list.row_count() > keys.len() {
        list.remove(list.row_count() - 1);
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

    /// Rows matched by key: new ones go in where they belong, gone ones go, moved ones move,
    /// and the model ends as the rows (R6-3).
    #[test]
    fn rows_by_key() {
        let list: List<(u32, &str)> = List::default();
        let keep = |want: Vec<(u32, &'static str)>| {
            show_by(&list, want.clone(), |r| r.0);
            assert_eq!(rows(&list), want);
        };
        keep(vec![(7, "Firefox"), (8, "mpv")]);
        // A new one first, one changed, one gone.
        keep(vec![(9, "Bell"), (7, "Firefox, louder")]);
        // Moved.
        keep(vec![(7, "Firefox, louder"), (9, "Bell"), (3, "Spotify")]);
        keep(vec![(3, "Spotify"), (9, "Bell"), (7, "Firefox, louder")]);
        keep(vec![]);
        // One key twice leaves no row behind.
        keep(vec![(1, "a"), (1, "b")]);
        keep(vec![(1, "a")]);
    }
}
