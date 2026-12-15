use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::{DefaultBodyLimit, State, rejection::JsonRejection};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::trace::TraceLayer;

use crate::diagnostics::{self, Diagnostic, Fault};
use crate::domain::{ErrorResponse, SystemOneRequest, ValidationError};
use crate::service::DecisionModel;

#[derive(Clone)]
pub struct ApiState {
    pub service: Arc<dyn DecisionModel>,
    isolation: crate::config::IsolationMode,
    inference_slots: Arc<tokio::sync::Semaphore>,
}

struct CancelBeforeStart(Arc<AtomicBool>);
impl Drop for CancelBeforeStart {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

async fn model_work<T: Send + 'static>(
    slot: tokio::sync::OwnedSemaphorePermit,
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, ApiError> {
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel = CancelBeforeStart(cancelled.clone());
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        if cancelled.load(Ordering::Acquire) {
            return Err(diagnostics::error(
                Fault::RequestTimeout,
                "request was cancelled before model work started",
            ));
        }
        work()
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))?
    .map_err(ApiError::from_anyhow)
}

pub fn router(service: Arc<dyn DecisionModel>, access: crate::auth::Access) -> Router {
    router_with_isolation(service, access, crate::config::IsolationMode::default())
}

pub fn router_with_isolation(
    service: Arc<dyn DecisionModel>,
    access: crate::auth::Access,
    isolation: crate::config::IsolationMode,
) -> Router {
    let capacity = if crate::cache::is_kev(&service.model_card().id) {
        crate::batching::QUEUE_CAPACITY + crate::batching::MAX_BATCH
    } else {
        // Existing adapters own the computation lock. Admission also leaves
        // room for waiting requests instead of refusing a third valid caller.
        crate::batching::QUEUE_CAPACITY
    };
    Router::new()
        .route("/_decfit/auth", get(|| async { StatusCode::UNAUTHORIZED }))
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route("/v1/systemone", post(system_one))
        .route("/v1/rerank", post(rerank))
        .route("/v1/classify", post(classify))
        .route("/v1/extract", post(extract))
        .route(
            "/v1/vision/choice",
            post(vision_choice).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
        .layer(RequestBodyLimitLayer::new(16 * 1024 * 1024))
        .layer(TraceLayer::new_for_http())
        .layer(axum::middleware::from_fn_with_state(
            access,
            crate::auth::protect,
        ))
        .with_state(ApiState {
            service,
            isolation,
            inference_slots: Arc::new(tokio::sync::Semaphore::new(capacity)),
        })
}

async fn health(State(state): State<ApiState>) -> impl IntoResponse {
    let mut card = state.service.model_card();
    card.runtime.error = None;
    card.error = card.error.as_ref().map(|_| {
        "model is unavailable; inspect the private local log and restart with decfit up".to_owned()
    });
    let diagnostic = (!card.loaded).then(|| {
        Diagnostic::new(
            Fault::ServiceDegraded,
            card.error
                .clone()
                .unwrap_or_else(|| "model is unavailable".into()),
            "health",
            Some(&card.id),
        )
    });
    Json(HealthResponse {
        isolation: state.isolation.as_str(),
        execution_settings: state.service.execution_settings(),
        batching: state.service.batching(),
        diagnostic,
        status: if card.loaded { "ok" } else { "degraded" },
        process: "alive",
        model: if card.loaded { "loaded" } else { "unavailable" },
        model_id: Some(card.id),
        runtime: Some(card.runtime),
        error: card.error,
    })
}

async fn models(State(state): State<ApiState>) -> impl IntoResponse {
    let card = state.service.model_card();
    let mut metadata = model_metadata(card.clone());
    metadata["isolation"] = serde_json::json!(state.isolation.as_str());
    if let Some(batching) = state.service.batching() {
        metadata["batching"] = batching;
    }
    if let Some(execution) = state.service.diagnostics() {
        metadata["execution"] = execution;
    }
    Json(ModelsResponse {
        models: vec![StandardModelMetadata {
            name: card.id.clone(),
            description: crate::tasks::capabilities(&card.id)
                .score_semantics
                .to_owned(),
            // The local model manifest currently carries a revision, not a
            // public release date. Keep the standard field present without
            // inventing a date; detailed local metadata remains in `data`.
            release_date: "unknown".to_owned(),
        }],
        data: vec![metadata],
    })
}

async fn system_one(
    State(state): State<ApiState>,
    request: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<Json<crate::domain::SystemOneResponse>, ApiError> {
    let card = state.service.model_card();
    if !card.loaded {
        return Err(ApiError::unavailable(
            Fault::ServiceDegraded,
            card.error
                .unwrap_or_else(|| "model is unavailable".to_owned()),
        ));
    }
    let Json(raw) = request.map_err(ApiError::from_json)?;
    crate::domain::validate_request_fields(&raw).map_err(ApiError::from_anyhow)?;
    let request: SystemOneRequest = serde_json::from_value(raw).map_err(|error| ApiError {
        diagnostic: None,
        status: StatusCode::BAD_REQUEST,
        body: ErrorResponse {
            error: crate::domain::ErrorBody {
                code: "invalid_json".into(),
                message: error.to_string(),
            },
            detail: None,
        },
    })?;
    let capabilities = crate::tasks::capabilities(&card.id);
    validate_decision_capabilities(&capabilities, &request).map_err(ApiError::from_anyhow)?;
    request
        .validate_for(&card.id)
        .map_err(ApiError::from_anyhow)?;
    if let Some(model) = &request.model
        && model != &card.id
    {
        return Err(ApiError::from_anyhow(anyhow::anyhow!(
            "model `{model}` is not loaded; loaded model is `{}`",
            card.id
        )));
    }
    let slot = state
        .inference_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError::unavailable(
                Fault::RequestBusy,
                "decision service is busy; retry the request".into(),
            )
        })?;
    model_work(slot, move || state.service.decide(&request))
        .await
        .map(Json)
}
async fn extract(
    State(state): State<ApiState>,
    request: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<Json<crate::tasks::ExtractResponse>, ApiError> {
    let card = state.service.model_card();
    if !card.loaded {
        return Err(ApiError::unavailable(
            Fault::ServiceDegraded,
            card.error.unwrap_or_else(|| "model is unavailable".into()),
        ));
    }
    if crate::tasks::capabilities(&card.id).extraction_endpoint != Some("/v1/extract") {
        return Err(ApiError::from_anyhow(anyhow::anyhow!(
            "this binding does not support extract"
        )));
    }
    let Json(raw) = request.map_err(ApiError::from_json)?;
    let request: crate::tasks::ExtractRequest =
        serde_json::from_value(raw).map_err(|e| ApiError::from_anyhow(e.into()))?;
    request.validate().map_err(ApiError::from_anyhow)?;
    if request
        .model
        .as_deref()
        .is_some_and(|model| model != card.id)
    {
        return Err(ApiError::from_anyhow(anyhow::anyhow!(
            "request model differs from the loaded model"
        )));
    }
    let slot = state
        .inference_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError::unavailable(
                Fault::RequestBusy,
                "extract service is busy; retry the request".into(),
            )
        })?;
    model_work(slot, move || state.service.extract(&request))
        .await
        .map(Json)
}

