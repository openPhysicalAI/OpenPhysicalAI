use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{process::Command, time::timeout};

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub struct ProbeOutcome {
    pub executed: bool,
    pub credentials_available: bool,
    pub success: bool,
    pub message: String,
    pub capacity: Value,
    pub discovery: Value,
    pub workloads: Vec<String>,
}

impl ProbeOutcome {
    fn unavailable(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            executed: false,
            credentials_available: false,
            success: false,
            message: message.clone(),
            capacity: json!({"source":"pending_probe","gpuCount":0,"gpuModels":[],"cpuCores":0,"memoryGb":0}),
            discovery: json!({"status":"credentials_unavailable","source":"system_probe","message":message}),
            workloads: vec![],
        }
    }

    fn failed(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            executed: true,
            credentials_available: true,
            success: false,
            message: message.clone(),
            capacity: json!({"source":"probe_failed","gpuCount":0,"gpuModels":[],"cpuCores":0,"memoryGb":0}),
            discovery: json!({"status":"failed","source":"system_probe","message":message}),
            workloads: vec![],
        }
    }
}

pub(crate) enum ResolvedCredential {
    DefaultSshConfig,
    SshAgent,
    File(String),
}

fn env_prefix(reference: &str) -> Option<String> {
    reference
        .strip_prefix("env://")
        .map(|value| value.to_ascii_uppercase().replace('-', "_"))
}

fn file_reference(reference: &str) -> Option<String> {
    reference.strip_prefix("file://").map(str::to_string)
}

pub(crate) fn resolve_ssh_credential(resource: &Value) -> Result<ResolvedCredential, String> {
    let auth_method = resource
        .pointer("/connection/authMethod")
        .and_then(Value::as_str)
        .unwrap_or("private_key");
    let reference = resource["credentialRef"].as_str().unwrap_or_default();
    if reference.is_empty() || reference == "ssh-config://default" {
        return Ok(ResolvedCredential::DefaultSshConfig);
    }
    if auth_method == "ssh_agent" || reference == "ssh-agent://default" {
        return std::env::var("SSH_AUTH_SOCK")
            .ok()
            .filter(|value| !value.is_empty())
            .map(|_| ResolvedCredential::SshAgent)
            .ok_or_else(|| {
                "SSH Agent not available: current service not found SSH_AUTH_SOCK".into()
            });
    }
    let (path, missing_env_falls_back) = if let Some(path) = file_reference(reference) {
        (Some(path), false)
    } else if let Some(prefix) = env_prefix(reference) {
        (
            std::env::var(format!("{prefix}_PRIVATE_KEY_PATH")).ok(),
            true,
        )
    } else {
        (None, false)
    };
    match path {
        Some(path) if Path::new(&path).is_file() => Ok(ResolvedCredential::File(path)),
        Some(path) => Err(format!("SSH private key file does not exist or is not readable: {path}")),
        None if missing_env_falls_back => Ok(ResolvedCredential::DefaultSshConfig),
        None => Err(
            "SSH credentials are unresolved. Use local SSH configuration, an SSH agent, a file:// key, or a *_PRIVATE_KEY_PATH variable.".into(),
        ),
    }
}

fn managed_file(reference: &str, credential_dir: &Path) -> Option<PathBuf> {
    let id = reference.strip_prefix("managed-file://")?;
    if id.is_empty()
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
    {
        return None;
    }
    Some(credential_dir.join(format!("{id}.yaml")))
}

pub(crate) fn resolve_kubeconfig(
    resource: &Value,
    credential_dir: &Path,
) -> Result<String, String> {
    let reference = resource["credentialRef"].as_str().unwrap_or_default();
    let path = if let Some(path) = managed_file(reference, credential_dir) {
        Some(path.to_string_lossy().to_string())
    } else if let Some(path) = file_reference(reference) {
        Some(path)
    } else if let Some(prefix) = env_prefix(reference) {
        std::env::var(format!("{prefix}_KUBECONFIG_PATH")).ok()
    } else {
        None
    };
    match path {
        Some(path) if Path::new(&path).is_file() => Ok(path),
        Some(path) => Err(format!("Kubeconfig file does not exist or is not readable: {path}")),
        None => Err(
            "Kubernetes credentials are unresolved. Set a file:// kubeconfig path or a *_KUBECONFIG_PATH variable."
                .into(),
        ),
    }
}

