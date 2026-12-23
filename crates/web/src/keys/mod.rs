//! API keys: the list, one key, and everything somebody can do to one (PAR-045 to PAR-062).

mod act;
mod edit;
mod fields;
mod list;
mod new;
mod page;
mod raise;
mod row;

use crate::base::Pages;

pub(crate) use list::last_week;
pub(crate) use row::{KeyView, RaiseChoice, StoryView, raises, story};

pub(crate) fn pages() -> Pages {
    Pages::new()
        .get("/app/keys", list::page)
        .get("/app/keys/new", new::page)
        .post("/app/keys/new", new::send)
        .get("/app/keys/{id}", page::page)
        .get("/app/keys/{id}/edit", edit::page)
        .post("/app/keys/{id}/edit", edit::send)
        .get("/app/keys/{id}/raise", raise::page)
        .post("/app/keys/{id}/raise", raise::send)
        .get("/app/keys/{id}/pause", act::ask_pause)
        .post("/app/keys/{id}/pause", act::pause)
        .get("/app/keys/{id}/resume", act::back)
        .post("/app/keys/{id}/resume", act::resume)
        .post("/app/keys/{id}/stop", act::stop)
        .get("/app/keys/{id}/reveal", act::back)
        .post("/app/keys/{id}/reveal", act::reveal)
        .get("/app/keys/{id}/delete", act::ask_delete)
        .post("/app/keys/{id}/delete", act::delete)
}
