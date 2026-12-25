use axum::Router;
use axum::extract::{Request, State};

use super::answer;

/// The router of the bot's listener. The routes themselves ask for the password of the bot, for unknown addresses too.
pub fn internal(routes: Router) -> Router {
    let enter = |State(routes): State<Router>, request: Request| async move { answer(&routes, request).await };
    Router::new().fallback(enter).with_state(routes)
}
