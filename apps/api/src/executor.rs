//! Real, bounded execution of platform-owned tasks. Arbitrary images/commands
//! from assistants are intentionally not accepted by this first executor.
use crate::resource_probe::{ResolvedCredential, resolve_kubeconfig, resolve_ssh_credential};
use anyhow::{Context, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

const WORKER: &str = include_str!("worker.py");
const SUPERVISOR: &str = include_str!("ssh_supervisor.py");
const CONTAINER: &str = include_str!("simulation_container.py");
const PREPARATION: &str = include_str!("lerobot_prepare.py");
fn worker_source() -> String {
    format!(
        "{}\n{}\n{PREPARATION}\n{WORKER}",
        crate::indoor::WORKER,
        crate::humanoid::WORKER
    )
}
pub fn bundle_digest() -> String {
    hex::encode(Sha256::digest(format!(
        "{WORKER}{SUPERVISOR}{CONTAINER}{PREPARATION}{}{}{}{}{}",
        crate::operators::SOURCE,
        crate::simulation::ENGINE_SOURCE,
        crate::indoor::WORKER,
        crate::indoor::SCENE,
        crate::humanoid::WORKER
    )))
}

pub fn verify_dispatch(execution: &Value) -> anyhow::Result<()> {
    if execution["spec"]["bundleDigest"] != bundle_digest() {
        bail!(
            "The code version has been changed, please try again after canceling the unsubmitted old task to refreeze the plan; the original task can still be synchronized or cancelled"
        );
    }
    let operator = crate::operators::find(execution["task"].as_str().unwrap_or_default())?;
    if execution["spec"]["operator"] != operator {
        bail!("The countersum contract has changed. Recreate the task.");
    }
    validate_kubernetes_payload(execution)?;
    Ok(())
}

/// Linux bounds each command argument/environment entry independently, even if
/// the total Job object is below Kubernetes' size limit. Never attempt a Job
/// that can only fail with E2BIG; leave headroom for the environment key/NUL.
pub(crate) fn validate_kubernetes_payload(execution: &Value) -> anyhow::Result<()> {
    if execution["driver"] == "kubernetes"
        && (worker_source().len() > 120 * 1024 || execution["spec"].to_string().len() > 120 * 1024)
    {
        bail!(
            "K8s task input exceeding the security transfer limit, narrow the Episode sample range"
        );
    }
    Ok(())
}
const SSH_CONTROL: &str = r#"
import sys,json,os,subprocess,fcntl,time
from pathlib import Path
x=json.load(sys.stdin)
os.umask(0o077)
root=Path(x['root'])
if any(p.is_symlink() for p in [root,*root.parents]): raise RuntimeError('symlink workspace is not allowed')
if x['action']=='start':
 root.mkdir(parents=True,exist_ok=True,mode=0o700)
 with (root/'launch.lock').open('a') as lock:
  fcntl.flock(lock,fcntl.LOCK_EX)
  if not (root/'launch.json').exists():
   for name,content in [('worker.py',x['worker']),('supervisor.py',x['supervisor']),('simulation_container.py',x['container']),('input.json',json.dumps(x['spec']))]:
    (root/name).write_text(content)
   (root/'launch.json').write_text(json.dumps({'runId':x['runId'],'time':time.time()}))
   with (root/'supervisor.log').open('ab') as log:
    subprocess.Popen([sys.executable,str(root/'supervisor.py'),str(root)],stdin=subprocess.DEVNULL,stdout=log,stderr=log,start_new_session=True,close_fds=True)
  elif json.loads((root/'launch.json').read_text())['runId']!=x['runId']:
   raise RuntimeError('run ownership mismatch')
 print(json.dumps({'accepted':True}))
else:
 if not (root/'launch.json').exists(): raise RuntimeError('run has not been submitted')
 if json.loads((root/'launch.json').read_text())['runId']!=x['runId']: raise RuntimeError('run ownership mismatch')
 if x['action']=='cancel': (root/'cancel').touch()
 status=json.loads((root/'status.json').read_text()) if (root/'status.json').exists() else {'status':'submitting'}
 if status['status']=='running' and time.time()-status.get('observedAt',0)>15: status['status']='unknown'
 log=''
 log_limit=131072 if x.get('spec',{}).get('task')=='lerobot-prepare' else 32768
 if (root/'worker.log').exists():
  with (root/'worker.log').open('rb') as f:
   f.seek(0,2); f.seek(max(0,f.tell()-log_limit)); log=f.read(log_limit).decode('utf-8','replace')
 status['logs']=log
 print(json.dumps(status))
"#;

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

pub(crate) async fn prepare_namespace(resource: &Value, dir: &Path) -> anyhow::Result<Value> {
    let namespace = resource["connection"]["namespace"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("default");
    if namespace.len() > 63
        || !namespace
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || namespace.starts_with('-')
        || namespace.ends_with('-')
    {
        bail!("Invalid Namespace Name");
    }
    let execution = json!({"namespace":namespace,"resourceSnapshot":resource});
    let existing = kube_output(
        &execution,
        dir,
        &[
            "get",
            "namespace",
            namespace,
            "--ignore-not-found",
            "-o",
            "name",
        ],
        None,
    )
    .await?;
    if !existing.trim().is_empty() {
        return Ok(json!({"namespace":namespace,"created":false}));
    }
    // Create only the exact configured namespace. No RBAC, quotas, or existing objects are overwritten.
    let manifest = json!({"apiVersion":"v1","kind":"Namespace","metadata":{"name":namespace,"labels":{"app.kubernetes.io/managed-by":"openphysicalai"}}});
    match kube_output(
        &execution,
        dir,
        &["create", "-f", "-", "-o", "name"],
        Some(manifest.to_string()),
    )
    .await
    {
        Ok(_) => Ok(json!({"namespace":namespace,"created":true})),
        Err(error) => {
            let found = kube_output(
                &execution,
                dir,
                &[
                    "get",
                    "namespace",
                    namespace,
                    "--ignore-not-found",
                    "-o",
                    "name",
                ],
                None,
            )
            .await?;
            if found.trim().is_empty() {
                Err(error)
            } else {
                Ok(json!({"namespace":namespace,"created":false}))
            }
        }
    }
}

pub fn validate_config(config: &Value) -> anyhow::Result<()> {
    let operator = crate::operators::find(config["task"].as_str().unwrap_or_default())?;
    crate::operators::timeout(&operator, config)?;
    if config.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !["task", "delaySeconds", "timeoutSeconds"].contains(&k.as_str()))
    }) {
        bail!("Could not close temporary folder: %s");
    }
    if config.get("delaySeconds").is_some()
        && config["delaySeconds"].as_u64().is_none_or(|n| n > 30)
    {
        bail!("DelaySeconds must be integer of 0.30");
    }
    Ok(())
}