async fn command_output(mut command: Command) -> Result<std::process::Output, String> {
    command.stdin(Stdio::null()).kill_on_drop(true);
    match timeout(PROBE_TIMEOUT, command.output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Err(
            "No detection command on this machine, please install OpenSSH Clinic or kubectl".into(),
        ),
        Ok(Err(error)) => Err(format!("Unable to initiate detection command: {error}")),
        Err(_) => Err(format!(
            "Connection detection exceeding {} seconds, aborted",
            PROBE_TIMEOUT.as_secs()
        )),
    }
}

fn compact_error(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let source = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    let first = source.lines().take(3).collect::<Vec<_>>().join(" ");
    if first.is_empty() {
        format!(
            "Detection command exit code {}",
            output.status.code().unwrap_or(-1)
        )
    } else {
        first.chars().take(360).collect()
    }
}

fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn parse_ssh_output(output: &str) -> (Value, Value, Vec<String>) {
    let mut hostname = String::new();
    let mut os = String::new();
    let mut cpu_cores = 0_u64;
    let mut memory_kb = 0_u64;
    let mut gpu_models = Vec::new();
    let mut capabilities = BTreeSet::new();
    let mut workspace_path = String::new();
    let mut workspace_mount = String::new();
    let mut workspace_filesystem = String::new();
    let mut disk_total_kb = 0_u64;
    let mut disk_free_kb = 0_u64;
    for line in output.lines() {
        if let Some(value) = line.strip_prefix("OPA_HOSTNAME=") {
            hostname = value.trim().into();
        } else if let Some(value) = line.strip_prefix("OPA_OS=") {
            os = value.trim().into();
        } else if let Some(value) = line.strip_prefix("OPA_CPU=") {
            cpu_cores = value.trim().parse().unwrap_or(0);
        } else if let Some(value) = line.strip_prefix("OPA_MEMORY_KB=") {
            memory_kb = value.trim().parse().unwrap_or(0);
        } else if let Some(value) = line.strip_prefix("OPA_GPU=") {
            let value = value.trim();
            if !value.is_empty() {
                gpu_models.push(value.to_string());
            }
        } else if let Some(value) = line.strip_prefix("OPA_CAPABILITY=") {
            capabilities.insert(value.trim().to_string());
        } else if let Some(value) = line.strip_prefix("OPA_WORKSPACE=") {
            workspace_path = value.trim().into();
        } else if let Some(value) = line.strip_prefix("OPA_DISK_MOUNT=") {
            workspace_mount = value.trim().into();
        } else if let Some(value) = line.strip_prefix("OPA_DISK_FS=") {
            workspace_filesystem = value.trim().into();
        } else if let Some(value) = line.strip_prefix("OPA_DISK_TOTAL_KB=") {
            disk_total_kb = value.trim().parse().unwrap_or(0);
        } else if let Some(value) = line.strip_prefix("OPA_DISK_FREE_KB=") {
            disk_free_kb = value.trim().parse().unwrap_or(0);
        }
    }
    let unique_gpu_models = gpu_models.iter().cloned().collect::<BTreeSet<_>>();
    let memory_gb = ((memory_kb as f64 / 1024.0 / 1024.0) * 10.0).round() / 10.0;
    let disk_total_bytes = disk_total_kb.saturating_mul(1024);
    let disk_free_bytes = disk_free_kb.saturating_mul(1024);
    let disk_allocatable_bytes = disk_free_bytes.saturating_mul(9) / 10;
    let mut workloads = vec!["development".into(), "data".into()];
    if !gpu_models.is_empty() {
        workloads.extend(["simulation".into(), "training".into(), "evaluation".into()]);
    }
    (
        json!({
            "source":"system_probe","gpuCount":gpu_models.len(),"gpuModels":unique_gpu_models,
            "gpuModel":unique_gpu_models.iter().next().cloned().unwrap_or_default(),
            "cpuCores":cpu_cores,"memoryGb":memory_gb,
            "workspaceStorage":{
                "path":workspace_path,"mountPoint":workspace_mount,"filesystem":workspace_filesystem,
                "totalBytes":disk_total_bytes,"freeBytes":disk_free_bytes,
                "allocatableBytes":disk_allocatable_bytes,"reservePolicy":"10_percent_free"
            }
        }),
        json!({
            "status":"succeeded","source":"ssh","hostname":hostname,"os":os,
            "capabilities":capabilities
        }),
        workloads,
    )
}