fn validate_decision_capabilities(
    capabilities: &crate::tasks::Capabilities,
    request: &SystemOneRequest,
) -> anyhow::Result<()> {
    if !capabilities
        .tasks
        .iter()
        .any(|task| matches!(*task, "choice" | "noul" | "score"))
    {
        anyhow::bail!(
            "this binding does not support System One; use {}",
            capabilities.endpoint
        );
    }
    for question in request.questions.values() {
        if !capabilities.tasks.contains(&question.kind.as_str()) {
            anyhow::bail!(
                "this binding does not support requested primitive {}",
                question.kind
            );
        }
    }
    Ok(())
}

fn model_metadata(card: crate::service::ModelCard) -> serde_json::Value {
    let capabilities = crate::tasks::capabilities(&card.id);
    let mut value = serde_json::to_value(card).expect("model card is serializable");
    value["capabilities"] =
        serde_json::to_value(capabilities).expect("capabilities are serializable");
    value
}

fn check_specialist(state: &ApiState, model: Option<&str>, task: &str) -> Result<(), ApiError> {
    let card = state.service.model_card();
    if !card.loaded {
        return Err(ApiError::unavailable(
            Fault::ServiceDegraded,
            card.error.unwrap_or_else(|| "model is unavailable".into()),
        ));
    }
    if model.is_some_and(|id| id != card.id) {
        return Err(ApiError::from_anyhow(anyhow::anyhow!(
            "requested model is not loaded; loaded model is {}",
            card.id
        )));
    }
    if !crate::tasks::capabilities(&card.id).tasks.contains(&task) {
        return Err(ApiError::from_anyhow(anyhow::anyhow!(
            "loaded model does not support {task}"
        )));
    }
    Ok(())
}

