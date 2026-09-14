//! Optional loopback-only SSH forwarding. Kubeconfig and TLS remain on the API host.
use crate::resource_probe::{ResolvedCredential, resolve_kubeconfig, resolve_ssh_credential};
use anyhow::{Context, bail};
use serde_json::Value;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    process::{Child, Command},
    time::timeout,
};
use url::Url;

pub struct Gateway {
    pub child: Child,
    pub server: String,
    pub tls_name: String,
}

pub fn target(
    cluster: &Value,
    override_server: Option<&str>,
) -> anyhow::Result<(String, u16, String)> {
    if cluster["insecure-skip-tls-verify"] == true {
        bail!(
            "SSH gateway requires to keep TLS authentication; current Kubeconfig is disabled, fix it first"
        );
    }
    if cluster["proxy-url"].as_str().is_some_and(|v| !v.is_empty()) {
        bail!("Kubeconfig specified proxy-url, cannot enable SSH gateways at the same time");
    }
    let server = override_server
        .filter(|s| !s.is_empty())
        .or(cluster["server"].as_str())
        .context("Kubeconfig missing API Server")?;
    let url = Url::parse(server)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !["", "/"].contains(&url.path())
    {
        bail!(
            "SSH gateway only supports HTTPS API Server without user information, query, clip or subroutine"
        );
    }
    let host = url
        .host_str()
        .context("API Server Missing Hostname")?
        .to_string();
    let tls = cluster["tls-server-name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(&host)
        .trim_matches(['[', ']'])
        .to_string();
    Ok((host, url.port_or_known_default().unwrap_or(443), tls))
}

pub async fn open(execution: &Value, credential_dir: &Path) -> anyhow::Result<Option<Gateway>> {
    let Some(gateway) = execution.get("gatewaySnapshot").filter(|g| g.is_object()) else {
        return Ok(None);
    };
    if gateway["resourceType"] != "ssh_machine" {
        bail!("K8s gateway must be an active SSH developer");
    }
    let resource = &execution["resourceSnapshot"];
    let kubeconfig = resolve_kubeconfig(resource, credential_dir).map_err(anyhow::Error::msg)?;
    // config view is local and does not contact the cluster or execute credential plugins.
    let mut view = Command::new("kubectl");
    view.args(["--kubeconfig", &kubeconfig]);
    if let Some(context) = resource["connection"]["context"]
        .as_str()
        .filter(|v| !v.is_empty())
    {
        view.args(["--context", context]);
    }
    view.args(["config", "view", "--minify", "-o", "json"])
        .kill_on_drop(true)
        .stdin(Stdio::null());
    let output = timeout(Duration::from_secs(5), view.output())
        .await
        .context("Read Kubeconfig timeout")??;
    if !output.status.success() {
        bail!("Could not parse Kubeconfig of selected Context");
    }
    let config: Value = serde_json::from_slice(&output.stdout)?;
    let (host, port, tls_name) = target(
        &config["clusters"][0]["cluster"],
        resource["connection"]["apiServer"].as_str(),
    )?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let local_port = listener.local_addr()?.port();
    let connection = &gateway["connection"];
    let ssh_host = connection["host"]
        .as_str()
        .context("Gateway Missing SSH host")?;
    let username = connection["username"]
        .as_str()
        .context("Gateway Missing SSH username")?;
    if ssh_host.starts_with('-') || username.starts_with('-') {
        bail!("Invalid SSH gateway target");
    }
    let mut command = Command::new("ssh");
    command.args([
        "-N",
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=8",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "ServerAliveInterval=10",
        "-o",
        "ServerAliveCountMax=2",
        "-o",
        "ControlMaster=no",
        "-o",
        "ControlPath=none",
        "-o",
        "ForkAfterAuthentication=no",
        "-p",
        &connection["port"].as_u64().unwrap_or(22).to_string(),
    ]);
    if let ResolvedCredential::File(path) =
        resolve_ssh_credential(gateway).map_err(anyhow::Error::msg)?
    {
        command.args(["-i", &path, "-o", "IdentitiesOnly=yes"]);
    }
    if let Some(jump) = connection["jumpHost"].as_str().filter(|s| !s.is_empty()) {
        command.args(["-J", jump]);
    }
    command.args([
        "-L",
        &format!("127.0.0.1:{local_port}:{host}:{port}"),
        "--",
        &format!("{username}@{ssh_host}"),
    ]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    drop(listener);
    let mut child = command.spawn().context("Could not start SSH gateway")?;
    timeout(Duration::from_secs(10), async {
        loop {
            if let Some(status) = child.try_wait()? {
                bail!("SSH gateway exit, status {status}; check authentication, host trust and port forwarding permissions");
            }
            if TcpStream::connect(("127.0.0.1", local_port)).await.is_ok() {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .context("SSH gateway start timeout")??;
    Ok(Some(Gateway {
        child,
        server: format!("https://127.0.0.1:{local_port}"),
        tls_name,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn gateway_preserves_tls_identity_and_rejects_insecure_or_proxy_configs() {
        let (host, port, tls) = target(
            &json!({"server":"https://api.example:6443","tls-server-name":"cluster.example"}),
            None,
        )
        .unwrap();
        assert_eq!(
            (host, port, tls),
            ("api.example".into(), 6443, "cluster.example".into())
        );
        assert!(target(&json!({"server":"http://api.example"}), None).is_err());
        for server in [
            "https://api.example/#fragment",
            "https://user@api.example",
            "https://api.example/subpath",
            "https://api.example/?token=x",
        ] {
            assert!(target(&json!({"server":server}), None).is_err());
        }
        assert_eq!(
            target(&json!({"server":"https://[::1]:6443"}), None)
                .unwrap()
                .2,
            "::1"
        );
        assert!(
            target(
                &json!({"server":"https://api.example","insecure-skip-tls-verify":true}),
                None
            )
            .is_err()
        );
        assert!(
            target(
                &json!({"server":"https://api.example","proxy-url":"http://proxy"}),
                None
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn direct_mode_does_not_resolve_credentials_or_open_a_tunnel() {
        assert!(
            open(&json!({"resourceSnapshot":{}}), Path::new("/not-present"))
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            open(
                &json!({"gatewaySnapshot":{"resourceType":"kubernetes_cluster"}}),
                Path::new("/not-present")
            )
            .await
            .is_err()
        );
    }
}