pub fn plan(run: &Value, resource: &Value, runtime: &Value) -> anyhow::Result<Value> {
    let id = run["id"].as_str().context("missing run ID")?;
    if !id.starts_with("run-") || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!("invalid run ID");
    }
    let config = &run["config"]["executor"];
    validate_config(config)?;
    let operator = crate::operators::find(config["task"].as_str().unwrap_or_default())?;
    if !operator["resourceTypes"]
        .as_array()
        .is_some_and(|types| types.contains(&resource["resourceType"]))
    {
        bail!("This algorithm does not support the selected resource type");
    }
    let deadline = crate::operators::timeout(&operator, config)?;
    let dataset = &run["config"]["sourceSnapshot"];
    let simulation =
        config["task"] == "simulation-smoke" || crate::indoor::is_capture_task(&config["task"]);
    if !simulation && !dataset["id"].is_string() {
        bail!("Existing version of the data set must be specified");
    }
    crate::operators::validate_input(&operator, dataset)?;
    let mut spec = json!({"runId":id,"task":config["task"],"operator":operator,"bundleDigest":bundle_digest(),"timeoutSeconds":deadline,"delaySeconds":config["delaySeconds"].as_u64().unwrap_or(0),
        "dataset":{"id":dataset["id"],"name":dataset["name"],"version":dataset["version"],"sourceUri":dataset["sourceUri"]}});
    if config["task"] == "lerobot-prepare" {
        if !run["config"]["preparationSnapshot"].is_object()
            || !run["config"]["preparationFingerprint"].is_string()
        {
            bail!("LeRobot preparation requires frozen formulations and operating environments");
        }
        let normalized = crate::dataset_preparation::validate_runtime(
            resource["resourceType"].as_str().unwrap_or_default(),
            &run["config"]["preparationRuntime"],
        )
        .map_err(|error| anyhow::anyhow!(error.message))?;
        let frozen_runtime = &run["config"]["preparationSnapshot"]["runtime"];
        if normalized != run["config"]["preparationRuntime"]
            || !resource["id"].is_string()
            || frozen_runtime["resourceId"] != resource["id"]
            || frozen_runtime["resourceType"] != resource["resourceType"]
            || frozen_runtime["configuration"] != normalized
        {
            bail!(
                "Data Preparation Operating Environment does not match the freezer formulation, recreate the task"
            );
        }
        spec["preparation"] = run["config"]["preparationSnapshot"].clone();
        spec["preparationFingerprint"] = run["config"]["preparationFingerprint"].clone();
        spec["preparationRuntime"] = run["config"]["preparationRuntime"].clone();
    }
    if simulation {
        let rt = &run["config"]["simulationRuntimeSnapshot"];
        if !rt["id"].is_string() || rt["resourceId"] != resource["id"] {
            bail!("Lack of matching simulation environment snapshots");
        }
        spec["simulationRuntime"] = json!({
            "id":rt["id"],"engineId":rt["engineId"],"engineVersion":rt["engineVersion"],
            "backend":rt["backend"],"acceptIsaacLicense":rt["acceptIsaacLicense"],
            "pythonExecutable":rt["pythonExecutable"],"containerImage":rt["containerImage"],
            "cpu":rt["cpu"],"memoryGiB":rt["memoryGiB"],"gpuCount":rt["gpuCount"]
        });
        spec["runtimeFingerprint"] = run["config"]["runtimeFingerprint"].clone();
        spec["dataset"] = json!({"id":null,"version":null});
        if crate::indoor::is_capture_task(&config["task"]) {
            spec["capture"] = run["config"]["captureSnapshot"].clone();
            spec["captureFingerprint"] = run["config"]["captureFingerprint"].clone();
            spec["captureStorage"] = run["config"]["captureStorage"].clone();
        }
    }
    if config["task"] == "hawor-runtime-check" {
        if resource["resourceType"] != "ssh_machine" {
            bail!("HaWoR Environment Check Current Requirements Docker and GPU on SSH Developer");
        }
        let image = runtime["haworImage"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context(
                "Please configure the HAWOR private mirror summary in the configuration center",
            )?;
        let Some((repository, digest)) = image.split_once("@sha256:") else {
            bail!("OPA_HAWOR_IMAGE has to lock on SHA-256 Summary");
        };
        if repository.is_empty()
            || repository.starts_with('-')
            || image.chars().any(char::is_whitespace)
            || digest.len() != 64
            || !digest.bytes().all(|b| b.is_ascii_hexdigit())
        {
            bail!("OPA_HAWOR_IMAGE format is not valid");
        }
        spec["runtimeImage"] = json!(image);
    }
    let hash = hex::encode(Sha256::digest(format!(
        "{spec}{WORKER}{SUPERVISOR}{runtime}{}",
        resource["connection"]
    )));
    let mut execution = json!({"mode":"remote","submitted":false,"task":config["task"],"spec":spec,
        "planHash":hash,"resourceSnapshot":resource,"externalId":format!("opa-{id}"),"deadlineSeconds":deadline});
    match resource["resourceType"].as_str() {
        Some("ssh_machine") => {
            let workspace = resource["connection"]["workspaceRoot"]
                .as_str()
                .unwrap_or("/workspace");
            if !workspace.starts_with('/') || workspace.split('/').any(|v| v == "..") {
                bail!("SSH work directory must be absolute path and not include...");
            }
            execution["driver"] = json!("ssh");
            execution["workDir"] = json!(format!(
                "{}/.openphysicalai/runs/{id}",
                workspace.trim_end_matches('/')
            ));
        }
        Some("kubernetes_cluster") => {
            execution["driver"] = json!("kubernetes");
            execution["namespace"] = resource["connection"]["namespace"].clone();
            execution["image"] = runtime["workerImage"].clone();
        }
        _ => bail!("The resource does not support real implementation"),
    }
    if simulation {
        let rt = &run["config"]["simulationRuntimeSnapshot"];
        execution["pythonExecutable"] = rt["pythonExecutable"].clone();
        if execution["driver"] == "kubernetes" {
            execution["image"] = rt["containerImage"].clone();
            let mut resources = json!({"requests":{"cpu":rt["cpu"].to_string(),"memory":format!("{}Gi",rt["memoryGiB"])},"limits":{"cpu":rt["cpu"].to_string(),"memory":format!("{}Gi",rt["memoryGiB"])}});
            if rt["gpuCount"] == 1 {
                resources["limits"]["nvidia.com/gpu"] = json!(1);
                resources["requests"]["nvidia.com/gpu"] = json!(1);
            }
            execution["kubernetesResources"] = resources;
        }
    }
    if config["task"] == "lerobot-prepare" {
        let rt = &run["config"]["preparationRuntime"];
        execution["pythonExecutable"] = rt["pythonExecutable"].clone();
        if execution["driver"] == "kubernetes" {
            execution["image"] = rt["containerImage"].clone();
            execution["kubernetesResources"] = json!({
                "requests":{"cpu":rt["cpu"].to_string(),"memory":format!("{}Gi",rt["memoryGiB"]),"ephemeral-storage":"1Gi"},
                "limits":{"cpu":rt["cpu"].to_string(),"memory":format!("{}Gi",rt["memoryGiB"]),"ephemeral-storage":"8Gi"}
            });
        }
    }
    validate_kubernetes_payload(&execution)?;
    Ok(execution)
}