async fn probe_ssh(resource: &Value) -> ProbeOutcome {
    let credential = match resolve_ssh_credential(resource) {
        Ok(value) => value,
        Err(message) => return ProbeOutcome::unavailable(message),
    };
    let credential_source = match &credential {
        ResolvedCredential::DefaultSshConfig => "local_ssh_config",
        ResolvedCredential::SshAgent => "ssh_agent",
        ResolvedCredential::File(_) => "private_key_file",
    };
    let connection = &resource["connection"];
    let host = connection["host"].as_str().unwrap_or_default();
    let username = connection["username"].as_str().unwrap_or_default();
    let port = connection["port"].as_u64().unwrap_or(22).to_string();
    let workspace_root = connection["workspaceRoot"].as_str().unwrap_or("/workspace");
    let remote_probe = format!(
        r#"LC_ALL=C; OPA_WORKSPACE={}; printf 'OPA_HOSTNAME=%s\n' "$(hostname 2>/dev/null || true)"; printf 'OPA_OS=%s\n' "$(uname -srm 2>/dev/null || true)"; printf 'OPA_CPU=%s\n' "$(getconf _NPROCESSORS_ONLN 2>/dev/null || nproc 2>/dev/null || true)"; printf 'OPA_MEMORY_KB=%s\n' "$(awk '/MemTotal/{{print $2}}' /proc/meminfo 2>/dev/null || true)"; printf 'OPA_WORKSPACE=%s\n' "$OPA_WORKSPACE"; df -Pk "$OPA_WORKSPACE" 2>/dev/null | awk 'NR==2 {{printf "OPA_DISK_FS=%s\nOPA_DISK_TOTAL_KB=%s\nOPA_DISK_FREE_KB=%s\nOPA_DISK_MOUNT=%s\n", $1, $2, $4, $6}}'; if command -v nvidia-smi >/dev/null 2>&1; then nvidia-smi --query-gpu=name --format=csv,noheader 2>/dev/null | sed 's/^/OPA_GPU=/'; fi; for tool in docker python3 nvidia-smi isaac-sim; do if command -v "$tool" >/dev/null 2>&1; then printf 'OPA_CAPABILITY=%s\n' "$tool"; fi; done"#,
        shell_single_quote(workspace_root)
    );
    let mut command = Command::new("ssh");
    command.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=8",
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-p",
        &port,
    ]);
    if let ResolvedCredential::File(path) = credential {
        command.args(["-i", &path, "-o", "IdentitiesOnly=yes"]);
    }
    if let Some(jump_host) = connection["jumpHost"]
        .as_str()
        .filter(|value| !value.is_empty())
    {
        command.args(["-J", jump_host]);
    }
    command.args(["--", &format!("{username}@{host}"), &remote_probe]);
    let output = match command_output(command).await {
        Ok(output) => output,
        Err(message) => return ProbeOutcome::failed(message),
    };
    if !output.status.success() {
        return ProbeOutcome::failed(format!("SSH detection failed: {}", compact_error(&output)));
    }
    let (capacity, mut discovery, workloads) =
        parse_ssh_output(&String::from_utf8_lossy(&output.stdout));
    discovery["credentialSource"] = json!(credential_source);
    ProbeOutcome {
        executed: true,
        credentials_available: true,
        success: true,
        message: "SSH connections successfully, automated recognition system, CPU, memory, GPU and basic operating capability".into(),
        capacity,
        discovery,
        workloads,
    }
}

fn parse_cpu(value: &str) -> f64 {
    value
        .strip_suffix('m')
        .and_then(|number| number.parse::<f64>().ok().map(|value| value / 1000.0))
        .or_else(|| value.parse::<f64>().ok())
        .unwrap_or(0.0)
}

