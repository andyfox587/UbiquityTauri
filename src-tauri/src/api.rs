/// HTTP client for the /api/setup-code endpoint.
///
/// The companion app calls this to validate a setup code and retrieve
/// the inform URL and site metadata (see design doc §4.6.2).
use serde::{Deserialize, Serialize};

// The server that issues setup codes. Set VIVASPOT_API_BASE when building to point a release at
// a different server (the dashboard, once the wizard moves there); VIVASPOT_API_URL at run time
// overrides it for development.
const DEFAULT_API_BASE: &str = match option_env!("VIVASPOT_API_BASE") {
    Some(base) => base,
    None => "https://ubiquitywizard.onrender.com",
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupCodeResponse {
    pub inform_url: String,
    pub site_id: String,
    pub site_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetupCodeError {
    pub error: String,
    #[serde(default)]
    pub expired: bool,
}

#[derive(Debug)]
pub enum ApiError {
    InvalidCode(String),
    ExpiredCode(String),
    NetworkError(String),
    Other(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::InvalidCode(msg) => write!(f, "{}", msg),
            ApiError::ExpiredCode(msg) => write!(f, "{}", msg),
            ApiError::NetworkError(msg) => write!(f, "{}", msg),
            ApiError::Other(msg) => write!(f, "{}", msg),
        }
    }
}

/// Validate a setup code against the VivaSpot API.
/// Returns the inform URL and site metadata on success.
pub async fn validate_setup_code(code: &str) -> Result<SetupCodeResponse, ApiError> {
    let code = crate::validate::normalize_setup_code(code).ok_or_else(|| {
        ApiError::InvalidCode(
            "That isn't a setup code. It looks like VS-7K2M: find it on the Connect your WiFi page of your VivaSpot dashboard."
                .to_string(),
        )
    })?;

    let api_base = std::env::var("VIVASPOT_API_URL").unwrap_or_else(|_| DEFAULT_API_BASE.to_string());
    let url = format!("{}/api/setup-code", api_base.trim_end_matches('/'));

    log::info!("Validating setup code: {}", code);

    let client = reqwest::Client::new();
    let response = client
        .get(&url)
        .query(&[("code", code.as_str())])
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() || e.is_connect() {
                ApiError::NetworkError(
                    "Can't connect to VivaSpot. Check your internet connection.".to_string(),
                )
            } else {
                ApiError::Other(format!("Request failed: {}", e))
            }
        })?;

    if response.status().is_success() {
        let data: SetupCodeResponse = response
            .json()
            .await
            .map_err(|e| ApiError::Other(format!("Failed to parse response: {}", e)))?;

        // The inform URL goes into a command run on the access point: refuse anything
        // that isn't plainly http(s)://host[:port]/inform.
        if !crate::validate::is_valid_inform_url(&data.inform_url) {
            log::warn!("Server sent an unexpected inform URL: {:?}", data.inform_url);
            return Err(ApiError::Other(
                "VivaSpot sent an address this app doesn't recognise. Please call VivaSpot support."
                    .to_string(),
            ));
        }

        log::info!("Setup code valid — site: {}, inform URL: {}", data.site_name, data.inform_url);
        Ok(data)
    } else if response.status().as_u16() == 429 {
        // Too many tries: show the server's message (it says how long to wait).
        let msg = response
            .json::<SetupCodeError>()
            .await
            .map(|e| e.error)
            .unwrap_or_else(|_| "Too many tries. Wait a few minutes and try again.".to_string());
        Err(ApiError::Other(msg))
    } else if response.status().as_u16() == 404 {
        let err: SetupCodeError = response
            .json()
            .await
            .map_err(|e| ApiError::Other(format!("Failed to parse error: {}", e)))?;

        if err.expired {
            Err(ApiError::ExpiredCode(err.error))
        } else {
            Err(ApiError::InvalidCode(err.error))
        }
    } else {
        Err(ApiError::Other(format!(
            "Unexpected response: {}",
            response.status()
        )))
    }
}