async fn rerank(
    State(state): State<ApiState>,
    request: Result<Json<crate::tasks::RerankRequest>, JsonRejection>,
) -> Result<Json<crate::tasks::RerankResponse>, ApiError> {
    let Json(request) = request.map_err(ApiError::from_json)?;
    check_specialist(&state, request.model.as_deref(), "rerank")?;
    request.validate().map_err(ApiError::from_anyhow)?;
    let slot = state
        .inference_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError::unavailable(
                Fault::RequestBusy,
                "specialist service is busy; retry the request".into(),
            )
        })?;
    model_work(slot, move || state.service.rerank(&request))
        .await
        .map(Json)
}

async fn classify(
    State(state): State<ApiState>,
    request: Result<Json<crate::tasks::ClassifyRequest>, JsonRejection>,
) -> Result<Json<crate::tasks::ClassifyResponse>, ApiError> {
    let Json(request) = request.map_err(ApiError::from_json)?;
    check_specialist(&state, request.model.as_deref(), "classify")?;
    request.validate().map_err(ApiError::from_anyhow)?;
    let slot = state
        .inference_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError::unavailable(
                Fault::RequestBusy,
                "specialist service is busy; retry the request".into(),
            )
        })?;
    model_work(slot, move || state.service.classify(&request))
        .await
        .map(Json)
}

async fn vision_choice(
    State(state): State<ApiState>,
    request: Result<Json<crate::tasks::VisionChoiceRequest>, JsonRejection>,
) -> Result<Json<crate::tasks::VisionChoiceResponse>, ApiError> {
    let Json(request) = request.map_err(ApiError::from_json)?;
    check_specialist(&state, request.model.as_deref(), "vision_choice")?;
    request.validate().map_err(ApiError::from_anyhow)?;
    let slot = state
        .inference_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError::unavailable(
                Fault::RequestBusy,
                "Vision service is busy; retry the request".into(),
            )
        })?;
    model_work(slot, move || state.service.vision_choice(&request))
        .await
        .map(Json)
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    isolation: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    batching: Option<serde_json::Value>,
    execution_settings: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<Diagnostic>,
    status: &'static str,
    process: &'static str,
    model: &'static str,
    model_id: Option<String>,
    runtime: Option<crate::runtime::RuntimeInfo>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct ModelsResponse {
    models: Vec<StandardModelMetadata>,
    data: Vec<serde_json::Value>,
}

#[derive(Debug, Serialize)]
struct StandardModelMetadata {
    name: String,
    description: String,
    release_date: String,
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    body: ErrorResponse,
    diagnostic: Option<Diagnostic>,
}

#[derive(Serialize)]
struct ApiFailureResponse {
    #[serde(flatten)]
    body: ErrorResponse,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<Diagnostic>,
}

impl ApiError {
    fn from_json(error: JsonRejection) -> Self {
        Self {
            diagnostic: None,
            status: StatusCode::BAD_REQUEST,
            body: ErrorResponse {
                error: crate::domain::ErrorBody {
                    code: "invalid_json".to_owned(),
                    message: error.body_text(),
                },
                detail: None,
            },
        }
    }

    fn internal(message: String) -> Self {
        Self {
            diagnostic: None,
            status: StatusCode::INTERNAL_SERVER_ERROR,
            body: ErrorResponse {
                error: crate::domain::ErrorBody {
                    code: "internal_error".to_owned(),
                    message,
                },
                detail: None,
            },
        }
    }

    fn unavailable(fault: Fault, message: String) -> Self {
        Self {
            diagnostic: Some(Diagnostic::new(fault, message.clone(), "inference", None)),
            status: StatusCode::SERVICE_UNAVAILABLE,
            body: ErrorResponse {
                error: crate::domain::ErrorBody {
                    code: "model_unavailable".to_owned(),
                    message,
                },
                detail: None,
            },
        }
    }

    fn from_anyhow(error: anyhow::Error) -> Self {
        if error
            .downcast_ref::<crate::service::RuntimeUnavailable>()
            .is_some()
        {
            let diagnostic = diagnostics::from_error(&error, "inference", None);
            let mut response = Self::unavailable(Fault::Unknown, format!("{error:#}"));
            response.diagnostic = Some(diagnostic);
            return response;
        }
        let message = error.to_string();
        Self {
            diagnostic: None,
            status: StatusCode::UNPROCESSABLE_ENTITY,
            body: ErrorResponse {
                error: crate::domain::ErrorBody {
                    code: "invalid_request".to_owned(),
                    message: message.clone(),
                },
                detail: Some(vec![ValidationError {
                    loc: vec!["body".to_owned()],
                    msg: message,
                    kind: "invalid_request".to_owned(),
                }]),
            },
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        (
            self.status,
            Json(ApiFailureResponse {
                body: self.body,
                diagnostic: self.diagnostic,
            }),
        )
            .into_response()
    }
}
