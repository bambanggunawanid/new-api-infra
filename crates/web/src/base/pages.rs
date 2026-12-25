//! The list of addresses.

use std::sync::Arc;

use axum::Router;
use axum::handler::Handler;
use axum::http::Method;
use axum::middleware::{from_fn, from_fn_with_state};
use axum::routing::{get, post};

use super::again::the_first_answer;
use super::form::TakesForm;
use super::front::around;
use super::web::Web;

/// Addresses with their handlers. Each area of the pages makes one, and [`crate::routes`] joins them.
#[derive(Default)]
pub struct Pages {
    router: Router<Arc<Web>>,
    list: Vec<(Method, &'static str)>,
}

impl Pages {
    pub fn new() -> Self {
        Self::default()
    }

    /// A page. It changes nothing.
    #[must_use]
    pub fn get<H, T>(mut self, path: &'static str, handler: H) -> Self
    where
        H: Handler<T, Arc<Web>>,
        T: 'static,
    {
        self.list.push((Method::GET, path));
        Self { router: self.router.route(path, get(handler)), ..self }
    }

    /// Something that changes. The last argument of the handler has to be a checked form, so that no check can be
    /// forgotten:
    ///
    /// ```compile_fail
    /// use blance_web::base::{Answer, Front, Pages};
    ///
    /// async fn unchecked(front: Front) -> Answer { front.go("/app") }
    /// let pages = Pages::new().post("/app/keys", unchecked);
    /// ```
    ///
    /// ```
    /// use blance_web::base::{Answer, Console, Pages, Sent};
    ///
    /// async fn checked(form: Sent<Console, ()>) -> Answer { form.who.done("/app", "Done.") }
    /// let pages = Pages::new().post("/app/keys", checked);
    /// ```
    #[must_use]
    pub fn post<H, T>(mut self, path: &'static str, handler: H) -> Self
    where
        H: Handler<T, Arc<Web>>,
        T: TakesForm + 'static,
    {
        self.list.push((Method::POST, path));
        Self { router: self.router.route(path, post(handler)), ..self }
    }

    /// The same for a form whose answer shows something that exists once. For ten minutes the same form gets that answer
    /// again.
    #[must_use]
    pub fn post_once<H, T>(mut self, path: &'static str, handler: H) -> Self
    where
        H: Handler<T, Arc<Web>>,
        T: TakesForm + 'static,
    {
        self.list.push((Method::POST, path));
        Self { router: self.router.route(path, post(handler).layer(from_fn(the_first_answer))), ..self }
    }

    /// Both lists in one.
    #[must_use]
    pub fn join(mut self, other: Self) -> Self {
        self.list.extend(other.list);
        Self { router: self.router.merge(other.router), ..self }
    }

    /// Every address with its method, for the test that walks them.
    pub fn list(&self) -> &[(Method, &'static str)] {
        &self.list
    }

    /// The router of these addresses. Every request passes the common ground first.
    pub fn into_router(self, web: Arc<Web>) -> Router {
        self.router.route_layer(from_fn_with_state(Arc::clone(&web), around)).with_state(web)
    }
}