fn parse_memory_gb(value: &str) -> f64 {
    let split = value
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(value.len());
    let number = value[..split].parse::<f64>().unwrap_or(0.0);
    match &value[split..] {
        "m" => number / 1000.0 / 1_000_000_000.0,
        "K" => number / 1_000_000.0,
        "M" => number / 1_000.0,
        "G" => number,
        "T" => number * 1_000.0,
        "Ki" => number / 1024.0 / 1024.0,
        "Mi" => number / 1024.0,
        "Gi" => number,
        "Ti" => number * 1024.0,
        _ => number / 1024.0 / 1024.0 / 1024.0,
    }
}

fn parse_kubernetes_nodes(document: &Value) -> (Value, Value, Vec<String>) {
    let nodes = document["items"].as_array().cloned().unwrap_or_default();
    let mut cpu = 0.0;
    let mut memory_gb = 0.0;
    let mut gpu_count = 0_u64;
    let mut gpu_models = BTreeSet::new();
    let mut gpu_node_types = BTreeSet::new();
    let mut ready_nodes = 0_u64;
    let mut os_images = BTreeSet::new();
    let mut kubelet_versions = BTreeSet::new();
    let mut architectures = BTreeSet::new();
    let mut storage_classes = BTreeSet::new();
    for node in &nodes {
        let allocatable = node.pointer("/status/allocatable").unwrap_or(&Value::Null);
        cpu += allocatable["cpu"].as_str().map(parse_cpu).unwrap_or(0.0);
        memory_gb += allocatable["memory"]
            .as_str()
            .map(parse_memory_gb)
            .unwrap_or(0.0);
        let mut node_gpu_count = 0_u64;
        if let Some(values) = allocatable.as_object() {
            for (key, value) in values {
                if key.ends_with("/gpu") || key == "nvidia.com/gpu" || key == "amd.com/gpu" {
                    node_gpu_count += value
                        .as_str()
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(0);
                }
            }
        }
        gpu_count += node_gpu_count;
        let labels = node.pointer("/metadata/labels").and_then(Value::as_object);
        if node_gpu_count > 0 {
            for key in [
                "nvidia.com/gpu.product",
                "accelerator",
                "machine.cluster.vke.volcengine.com/gpu-name",
            ] {
                if let Some(value) = labels
                    .and_then(|labels| labels.get(key))
                    .and_then(Value::as_str)
                {
                    gpu_models.insert(value.to_string());
                }
            }
            if let Some(value) = labels
                .and_then(|labels| labels.get("node.kubernetes.io/instance-type"))
                .and_then(Value::as_str)
            {
                gpu_node_types.insert(value.to_string());
            }
        }
        if let Some(value) = labels
            .and_then(|labels| labels.get("storage.openphysicalai.io/class"))
            .and_then(Value::as_str)
        {
            storage_classes.insert(value.to_string());
        }
        let ready = node
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .is_some_and(|conditions| {
                conditions
                    .iter()
                    .any(|condition| condition["type"] == "Ready" && condition["status"] == "True")
            });
        ready_nodes += u64::from(ready);
        if let Some(value) = node
            .pointer("/status/nodeInfo/osImage")
            .and_then(Value::as_str)
        {
            os_images.insert(value.to_string());
        }
        if let Some(value) = node
            .pointer("/status/nodeInfo/kubeletVersion")
            .and_then(Value::as_str)
        {
            kubelet_versions.insert(value.to_string());
        }
        if let Some(value) = node
            .pointer("/status/nodeInfo/architecture")
            .and_then(Value::as_str)
        {
            architectures.insert(value.to_string());
        }
    }
    let memory_gb = (memory_gb * 10.0).round() / 10.0;
    (
        json!({
            "source":"system_probe","nodeCount":nodes.len(),"readyNodeCount":ready_nodes,
            "gpuCount":gpu_count,"gpuModels":gpu_models,"gpuNodeTypes":gpu_node_types,
            "gpuModel":gpu_models.iter().next().cloned().unwrap_or_default(),
            "cpuCores":cpu.round() as u64,"memoryGb":memory_gb
        }),
        json!({
            "status":"succeeded","source":"kubernetes","nodeCount":nodes.len(),"readyNodeCount":ready_nodes,
            "osImages":os_images,"kubeletVersions":kubelet_versions,"architectures":architectures,
            "storageClasses":storage_classes
        }),
        vec![
            "data".into(),
            "simulation".into(),
            "training".into(),
            "evaluation".into(),
        ],
    )
}