async fn output(mut command: Command, input: Option<String>) -> anyhow::Result<String> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let result = timeout(Duration::from_secs(25), async {
        let mut child = command.spawn().context("Could not start ssh / kubectl")?;
        if let Some(input) = input {
            child
                .stdin
                .take()
                .context("stdin unavailable")?
                .write_all(input.as_bytes())
                .await?;
        }
        let result = child.wait_with_output().await?;
        if !result.status.success() {
            bail!(
                "Remote command failed: {}",
                String::from_utf8_lossy(&result.stderr)
                    .chars()
                    .take(800)
                    .collect::<String>()
            );
        }
        if result.stdout.len() > 512 * 1024 {
            bail!("Remote response exceeding size limit");
        }
        Ok(String::from_utf8_lossy(&result.stdout).to_string())
    })
    .await
    .context("Remote operation in excess of 25 seconds; submission status may be unknown, please synchronize state, do not create jobs again")?;
    result
}

fn kubectl(execution: &Value, dir: &Path) -> anyhow::Result<Command> {
    let resource = &execution["resourceSnapshot"];
    let kubeconfig = resolve_kubeconfig(resource, dir).map_err(anyhow::Error::msg)?;
    let mut command = Command::new("kubectl");
    command.args(["--kubeconfig", &kubeconfig, "--request-timeout=15s"]);
    if let Some(context) = resource["connection"]["context"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        command.args(["--context", context]);
    }
    command.args([
        "--namespace",
        execution["namespace"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("default"),
    ]);
    Ok(command)
}

pub(crate) async fn kube_output(
    execution: &Value,
    dir: &Path,
    args: &[&str],
    input: Option<String>,
) -> anyhow::Result<String> {
    let mut command = kubectl(execution, dir)?;
    let mut gateway = crate::k8s_gateway::open(execution, dir).await?;
    if let Some(tunnel) = gateway.as_ref() {
        command.args([
            "--server",
            &tunnel.server,
            "--tls-server-name",
            &tunnel.tls_name,
        ]);
        // A process-level HTTPS proxy must not intercept the loopback connection.
        command
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("no_proxy", "127.0.0.1,localhost");
    } else if let Some(server) = execution["resourceSnapshot"]["connection"]["apiServer"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        command.args(["--server", server]);
    }
    command.args(args);
    let result = output(command, input).await;
    if let Some(tunnel) = gateway.as_mut() {
        let _ = tunnel.child.kill().await;
        let _ = tunnel.child.wait().await;
    }
    result
}

async fn ssh(execution: &Value, action: &str) -> anyhow::Result<Value> {
    let resource = &execution["resourceSnapshot"];
    let connection = &resource["connection"];
    let host = connection["host"].as_str().context("missing SSH host")?;
    let user = connection["username"]
        .as_str()
        .context("missing SSH username")?;
    if host.starts_with('-') || user.starts_with('-') {
        bail!("invalid SSH target");
    }
    let mut command = Command::new("ssh");
    command.args([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=8",
        "-o",
        "StrictHostKeyChecking=yes",
        "-p",
        &connection["port"].as_u64().unwrap_or(22).to_string(),
    ]);
    if let ResolvedCredential::File(path) =
        resolve_ssh_credential(resource).map_err(anyhow::Error::msg)?
    {
        command.args(["-i", &path, "-o", "IdentitiesOnly=yes"]);
    }
    if let Some(jump) = connection["jumpHost"].as_str().filter(|s| !s.is_empty()) {
        command.args(["-J", jump]);
    }
    command.args([
        "--",
        &format!("{user}@{host}"),
        &format!("python3 -c {}", quote(SSH_CONTROL)),
    ]);
    let input = json!({"action":action,"root":execution["workDir"],"runId":execution["spec"]["runId"],"spec":execution["spec"],"worker":worker_source(),"supervisor":SUPERVISOR,"container":CONTAINER});
    serde_json::from_str(&output(command, Some(input.to_string())).await?)
        .context("SSH returns invalid JSON")
}

pub fn job_manifest(execution: &Value) -> Value {
    let labels = json!({"app.kubernetes.io/managed-by":"openphysicalai","openphysicalai-run":execution["spec"]["runId"]});
    let pull_secrets: Vec<Value> = execution["resourceSnapshot"]["connection"]["imagePullSecrets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|name| json!({"name":name}))
        .collect();
    let mut manifest = json!({"apiVersion":"batch/v1","kind":"Job","metadata":{"name":execution["externalId"],"labels":labels,"annotations":{"openphysicalai-plan":execution["planHash"]}},
        "spec":{"backoffLimit":0,"activeDeadlineSeconds":execution["deadlineSeconds"],"ttlSecondsAfterFinished":86400,
            "template":{"metadata":{"labels":labels},"spec":{"restartPolicy":"Never","automountServiceAccountToken":false,"imagePullSecrets":pull_secrets,
                "securityContext":{"runAsNonRoot":true,"runAsUser":65532,"runAsGroup":65532,"seccompProfile":{"type":"RuntimeDefault"}},
                "containers":[{"name":"worker","image":execution["image"],"imagePullPolicy":"IfNotPresent",
                    "command":["python3","-u","-c",worker_source()],"env":[{"name":"OPA_INPUT","value":execution["spec"].to_string()}],
                    "resources":execution["spec"]["operator"]["kubernetesResources"],
                    "securityContext":{"allowPrivilegeEscalation":false,"readOnlyRootFilesystem":true,"capabilities":{"drop":["ALL"]}}}]}}}});
    if execution["task"] == "simulation-smoke" || crate::indoor::is_capture_task(&execution["task"])
    {
        let pod = &mut manifest["spec"]["template"]["spec"];
        pod["securityContext"]["fsGroup"] = json!(65532);
        pod["volumes"] = json!([{"name":"scratch","emptyDir":{"sizeLimit":"8Gi"}}]);
        let container = &mut pod["containers"][0];
        container["command"][0] = execution["pythonExecutable"].clone();
        container["resources"] = execution["kubernetesResources"].clone();
        container["volumeMounts"] = json!([{"name":"scratch","mountPath":"/tmp"}]);
        container["env"].as_array_mut().unwrap().extend([
            json!({"name":"HOME","value":"/tmp"}),
            json!({"name":"XDG_CACHE_HOME","value":"/tmp/.cache"}),
        ]);
        if execution["spec"]["simulationRuntime"]["engineId"] == "isaac-sim" {
            pod["securityContext"]["runAsUser"] = json!(1234);
            pod["securityContext"]["runAsGroup"] = json!(1234);
            pod["securityContext"]["fsGroup"] = json!(1234);
            pod["containers"][0]["env"].as_array_mut().unwrap().extend([
                json!({"name":"ACCEPT_EULA","value":if execution["spec"]["simulationRuntime"]["acceptIsaacLicense"]==true {"Y"} else {"N"}}),
                json!({"name":"PRIVACY_CONSENT","value":"N"}),
                json!({"name":"NVIDIA_DRIVER_CAPABILITIES","value":"compute,utility,graphics,video"})]);
            for (i, path) in [
                ".cache",
                ".nv",
                ".nvidia-omniverse",
                ".local",
                "kit/cache",
                "kit/logs",
                "kit/data",
            ]
            .into_iter()
            .enumerate()
            {
                let name = format!("isaac-cache-{i}");
                pod["volumes"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"name":name,"emptyDir":{"sizeLimit":"2Gi"}}));
                pod["containers"][0]["volumeMounts"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"name":name,"mountPath":format!("/isaac-sim/{path}")}));
            }
        }
    }
    if execution["task"] == "lerobot-prepare" {
        let pod = &mut manifest["spec"]["template"]["spec"];
        pod["securityContext"]["fsGroup"] = json!(65532);
        pod["volumes"] = json!([{"name":"scratch","emptyDir":{"sizeLimit":"8Gi"}}]);
        let container = &mut pod["containers"][0];
        container["command"][0] = execution["pythonExecutable"].clone();
        container["workingDir"] = json!("/tmp");
        container["resources"] = execution["kubernetesResources"].clone();
        container["volumeMounts"] = json!([{"name":"scratch","mountPath":"/tmp"}]);
        container["env"].as_array_mut().unwrap().extend([
            json!({"name":"HOME","value":"/tmp"}),
            json!({"name":"TMPDIR","value":"/tmp"}),
            json!({"name":"XDG_CACHE_HOME","value":"/tmp/.cache"}),
            json!({"name":"HF_HOME","value":"/tmp/.cache/huggingface"}),
            json!({"name":"HF_DATASETS_CACHE","value":"/tmp/.cache/huggingface/datasets"}),
            json!({"name":"HF_HUB_OFFLINE","value":"1"}),
            json!({"name":"HF_DATASETS_OFFLINE","value":"1"}),
            json!({"name":"PYTHONDONTWRITEBYTECODE","value":"1"}),
            json!({"name":"OMP_NUM_THREADS","value":execution["spec"]["preparationRuntime"]["cpu"].to_string()}),
            json!({"name":"MKL_NUM_THREADS","value":execution["spec"]["preparationRuntime"]["cpu"].to_string()}),
        ]);
    }
    manifest
}

