//! Google's application default credentials: a key file, the login of the
//! `gcloud` tool, or the machine's own account in Google's cloud.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use pyext::env;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde_json::{Value, json};
use surya::http::HttpError;
use ureq::Agent;

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
/// A token is renewed this long before it ends.
const MARGIN: Duration = Duration::from_secs(225);

type Result<T> = std::result::Result<T, String>;

pub(super) struct Credentials {
    agent: Agent,
    /// The account's file, or none for the machine's own account.
    file: OnceLock<Result<Option<Value>>>,
    token: Mutex<Option<(String, Instant)>>,
}

/// The file with the account, if there is one.
fn account_file() -> Result<Option<Value>> {
    let named = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").filter(|p| !p.is_empty()).map(PathBuf::from);
    let is_named = named.is_some();
    let config = std::env::var_os("CLOUDSDK_CONFIG").map(PathBuf::from);
    let usual = || match std::env::var_os("APPDATA") {
        Some(folder) if cfg!(windows) => Some(PathBuf::from(folder).join("gcloud")),
        _ => Some(pyext::env::home()?.join(".config/gcloud")),
    };
    let config = config.or_else(usual);
    let Some(path) = named.or_else(|| Some(config?.join("application_default_credentials.json"))) else {
        return Ok(None);
    };
    if !is_named && !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map(Some).map_err(|e| format!("{}: {e}", path.display()))
}

fn field<'a>(account: &'a Value, name: &str) -> Result<&'a str> {
    account[name].as_str().ok_or_else(|| format!("the Google credentials have no {name}"))
}

/// The signed statement that a service account trades for a token.
fn assertion(account: &Value) -> Result<String> {
    let pem = field(account, "private_key")?;
    let is_pkcs1 = pem.contains("BEGIN RSA PRIVATE KEY");
    let der: String = pem.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
    let der = STANDARD.decode(der).map_err(|e| format!("the private key is damaged: {e}"))?;
    let key = if is_pkcs1 { RsaKeyPair::from_der(&der) } else { RsaKeyPair::from_pkcs8(&der) };
    let key = key.map_err(|e| format!("the private key is not usable: {e}"))?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let mut head = json!({"typ": "JWT", "alg": "RS256"});
    if let Some(id) = account["private_key_id"].as_str() {
        head["kid"] = id.into();
    }
    let claims = json!({
        "iat": now, "exp": now + 3600, "iss": field(account, "client_email")?, "aud": TOKEN_URL, "scope": SCOPE,
    });
    let encode = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let text = format!("{}.{}", encode(&head), encode(&claims));
    let mut signature = vec![0; key.public().modulus_len()];
    key.sign(&RSA_PKCS1_SHA256, &ring::rand::SystemRandom::new(), text.as_bytes(), &mut signature)
        .map_err(|e| format!("signing failed: {e}"))?;
    Ok(format!("{text}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

impl Credentials {
    pub(super) fn new(agent: Agent) -> Self {
        Credentials { agent, file: OnceLock::new(), token: Mutex::new(None) }
    }

    fn account(&self) -> Result<Option<&Value>> {
        self.file.get_or_init(account_file).as_ref().map(Option::as_ref).map_err(Clone::clone)
    }

    /// The project that pays, where it is another than the model's.
    pub(super) fn quota_project(&self) -> Option<&str> {
        self.account().ok()??["quota_project_id"].as_str()
    }

    /// A valid token.
    pub(super) fn token(&self) -> std::result::Result<String, HttpError> {
        let mut token = self.token.lock().unwrap();
        if let Some((token, end)) = &*token
            && Instant::now() + MARGIN < *end
        {
            return Ok(token.clone());
        }
        let failed = |message| HttpError { status: None, headers: Default::default(), message, timed_out: false };
        let reply = self.request().map_err(|e| failed(format!("no Google access token: {e}")))?;
        let new = field(&reply, "access_token").map_err(failed)?.to_owned();
        let lifetime = Duration::from_secs(reply["expires_in"].as_u64().unwrap_or(0));
        *token = Some((new.clone(), Instant::now() + lifetime));
        Ok(new)
    }

    fn request(&self) -> Result<Value> {
        let Some(account) = self.account()? else { return self.ask_machine() };
        let url = account["token_uri"].as_str().unwrap_or(TOKEN_URL);
        let form = match field(account, "type")? {
            "service_account" => vec![
                ("assertion", assertion(account)?),
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer".to_owned()),
            ],
            "authorized_user" => {
                let own = |name: &'static str| field(account, name).map(|value| (name, value.to_owned()));
                vec![
                    ("grant_type", "refresh_token".to_owned()),
                    own("client_id")?,
                    own("client_secret")?,
                    own("refresh_token")?,
                    ("scope", SCOPE.to_owned()),
                ]
            }
            other => return Err(format!("credentials of the type {other} are not supported")),
        };
        let mut answer = self.agent.post(url).send_form(form).map_err(|e| e.to_string())?;
        let text = answer.body_mut().read_to_string().map_err(|e| e.to_string())?;
        if !answer.status().is_success() {
            return Err(format!("{}: {text}", answer.status()));
        }
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    /// Asks the machine's metadata server.
    fn ask_machine(&self) -> Result<Value> {
        let host = env::var("GCE_METADATA_HOST").unwrap_or_else(|| "metadata.google.internal".into());
        let url = format!("http://{host}/computeMetadata/v1/instance/service-accounts/default/token");
        let request = self.agent.get(url).query("scopes", SCOPE).header("metadata-flavor", "Google");
        let answer = request.config().timeout_global(Some(Duration::from_secs(10))).build().call();
        let mut answer = answer.map_err(|e| format!("no credentials found, and no metadata server: {e}"))?;
        let text = answer.body_mut().read_to_string().map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }
}