async fn probe_kubernetes(resource: &Value, credential_dir: &Path) -> ProbeOutcome {
    if let Err(message) = resolve_kubeconfig(resource, credential_dir) {
        return ProbeOutcome::unavailable(message);
    }
    let execution = json!({"resourceSnapshot":resource,"gatewaySnapshot":resource["gatewaySnapshot"],"namespace":resource["connection"]["namespace"]});
    let output = match crate::executor::kube_output(
        &execution,
        credential_dir,
        &["get", "nodes", "-o", "json"],
        None,
    )
    .await
    {
        Ok(output) => output,
        Err(error) => return ProbeOutcome::failed(format!("Kubernetes has failed: {error}")),
    };
    let document: Value = match serde_json::from_str(&output) {
        Ok(value) => value,
        Err(error) => {
            return ProbeOutcome::failed(format!("kubectl returns invalid JSON: {error}"));
        }
    };
    let (capacity, discovery, workloads) = parse_kubernetes_nodes(&document);
    ProbeOutcome {
        executed: true,
        credentials_available: true,
        success: true,
        message: "Kubernetes was successfully connected, automatic node, CPU, memory, GPU and cluster version".into(),
        capacity,
        discovery,
        workloads,
    }
}

pub async fn probe(resource: &Value, credential_dir: &Path) -> ProbeOutcome {
    if resource["resourceType"] == "ssh_machine" {
        probe_ssh(resource).await
    } else {
        probe_kubernetes(resource, credential_dir).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ssh_capacity_without_persisting_raw_output() {
        let (capacity, discovery, workloads) = parse_ssh_output(
            "OPA_HOSTNAME=dev-01\nOPA_OS=Linux 6.8 x86_64\nOPA_CPU=32\nOPA_MEMORY_KB=131072000\nOPA_GPU=NVIDIA L40S\nOPA_GPU=NVIDIA L40S\nOPA_CAPABILITY=docker\nOPA_WORKSPACE=/workspace\nOPA_DISK_FS=/dev/nvme0n1p1\nOPA_DISK_TOTAL_KB=1048576000\nOPA_DISK_FREE_KB=734003200\nOPA_DISK_MOUNT=/workspace\n",
        );
        assert_eq!(capacity["gpuCount"], 2);
        assert_eq!(capacity["cpuCores"], 32);
        assert_eq!(capacity["memoryGb"], 125.0);
        assert_eq!(
            capacity["workspaceStorage"]["allocatableBytes"],
            676_457_349_120_u64
        );
        assert_eq!(capacity["workspaceStorage"]["mountPoint"], "/workspace");
        assert_eq!(discovery["hostname"], "dev-01");
        assert!(workloads.contains(&"simulation".to_string()));
    }

    #[test]
    fn parses_kubernetes_allocatable_capacity() {
        let nodes = json!({"items":[{
            "metadata":{"labels":{"nvidia.com/gpu.product":"NVIDIA-H100-80GB-HBM3","node.kubernetes.io/instance-type":"gpu.large"}},
            "status":{"allocatable":{"cpu":"64000m","memory":"263882790Ki","nvidia.com/gpu":"8"},
            "conditions":[{"type":"Ready","status":"True"}],
            "nodeInfo":{"osImage":"Ubuntu 22.04","kubeletVersion":"v1.32.1","architecture":"amd64"}}
        }]});
        let (capacity, discovery, _) = parse_kubernetes_nodes(&nodes);
        assert_eq!(capacity["nodeCount"], 1);
        assert_eq!(capacity["gpuCount"], 8);
        assert_eq!(capacity["cpuCores"], 64);
        assert_eq!(capacity["gpuModel"], "NVIDIA-H100-80GB-HBM3");
        assert_eq!(capacity["gpuNodeTypes"][0], "gpu.large");
        assert_eq!(discovery["readyNodeCount"], 1);
        assert!((parse_memory_gb("87023378985544m") - 87.023378985544).abs() < 0.000001);
    }

    #[test]
    fn missing_ssh_environment_reference_falls_back_to_local_defaults() {
        let resource = json!({"credentialRef":"env://OPENPHYSICALAI_TEST_MISSING_SSH"});
        assert!(matches!(
            resolve_ssh_credential(&resource),
            Ok(ResolvedCredential::DefaultSshConfig)
        ));
    }
}