fn verify_owner(execution: &Value, job: &Value) -> anyhow::Result<()> {
    if job["metadata"]["labels"]["openphysicalai-run"] != execution["spec"]["runId"]
        || job["metadata"]["annotations"]["openphysicalai-plan"] != execution["planHash"]
    {
        bail!("Job Ownership / Planned Fingerprints Unmatched, Refuse Operation");
    }
    if execution["externalUid"].is_string() && execution["externalUid"] != job["metadata"]["uid"] {
        bail!("Job UID changed, operation denied");
    }
    Ok(())
}

async fn get_job(execution: &Value, dir: &Path) -> anyhow::Result<Value> {
    let response = kube_output(
        execution,
        dir,
        &[
            "get",
            "job",
            execution["externalId"].as_str().unwrap(),
            "--ignore-not-found",
            "-o",
            "json",
        ],
        None,
    )
    .await?;
    if response.trim().is_empty() {
        bail!("job_missing");
    }
    let job: Value = serde_json::from_str(&response)?;
    verify_owner(execution, &job)?;
    Ok(job)
}

pub async fn submit(execution: &Value, dir: &Path) -> anyhow::Result<Value> {
    verify_dispatch(execution)?;
    if execution["driver"] == "ssh" {
        return ssh(execution, "start").await;
    }
    // A retry of an uncertain submission can only reconcile this exact owned Job.
    let job: Value = match kube_output(
        execution,
        dir,
        &["create", "-f", "-", "-o", "json"],
        Some(job_manifest(execution).to_string()),
    )
    .await
    {
        Ok(value) => serde_json::from_str(&value)?,
        Err(error) => match get_job(execution, dir).await {
            Ok(job) => job,
            Err(_) => return Err(error),
        },
    };
    verify_owner(execution, &job)?;
    Ok(json!({"accepted":true,"uid":job["metadata"]["uid"]}))
}

