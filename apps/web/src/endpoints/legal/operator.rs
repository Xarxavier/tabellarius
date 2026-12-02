use axum::Json;
use axum::extract::State;

use crate::config::OperatorDetails;
use crate::state::AppState;

/// `GET /api/legal/operator`: who runs this deployment, for the privacy policy. Public; every
/// field is `null` when its `SITE_OPERATOR_*` variable is unset.
pub async fn get(State(state): State<AppState>) -> Json<OperatorDetails> {
    Json(state.operator.clone())
}
