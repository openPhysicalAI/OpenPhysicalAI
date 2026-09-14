use chrono::Utc;
use hmac::{Hmac, Mac};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

type HmacSha256 = Hmac<Sha256>;
const AWS_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'!')
    .add(b'"')
    .add(b'#')
    .add(b'$')
    .add(b'%')
    .add(b'&')
    .add(b'\'')
    .add(b'(')
    .add(b')')
    .add(b'*')
    .add(b'+')
    .add(b',')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

pub(crate) fn provider_uri_scheme(provider: &str) -> Option<&'static str> {
    match provider {
        "s3-compatible" | "aws-s3" | "minio" => Some("s3"),
        "aliyun-oss" => Some("oss"),
        "huawei-obs" => Some("obs"),
        "tencent-cos" => Some("cos"),
        _ => None,
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectStorageConfig {
    #[serde(skip_serializing)]
    pub(crate) credential_dir: std::path::PathBuf,
    pub provider: String,
    pub endpoint: String,
    pub bucket: String,
    pub prefix: String,
    pub region: String,
    pub addressing_style: String,
    pub signing_protocol: String,
    pub prefixes: Value,
    pub configured: bool,
    #[serde(skip_serializing)]
    access_key_id: Option<String>,
    #[serde(skip_serializing)]
    secret_access_key: Option<String>,
    #[serde(skip_serializing)]
    session_token: Option<String>,
}

impl ObjectStorageConfig {
    /// Internal cache identity; includes credential rotation without exposing credentials.
    pub(crate) fn evidence_fingerprint(&self) -> String {
        hex::encode(Sha256::digest(format!(
            "{}{:?}{:?}{:?}",
            serde_json::to_string(self).unwrap_or_default(),
            self.access_key_id,
            self.secret_access_key,
            self.session_token
        )))
    }
    pub fn from_env() -> Self {
        let access_key_id = std::env::var("OBJECT_STORAGE_ACCESS_KEY_ID").ok();
        let secret_access_key = std::env::var("OBJECT_STORAGE_SECRET_ACCESS_KEY").ok();
        let provider =
            std::env::var("OBJECT_STORAGE_PROVIDER").unwrap_or_else(|_| "s3-compatible".into());
        let signing_protocol =
            std::env::var("OBJECT_STORAGE_SIGNING_PROTOCOL").unwrap_or_else(|_| "aws-sigv4".into());
        let configured = provider_uri_scheme(&provider).is_some()
            && signing_protocol == "aws-sigv4"
            && access_key_id.as_ref().is_some_and(|key| !key.is_empty())
            && secret_access_key
                .as_ref()
                .is_some_and(|key| !key.is_empty());
        Self {
            credential_dir: std::path::PathBuf::from("var/credentials"),
            provider,
            endpoint: std::env::var("OBJECT_STORAGE_ENDPOINT")
                .unwrap_or_else(|_| "http://127.0.0.1:9000".into())
                .trim_end_matches('/')
                .into(),
            bucket: std::env::var("OBJECT_STORAGE_BUCKET")
                .unwrap_or_else(|_| "openphysicalai".into()),
            prefix: std::env::var("OBJECT_STORAGE_PREFIX").unwrap_or_default(),
            region: std::env::var("OBJECT_STORAGE_REGION").unwrap_or_else(|_| "us-east-1".into()),
            addressing_style: std::env::var("OBJECT_STORAGE_ADDRESSING_STYLE")
                .unwrap_or_else(|_| "path".into()),
            signing_protocol,
            prefixes: default_prefixes(),
            configured,
            access_key_id,
            secret_access_key,
            session_token: std::env::var("OBJECT_STORAGE_SESSION_TOKEN").ok(),
        }
    }

    #[cfg(test)]
    pub fn for_test() -> Self {
        Self {
            credential_dir: std::path::PathBuf::new(),
            provider: "s3-compatible".into(),
            endpoint: "http://127.0.0.1:9000".into(),
            bucket: "test".into(),
            prefix: String::new(),
            region: "us-east-1".into(),
            addressing_style: "path".into(),
            signing_protocol: "aws-sigv4".into(),
            prefixes: default_prefixes(),
            configured: true,
            access_key_id: Some("test-access".into()),
            secret_access_key: Some("test-secret".into()),
            session_token: None,
        }
    }

    pub fn with_backend(&self, backend: &Value) -> Self {
        let provider = backend["provider"].as_str().unwrap_or(&self.provider);
        let credential_ref = backend["credentialRef"].as_str().unwrap_or_default();
        let (access_key_id, secret_access_key, session_token) =
            self.credentials_for_ref(credential_ref);
        let signing_protocol = backend["signingProtocol"].as_str().unwrap_or("aws-sigv4");
        let configured = provider_uri_scheme(provider).is_some()
            && signing_protocol == "aws-sigv4"
            && access_key_id.as_ref().is_some_and(|key| !key.is_empty())
            && secret_access_key
                .as_ref()
                .is_some_and(|key| !key.is_empty());
        Self {
            credential_dir: self.credential_dir.clone(),
            provider: provider.to_string(),
            endpoint: backend["endpoint"]
                .as_str()
                .unwrap_or(&self.endpoint)
                .trim_end_matches('/')
                .to_string(),
            bucket: backend["bucket"]
                .as_str()
                .unwrap_or(&self.bucket)
                .to_string(),
            prefix: backend["prefix"]
                .as_str()
                .unwrap_or_default()
                .trim_matches('/')
                .to_string(),
            region: backend["region"]
                .as_str()
                .unwrap_or(&self.region)
                .to_string(),
            addressing_style: backend["addressingStyle"]
                .as_str()
                .unwrap_or(if provider == "aws-s3" {
                    "virtual_host"
                } else {
                    "path"
                })
                .to_string(),
            signing_protocol: signing_protocol.to_string(),
            prefixes: backend
                .get("prefixes")
                .cloned()
                .unwrap_or_else(legacy_prefixes),
            configured,
            access_key_id,
            secret_access_key,
            session_token,
        }
    }

    fn credentials_for_ref(
        &self,
        credential_ref: &str,
    ) -> (Option<String>, Option<String>, Option<String>) {
        if credential_ref.starts_with("managed-storage://") {
            return crate::storage_credentials::read(&self.credential_dir, credential_ref)
                .map(|c| {
                    (
                        Some(c.access_key_id),
                        Some(c.secret_access_key),
                        c.session_token,
                    )
                })
                .unwrap_or((None, None, None));
        }
        if credential_ref.is_empty() || credential_ref == "env://OBJECT_STORAGE" {
            return (
                self.access_key_id.clone(),
                self.secret_access_key.clone(),
                self.session_token.clone(),
            );
        }
        let Some(prefix) = credential_ref.strip_prefix("env://") else {
            return (None, None, None);
        };
        let normalized = prefix.to_ascii_uppercase().replace('-', "_");
        let access = std::env::var(format!("{normalized}_ACCESS_KEY_ID"))
            .ok()
            .or_else(|| std::env::var(format!("{normalized}_ACCESS_KEY")).ok());
        let secret = std::env::var(format!("{normalized}_SECRET_ACCESS_KEY"))
            .ok()
            .or_else(|| std::env::var(format!("{normalized}_SECRET_KEY")).ok());
        let token = std::env::var(format!("{normalized}_SESSION_TOKEN"))
            .ok()
            .or_else(|| std::env::var(format!("{normalized}_SECURITY_TOKEN")).ok());
        (access, secret, token)
    }

    pub fn uri(&self, suffix: &str) -> String {
        let scheme = provider_uri_scheme(&self.provider).unwrap_or("s3");
        let mut parts = vec![self.bucket.trim_matches('/')];
        if !self.prefix.trim_matches('/').is_empty() {
            parts.push(self.prefix.trim_matches('/'));
        }
        if !suffix.trim_matches('/').is_empty() {
            parts.push(suffix.trim_matches('/'));
        }
        format!("{scheme}://{}/", parts.join("/"))
    }

    pub fn uri_for(&self, purpose: &str, suffix: &str) -> String {
        let purpose_prefix = self.prefix_for(purpose);
        let combined = [purpose_prefix, suffix.trim_matches('/').to_string()]
            .into_iter()
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>()
            .join("/");
        self.uri(&combined)
    }

    fn prefix_for(&self, purpose: &str) -> String {
        let key = purpose_key(purpose);
        self.prefixes
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or(key)
            .trim_matches('/')
            .to_string()
    }

    pub fn presign(&self, method: &str, object_key: &str, expires: u32) -> anyhow::Result<String> {
        self.presign_with_query(method, object_key, expires, &[])
    }

    pub(crate) fn presign_list(
        &self,
        prefix: &str,
        limit: usize,
        options: &[(&str, &str)],
    ) -> anyhow::Result<String> {
        anyhow::ensure!(
            provider_uri_scheme(&self.provider) == Some("s3"),
            "An S3 backend is required"
        );
        let limit = limit.to_string();
        let mut query = vec![
            ("list-type", "2"),
            ("encoding-type", "url"),
            ("prefix", prefix),
            ("max-keys", limit.as_str()),
        ];
        query.extend(
            options
                .iter()
                .copied()
                .filter(|(_, value)| !value.is_empty()),
        );
        self.presign_with_query("GET", "", 300, &query)
    }

    fn presign_with_query(
        &self,
        method: &str,
        object_key: &str,
        expires: u32,
        query: &[(&str, &str)],
    ) -> anyhow::Result<String> {
        anyhow::ensure!(
            self.configured,
            "Object storage backend or credentials are not configured"
        );
        let access = self
            .access_key_id
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Object Storage Access Key Unconfigured"))?;
        let secret = self
            .secret_access_key
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Object StorageSecretKey is not configured"))?;
        let endpoint = Url::parse(&self.endpoint)?;
        let host = endpoint
            .host_str()
            .ok_or_else(|| anyhow::anyhow!("Object storage Endpoint missing hostname"))?;
        let endpoint_host = match endpoint.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        let virtual_host = self.addressing_style == "virtual_host";
        let host_header = if virtual_host {
            format!("{}.{}", self.bucket, endpoint_host)
        } else {
            endpoint_host
        };
        let now = Utc::now();
        let date = now.format("%Y%m%d").to_string();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let encoded_key = encode_path(object_key);
        let object_path = if virtual_host {
            format!("/{encoded_key}")
        } else {
            format!(
                "/{}/{}",
                utf8_percent_encode(&self.bucket, AWS_ENCODE_SET),
                encoded_key
            )
        };
        let path = format!("{}{object_path}", endpoint.path().trim_end_matches('/'));
        let mut params = vec![
            (
                "X-Amz-Algorithm".to_string(),
                "AWS4-HMAC-SHA256".to_string(),
            ),
            ("X-Amz-Credential".to_string(), format!("{access}/{scope}")),
            ("X-Amz-Date".to_string(), amz_date.clone()),
            ("X-Amz-Expires".to_string(), expires.to_string()),
            ("X-Amz-SignedHeaders".to_string(), "host".to_string()),
        ];
        params.extend(
            query
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string())),
        );
        if let Some(token) = &self.session_token {
            params.push(("X-Amz-Security-Token".into(), token.clone()));
        }
        params.sort_by(|a, b| a.0.cmp(&b.0));
        let encode = |value: &str| utf8_percent_encode(value, AWS_ENCODE_SET).to_string();
        let canonical_query = params
            .iter()
            .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        let canonical_request = format!(
            "{method}\n{path}\n{canonical_query}\nhost:{host_header}\n\nhost\nUNSIGNED-PAYLOAD"
        );
        let request_hash = hex::encode(Sha256::digest(canonical_request.as_bytes()));
        let string_to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{request_hash}");
        let date_key = hmac(format!("AWS4{secret}").as_bytes(), date.as_bytes())?;
        let region_key = hmac(&date_key, self.region.as_bytes())?;
        let service_key = hmac(&region_key, b"s3")?;
        let signing_key = hmac(&service_key, b"aws4_request")?;
        let signature = hex::encode(hmac(&signing_key, string_to_sign.as_bytes())?);
        Ok(format!(
            "{}://{}{}?{}&X-Amz-Signature={signature}",
            endpoint.scheme(),
            host_header,
            path,
            canonical_query
        ))
    }
}

pub fn default_prefixes() -> Value {
    json!({"datasets":"datasets","assets":"assets","scenarios":"scenarios","simulation":"runs/simulation","training":"runs/training","evaluation":"runs/evaluation","previews":"previews"})
}

fn legacy_prefixes() -> Value {
    json!({"datasets":"","assets":"assets","scenarios":"scenarios","simulation":"runs/simulation","training":"runs/training","evaluation":"runs/evaluation","previews":"previews"})
}

fn purpose_key(namespace: &str) -> &str {
    match namespace {
        "assets" | "asset" => "assets",
        "scenarios" | "scenario" => "scenarios",
        "simulation" => "simulation",
        "training" => "training",
        "evaluation" => "evaluation",
        "previews" | "preview" => "previews",
        _ => "datasets",
    }
}

fn encode_path(value: &str) -> String {
    value
        .split('/')
        .map(|part| utf8_percent_encode(part, AWS_ENCODE_SET).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

fn hmac(key: &[u8], data: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut mac = HmacSha256::new_from_slice(key)
        .map_err(|_| anyhow::anyhow!("Could not initialise Bonobo"))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().to_vec())
}