pub fn job_status(job: &Value) -> &'static str {
    let conditions = job["status"]["conditions"].as_array();
    if conditions.is_some_and(|v| {
        v.iter()
            .any(|c| c["type"] == "Complete" && c["status"] == "True")
    }) {
        "completed"
    } else if conditions.is_some_and(|v| {
        v.iter()
            .any(|c| c["type"] == "Failed" && c["status"] == "True")
    }) {
        "failed"
    } else if job["status"]["active"].as_u64().unwrap_or(0) > 0 {
        "running"
    } else {
        "submitted"
    }
}

fn pod_diagnostics(job: &Value, pods: &Value) -> Vec<Value> {
    pods["items"].as_array().into_iter().flatten()
        .filter(|p| p["metadata"]["ownerReferences"].as_array().is_some_and(|refs| refs.iter().any(|r| r["kind"] == "Job" && r["uid"] == job["metadata"]["uid"])))
        .take(4).map(|p| {
            let states: Vec<_> = ["initContainerStatuses", "containerStatuses"].iter().flat_map(|key| p["status"][key].as_array().into_iter().flatten()).map(|c| json!({"name":c["name"],"state":c["state"],"restartCount":c["restartCount"]})).collect();
            json!({"name":p["metadata"]["name"],"phase":p["status"]["phase"],"conditions":p["status"]["conditions"],"containers":states})
        }).collect()
}

fn observed_job_status(job: &Value, pods: &[Value]) -> &'static str {
    let status = job_status(job);
    // Job.active includes Pending pods; only a running container proves execution.
    if status == "running"
        && !pods.iter().any(|p| {
            p["containers"]
                .as_array()
                .is_some_and(|cs| cs.iter().any(|c| c["state"]["running"].is_object()))
        })
    {
        "submitted"
    } else {
        status
    }
}

fn kubernetes_log_arguments(execution: &Value) -> Vec<String> {
    let limit = if execution["task"] == "lerobot-prepare" {
        131072
    } else {
        32768
    };
    vec![
        "logs".to_owned(),
        format!("job/{}", execution["externalId"].as_str().unwrap()),
        "--tail=100".to_owned(),
        format!("--limit-bytes={limit}"),
        "--pod-running-timeout=1s".to_owned(),
    ]
}

pub async fn observe(execution: &Value, dir: &Path) -> anyhow::Result<Value> {
    if execution["driver"] == "ssh" {
        return ssh(execution, "status").await;
    }
    let job = get_job(execution, dir).await?;
    let pod_response = kube_output(
        execution,
        dir,
        &[
            "get",
            "pods",
            "-l",
            &format!("job-name={}", execution["externalId"].as_str().unwrap()),
            "-o",
            "json",
        ],
        None,
    )
    .await;
    let pods = pod_response
        .as_ref()
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .map(|value| pod_diagnostics(&job, &value))
        .unwrap_or_default();
    let log_arguments = kubernetes_log_arguments(execution);
    let logs = kube_output(
        execution,
        dir,
        &log_arguments.iter().map(String::as_str).collect::<Vec<_>>(),
        None,
    )
    .await;
    Ok(
        json!({"status":observed_job_status(&job, &pods),"uid":job["metadata"]["uid"],"logs":logs.as_ref().ok(),"logError":logs.err().map(|e|e.to_string()),"conditions":job["status"]["conditions"],"pods":pods,"podError":pod_response.err().map(|e|e.to_string())}),
    )
}

pub async fn cancel(execution: &Value, dir: &Path) -> anyhow::Result<Value> {
    if execution["driver"] == "ssh" {
        return ssh(execution, "cancel").await;
    }
    if let Err(error) = get_job(execution, dir).await {
        if error.to_string() == "job_missing" {
            return Ok(json!({"status":"cancelled","reason":"job_confirmed_absent"}));
        }
        return Err(error);
    }
    kube_output(
        execution,
        dir,
        &[
            "delete",
            "job",
            execution["externalId"].as_str().unwrap(),
            "--cascade=foreground",
            "--wait=true",
            "--timeout=15s",
        ],
        None,
    )
    .await?;
    Ok(json!({"status":"cancelled","reason":"owned_job_deleted"}))
}

pub fn verified_result(execution: &Value, logs: &str) -> Option<Value> {
    let reports: Vec<_> = logs
        .lines()
        .filter_map(|l| l.strip_prefix("OPA_RESULT="))
        .collect();
    if reports.len() != 1 {
        return None;
    }
    let result: Value = serde_json::from_str(reports[0]).ok()?;
    (result["runId"] == execution["spec"]["runId"]
        && result["task"] == execution["task"]
        && result["datasetId"] == execution["spec"]["dataset"]["id"]
        && result["datasetVersion"] == execution["spec"]["dataset"]["version"]
        && result["operatorVersion"] == execution["spec"]["operator"]["version"]
        && result["bundleDigest"] == execution["spec"]["bundleDigest"]
        && result["schema"] == "openphysicalai.execution-result/v1")
        .then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn preparation_transport_preserves_large_bounded_result_lines() {
        let root = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("opa-result-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("launch.json"), r#"{"runId":"run-large"}"#).unwrap();
        std::fs::write(root.join("status.json"), r#"{"status":"completed"}"#).unwrap();
        let result = json!({"runId":"run-large","boundedEvidence":"x".repeat(100_000)});
        let line = format!("OPA_RESULT={result}\n");
        std::fs::write(
            root.join("worker.log"),
            format!("{}\n{line}", "p".repeat(160_000)),
        )
        .unwrap();
        let mut command = Command::new("python3");
        command.args(["-c", SSH_CONTROL]);
        let payload = json!({"action":"observe","root":root,"runId":"run-large","spec":{"task":"lerobot-prepare"}});
        let response = output(command, Some(payload.to_string())).await;
        std::fs::remove_dir_all(&root).unwrap();
        let response: Value = serde_json::from_str(&response.unwrap()).unwrap();
        let logs = response["logs"].as_str().unwrap();
        assert!(logs.len() <= 131072);
        assert!(logs.ends_with(&line));
    }
    #[test]
    fn preparation_requires_frozen_recipe_and_safe_interpreter() {
        let resource = json!({"id":"resource-ssh","resourceType":"ssh_machine","connection":{"workspaceRoot":"/opt/workspace"}});
        let mut run = json!({"id":"run-prepare","config":{"executor":{"task":"lerobot-prepare","timeoutSeconds":1800},
            "sourceSnapshot":{"id":"source","version":"v1","sourceUri":"s3://bucket/source"},
            "preparationSnapshot":{"schema":"openphysicalai.lerobot-preparation/v1","runtime":{"resourceId":"resource-ssh","resourceType":"ssh_machine","configuration":{"pythonExecutable":"/opt/runtime/bin/python"}}},
            "preparationFingerprint":"frozen","preparationRuntime":{"pythonExecutable":"/opt/runtime/bin/python"}}});
        let execution = plan(&run, &resource, &json!({})).unwrap();
        assert_eq!(execution["deadlineSeconds"], 1800);
        assert_eq!(execution["driver"], "ssh");
        assert_eq!(
            execution["spec"]["preparation"],
            run["config"]["preparationSnapshot"]
        );
        assert!(
            plan(
                &run,
                &json!({"resourceType":"kubernetes_cluster"}),
                &json!({})
            )
            .is_err()
        );
        for path in [
            "python",
            "/bin/python --unsafe",
            "/tmp/../bin/python",
            "/tmp/$(command)",
        ] {
            run["config"]["preparationRuntime"]["pythonExecutable"] = json!(path);
            assert!(plan(&run, &resource, &json!({})).is_err());
        }
        run["config"]["preparationRuntime"]["pythonExecutable"] = json!("/opt/runtime/bin/python");
        run["config"]["preparationSnapshot"] = Value::Null;
        assert!(plan(&run, &resource, &json!({})).is_err());
    }
    fn kubernetes_preparation() -> (Value, Value) {
        let runtime = json!({"pythonExecutable":"/usr/local/bin/python3","containerImage":format!("registry.example/opa/lerobot@sha256:{}","a".repeat(64)),"cpu":2,"memoryGiB":8});
        let resource = json!({"id":"resource-k8s","resourceType":"kubernetes_cluster","connection":{"namespace":"opa-tests","imagePullSecrets":["registry-reader"]}});
        let run = json!({"id":"run-prepare-k8s","config":{"executor":{"task":"lerobot-prepare","timeoutSeconds":1800},
            "sourceSnapshot":{"id":"source","version":"v1","sourceUri":"s3://bucket/source"},
            "preparationSnapshot":{"schema":"openphysicalai.lerobot-preparation/v1","runtime":{"resourceId":"resource-k8s","resourceType":"kubernetes_cluster","configuration":runtime}},
            "preparationFingerprint":"frozen","preparationRuntime":runtime}});
        (run, resource)
    }
    #[test]
    fn preparation_k8s_manifest_is_pinned_bounded_and_non_root() {
        let (run, resource) = kubernetes_preparation();
        let e = plan(&run, &resource, &json!({"workerImage":"untrusted:latest"})).unwrap();
        assert_eq!(e["driver"], "kubernetes");
        assert_eq!(e["namespace"], "opa-tests");
        assert_eq!(
            e["image"],
            run["config"]["preparationRuntime"]["containerImage"]
        );
        let job = job_manifest(&e);
        assert_eq!(job["spec"]["activeDeadlineSeconds"], 1800);
        assert_eq!(job["spec"]["backoffLimit"], 0);
        let pod = &job["spec"]["template"]["spec"];
        let container = &pod["containers"][0];
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(pod["securityContext"]["runAsNonRoot"], true);
        assert_eq!(pod["securityContext"]["runAsUser"], 65532);
        assert_eq!(pod["securityContext"]["runAsGroup"], 65532);
        assert_eq!(pod["securityContext"]["fsGroup"], 65532);
        assert_eq!(
            pod["securityContext"]["seccompProfile"]["type"],
            "RuntimeDefault"
        );
        assert_eq!(container["securityContext"]["readOnlyRootFilesystem"], true);
        assert_eq!(
            container["securityContext"]["allowPrivilegeEscalation"],
            false
        );
        assert_eq!(
            container["securityContext"]["capabilities"]["drop"],
            json!(["ALL"])
        );
        assert_eq!(pod["imagePullSecrets"], json!([{"name":"registry-reader"}]));
        assert_eq!(
            pod["volumes"],
            json!([{"name":"scratch","emptyDir":{"sizeLimit":"8Gi"}}])
        );
        assert_eq!(
            container["volumeMounts"],
            json!([{"name":"scratch","mountPath":"/tmp"}])
        );
        assert_eq!(container["workingDir"], "/tmp");
        assert_eq!(container["command"][0], "/usr/local/bin/python3");
        assert_eq!(container["command"][3], worker_source());
        assert!(container["command"][3].as_str().unwrap().len() <= 120 * 1024);
        assert_eq!(container["resources"]["requests"]["cpu"], "2");
        assert_eq!(container["resources"]["limits"]["cpu"], "2");
        assert_eq!(container["resources"]["requests"]["memory"], "8Gi");
        assert_eq!(container["resources"]["limits"]["memory"], "8Gi");
        assert_eq!(container["resources"]["limits"]["ephemeral-storage"], "8Gi");
        assert!(container["resources"]["limits"]["nvidia.com/gpu"].is_null());
        let env = container["env"].as_array().unwrap();
        for (name, value) in [
            ("HF_HUB_OFFLINE", "1"),
            ("HF_DATASETS_OFFLINE", "1"),
            ("HF_HOME", "/tmp/.cache/huggingface"),
            ("PYTHONDONTWRITEBYTECODE", "1"),
        ] {
            assert!(env.contains(&json!({"name":name,"value":value})));
        }
        assert!(verify_owner(&e, &job).is_ok());
        let mut owned = e.clone();
        owned["externalUid"] = json!("original-uid");
        let mut replacement = job.clone();
        replacement["metadata"]["uid"] = json!("replacement-uid");
        assert!(verify_owner(&owned, &replacement).is_err());
    }
    #[test]
    fn preparation_k8s_runtime_is_frozen_and_cannot_inject_configuration() {
        let (run, resource) = kubernetes_preparation();
        let original = plan(&run, &resource, &json!({})).unwrap();
        for (field, invalid) in [
            (
                "containerImage",
                json!("registry.example/opa/lerobot:latest"),
            ),
            (
                "containerImage",
                json!(format!(
                    "registry.example/opa/lerobot@sha256:{}",
                    "a".repeat(63)
                )),
            ),
            ("cpu", json!(9)),
            ("memoryGiB", json!(33)),
            ("cpu", json!(0.5)),
            ("pythonExecutable", json!("/usr/bin/python --unsafe")),
            ("command", json!("sh -c evil")),
        ] {
            let mut altered = run.clone();
            altered["config"]["preparationRuntime"][field] = invalid;
            altered["config"]["preparationSnapshot"]["runtime"]["configuration"] =
                altered["config"]["preparationRuntime"].clone();
            assert!(plan(&altered, &resource, &json!({})).is_err(), "{field}");
        }
        let mut altered = run.clone();
        altered["config"]["preparationRuntime"]["cpu"] = json!(4);
        assert!(plan(&altered, &resource, &json!({})).is_err());
        altered["config"]["preparationSnapshot"]["runtime"]["configuration"] =
            altered["config"]["preparationRuntime"].clone();
        let updated = plan(&altered, &resource, &json!({})).unwrap();
        assert_ne!(updated["planHash"], original["planHash"]);
        altered["config"]["preparationSnapshot"]["runtime"]["resourceId"] =
            json!("another-cluster");
        assert!(plan(&altered, &resource, &json!({})).is_err());
    }
    #[test]
    fn preparation_k8s_log_tail_and_payload_are_bounded() {
        let (run, resource) = kubernetes_preparation();
        let mut execution = plan(&run, &resource, &json!({})).unwrap();
        assert!(kubernetes_log_arguments(&execution).contains(&"--limit-bytes=131072".to_owned()));
        assert!(
            kubernetes_log_arguments(&json!({"task":"runtime-check","externalId":"opa-run-check"}))
                .contains(&"--limit-bytes=32768".to_owned())
        );
        let report = json!({"schema":"openphysicalai.execution-result/v1","runId":execution["spec"]["runId"],"task":"lerobot-prepare","datasetId":"source","datasetVersion":"v1","operatorVersion":"1","bundleDigest":bundle_digest(),"boundedEvidence":"x".repeat(100_000)});
        let line = format!("OPA_RESULT={report}\n");
        let logs = format!("{}\n{line}", "p".repeat(160_000));
        assert!(verified_result(&execution, &logs[logs.len() - 131072..]).is_some());
        execution["spec"]["testLargeGrant"] = json!("x".repeat(120 * 1024));
        assert!(validate_kubernetes_payload(&execution).is_err());
        execution["driver"] = json!("ssh");
        assert!(validate_kubernetes_payload(&execution).is_ok());
    }
    #[test]
    fn isaac_k8s_manifest_retains_security_and_explicit_license() {
        let mut e = json!({"task":"isaac-humanoid-capture","externalId":"opa-run-test","deadlineSeconds":600,"pythonExecutable":"/isaac-sim/python.sh","spec":{"runId":"run-test","simulationRuntime":{"engineId":"isaac-sim","acceptIsaacLicense":true}},"kubernetesResources":{"limits":{"cpu":"6","memory":"32Gi","nvidia.com/gpu":"1"}}});
        let job = job_manifest(&e);
        let pod = &job["spec"]["template"]["spec"];
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(pod["securityContext"]["runAsUser"], 1234);
        assert_eq!(pod["securityContext"]["runAsNonRoot"], true);
        assert_eq!(
            pod["containers"][0]["securityContext"]["readOnlyRootFilesystem"],
            true
        );
        assert_eq!(
            pod["containers"][0]["securityContext"]["allowPrivilegeEscalation"],
            false
        );
        assert_eq!(pod["containers"][0]["resources"], e["kubernetesResources"]);
        for path in [
            "/isaac-sim/kit/cache",
            "/isaac-sim/kit/logs",
            "/isaac-sim/kit/data",
        ] {
            assert!(
                pod["containers"][0]["volumeMounts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["mountPath"] == path)
            );
        }
        let env = pod["containers"][0]["env"].as_array().unwrap();
        assert!(env.contains(&json!({"name":"ACCEPT_EULA","value":"Y"})));
        assert!(env.contains(&json!({"name":"PRIVACY_CONSENT","value":"N"})));
        e["spec"]["simulationRuntime"]["acceptIsaacLicense"] = json!(false);
        let job = job_manifest(&e);
        assert!(
            job["spec"]["template"]["spec"]["containers"][0]["env"]
                .as_array()
                .unwrap()
                .contains(&json!({"name":"ACCEPT_EULA","value":"N"}))
        );
    }
    #[test]
    fn rejects_arbitrary_code_and_unbounded_delays() {
        assert!(validate_config(&json!({"task":"runtime-check","command":"evil"})).is_err());
        assert!(validate_config(&json!({"task":"runtime-check","delaySeconds":31})).is_err());
        assert!(validate_config(&json!({"task":"hawor"})).is_err());
    }
    #[test]
    fn frozen_bundle_and_unique_reports_are_required() {
        let mut e = plan(
            &json!({"id":"run-test","config":{"executor":{"task":"runtime-check","timeoutSeconds":15},"sourceSnapshot":{"id":"ds-test","version":"v1"}}}),
            &json!({"resourceType":"kubernetes_cluster","connection":{"namespace":"test"}}),
            &json!({"workerImage":"python:3.11-slim"}),
        ).unwrap();
        assert!(verify_dispatch(&e).is_ok());
        assert_eq!(job_manifest(&e)["spec"]["activeDeadlineSeconds"], 15);
        assert_eq!(e["spec"]["timeoutSeconds"], 15);
        let result = json!({"schema":"openphysicalai.execution-result/v1","runId":"run-test","task":"runtime-check","datasetId":"ds-test","datasetVersion":"v1","operatorVersion":"1","bundleDigest":bundle_digest()});
        let logs = format!("OPA_RESULT={result}");
        assert!(verified_result(&e, &logs).is_some());
        assert!(verified_result(&e, &format!("{logs}\n{logs}")).is_none());
        e["spec"]["bundleDigest"] = json!("old-deployment");
        assert!(verify_dispatch(&e).is_err());
        assert!(verified_result(&e, &logs).is_none());
    }
    #[test]
    fn only_terminal_conditions_are_success() {
        assert_eq!(job_status(&json!({"status":{"succeeded":1}})), "submitted");
        assert_eq!(
            job_status(&json!({"status":{"conditions":[{"type":"Complete","status":"True"}]}})),
            "completed"
        );
    }
    #[test]
    fn pending_pod_is_not_running_and_foreign_pods_are_excluded() {
        let job = json!({"metadata":{"uid":"owned"},"status":{"active":1}});
        let pods = json!({"items":[{"metadata":{"name":"pending","ownerReferences":[{"kind":"Job","uid":"owned"}]},"status":{"phase":"Pending","containerStatuses":[{"name":"worker","state":{"waiting":{"reason":"ImagePullBackOff"}}}]}},{"metadata":{"ownerReferences":[{"kind":"Job","uid":"foreign"}]},"status":{"phase":"Running"}}]});
        let diagnostic = pod_diagnostics(&job, &pods);
        assert_eq!(diagnostic.len(), 1);
        assert_eq!(
            diagnostic[0]["containers"][0]["state"]["waiting"]["reason"],
            "ImagePullBackOff"
        );
        assert_eq!(observed_job_status(&job, &diagnostic), "submitted");
        assert_eq!(observed_job_status(&job, &[]), "submitted");
        assert_eq!(
            observed_job_status(&job, &[json!({"containers":[{"state":{"running":{}}}]})]),
            "running"
        );
    }
    #[test]
    fn safe_manifest_and_ownership_checks() {
        let e = plan(
            &json!({"id":"run-test","config":{"executor":{"task":"runtime-check"},"sourceSnapshot":{"id":"ds-test"}}}),
            &json!({"resourceType":"kubernetes_cluster","connection":{"namespace":"test"}}),
            &json!({"workerImage":"python:3.11-slim"}),
        ).unwrap();
        let mut job = job_manifest(&e);
        assert_eq!(job["spec"]["backoffLimit"], 0);
        assert_eq!(
            job["spec"]["template"]["spec"]["automountServiceAccountToken"],
            false
        );
        assert!(verify_owner(&e, &job).is_ok());
        let mut private = e.clone();
        private["resourceSnapshot"]["connection"]["imagePullSecrets"] = json!(["registry-pull"]);
        assert_eq!(
            job_manifest(&private)["spec"]["template"]["spec"]["imagePullSecrets"],
            json!([{"name":"registry-pull"}])
        );
        job["metadata"]["labels"]["openphysicalai-run"] = json!("other");
        assert!(verify_owner(&e, &job).is_err());
        assert!(verified_result(&e, "OPA_RESULT={}").is_none());
    }
}
