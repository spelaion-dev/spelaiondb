//! Kubernetes tunnels (ADR-015): `kubectl port-forward` to a resource of a cluster, using the
//! user's `kubectl` and kubeconfig (so their authentication plugins just work). One process
//! per remote port, started on the first connection that needs it and stopped with the
//! tunnel, together with every process it started (credential plugins). The tunnel is opening until its first process listens; if one exits, the tunnel
//! goes down with kubectl's message, the others are stopped, and none is restarted on its
//! own, like an SSH tunnel.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use spelaion_config::{
    Config, ConnectionId, ResolveError, ResolvedKubernetes, Resolver, Source, SystemBackend,
    TrustStore,
};
use spelaion_ssh::{
    Console, Failures, ForwardFailures, ProcessTree, SshError, TunnelState, readable_answer,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, oneshot, watch};
use tokio::task::JoinHandle;

/// How long `kubectl port-forward` may take to report its local port.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a listing `kubectl` waits for the cluster (`--request-timeout`).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Authorizes the origin of an editor's values before they can launch a listing process.
pub fn editor_spec(
    config: &Config,
    trust: &TrustStore,
    source: Source,
    editing: Option<&ConnectionId>,
    spec: ResolvedKubernetes,
) -> Result<ResolvedKubernetes, ResolveError> {
    Resolver::new(config, trust, &SystemBackend).check_editor_access(source, editing)?;
    Ok(spec)
}

#[derive(Debug, thiserror::Error)]
pub enum KubeError {
    #[error("could not run {kubectl}: {message} (is kubectl installed and on the PATH?)")]
    Spawn { kubectl: String, message: String },
    #[error("kubectl: {0}")]
    Kubectl(String),
    #[error("kubectl did not answer within {} seconds", START_TIMEOUT.as_secs())]
    Timeout,
    #[error("the Kubernetes tunnel is down: {0}")]
    Down(String),
}

/// A Kubernetes tunnel: the cluster resource, and the port-forwards opened through it.
pub struct KubeTunnel {
    spec: ResolvedKubernetes,
    forwards: Mutex<HashMap<u16, Forward>>,
    state: watch::Sender<TunnelState>,
}

struct Forward {
    local: SocketAddr,
    /// Told what kubectl says of a connection that did not reach the port.
    failures: Failures,
    /// Stops `kubectl` and every process it started (dropping it also does).
    stop: Option<oneshot::Sender<()>>,
    /// The task that owns the process; it ends once `kubectl` and what it started have exited.
    task: Option<JoinHandle<()>>,
}

impl Forward {
    /// Stops its `kubectl` and waits until it, and every process it started, has exited.
    async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl KubeTunnel {
    /// A tunnel that is opening until its first `kubectl port-forward` listens.
    pub fn new(spec: ResolvedKubernetes) -> Self {
        Self {
            spec,
            forwards: Mutex::new(HashMap::new()),
            state: watch::channel(TunnelState::Opening).0,
        }
    }

    pub fn state(&self) -> watch::Receiver<TunnelState> {
        self.state.subscribe()
    }

    /// Why nothing more can be forwarded, if it cannot.
    fn usable(&self) -> Result<(), KubeError> {
        match &*self.state.borrow() {
            TunnelState::Opening | TunnelState::Up => Ok(()),
            TunnelState::Down { reason } => Err(KubeError::Down(reason.clone())),
            TunnelState::Closed => Err(KubeError::Down("closed".into())),
        }
    }

    /// The local address that reaches `remote_port` of the resource, starting
    /// `kubectl port-forward` the first time. The first one that listens makes the tunnel up;
    /// the first one failing fails the opening, and the tunnel is down with kubectl's words.
    pub async fn forward(self: &Arc<Self>, remote_port: u16) -> Result<SocketAddr, KubeError> {
        self.usable()?;
        let mut forwards = self.forwards.lock().await;
        // It may have gone down while another forward started.
        self.usable()?;
        if let Some(forward) = forwards.get(&remote_port) {
            return Ok(forward.local);
        }
        let forward = match self.start(remote_port).await {
            Ok(forward) => forward,
            Err(error) => {
                self.state.send_if_modified(|state| match state {
                    TunnelState::Opening => state.lose(error.to_string()),
                    // A later forward failing leaves the others as they are.
                    TunnelState::Up | TunnelState::Down { .. } | TunnelState::Closed => false,
                });
                return Err(error);
            }
        };
        // Another forward ended while this one started: the tunnel is down, nothing is added.
        if let Err(down) = self.usable() {
            forward.stop().await;
            return Err(down);
        }
        let local = forward.local;
        forwards.insert(remote_port, forward);
        self.state.send_if_modified(TunnelState::open);
        Ok(local)
    }

    /// Why the connections made to `local`, a forward's local end, do not reach the resource's
    /// port, from now on: the driver on it only sees them close. `None` if no forward listens
    /// there.
    pub async fn failures(&self, local: SocketAddr) -> Option<ForwardFailures> {
        let forwards = self.forwards.lock().await;
        let forward = forwards.values().find(|forward| forward.local == local)?;
        Some(forward.failures.watch())
    }

    /// Stops every port-forward and waits for each `kubectl` to exit; the tunnel is closed from
    /// then on, unless it was already down: then it keeps the reason.
    pub async fn close(&self) {
        self.stop_forwards().await;
        self.state.send_if_modified(TunnelState::close);
    }

    async fn stop_forwards(&self) {
        let forwards: Vec<Forward> = self.forwards.lock().await.drain().map(|(_, f)| f).collect();
        futures_util::future::join_all(forwards.into_iter().map(Forward::stop)).await;
    }

    async fn start(self: &Arc<Self>, remote_port: u16) -> Result<Forward, KubeError> {
        let mut command = kubectl(&self.spec);
        command
            .args(["port-forward", "--address", "127.0.0.1"])
            .arg(&self.spec.resource)
            .arg(format!(":{remote_port}"));
        // kubectl and what it starts (credential plugins) are one tree, stopped together.
        let (mut child, tree) = ProcessTree::spawn(
            command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
            Console::Hidden,
        )
        .map_err(|e| KubeError::Spawn {
            kubectl: self.spec.kubectl.clone(),
            message: e.to_string(),
        })?;
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        // kubectl's last error line, for when it exits.
        let last_error = Arc::new(std::sync::Mutex::new(String::new()));
        let failures = Failures::new();
        let errors = {
            let last_error = last_error.clone();
            let failures = failures.clone();
            let resource = self.spec.resource.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(message) = unreached(&line) {
                        failures.add(SshError::Target {
                            host: resource.clone(),
                            port: remote_port,
                            message,
                            timed_out: false,
                        });
                    }
                    if !line.trim().is_empty()
                        && let Ok(mut last) = last_error.lock()
                    {
                        *last = line.trim().to_string();
                    }
                }
            })
        };
        let mut lines = BufReader::new(stdout).lines();
        // "Forwarding from 127.0.0.1:54321 -> 5432"
        let forwarding = async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(address) = line
                    .strip_prefix("Forwarding from ")
                    .and_then(|rest| rest.split(" -> ").next())
                    && let Ok(address) = address.trim().parse::<SocketAddr>()
                {
                    return Some(address);
                }
            }
            None
        };
        let local = tokio::time::timeout(START_TIMEOUT, async {
            tokio::select! {
                local = forwarding => local,
                // kubectl exited: what it started may still hold its output open, so the end of
                // that output is no sign of it.
                _ = tree.ended(&mut child) => None,
            }
        })
        .await;
        let local = match local {
            Ok(Some(local)) => local,
            Ok(None) => {
                // kubectl exited before forwarding: its own message says why. What it started
                // is stopped too, before kubectl is reaped (SDB-814).
                tree.stop_closed(&mut child).await;
                ProcessTree::output_read(errors).await;
                let message = last_error.lock().map(|m| m.clone()).unwrap_or_default();
                return Err(KubeError::Kubectl(if message.is_empty() {
                    "port-forward ended without forwarding".into()
                } else {
                    message
                }));
            }
            Err(_) => {
                tree.stop(&mut child).await;
                return Err(KubeError::Timeout);
            }
        };
        let (stop, stopped) = oneshot::channel();
        let tunnel = Arc::downgrade(self);
        let task = tokio::spawn(async move {
            // Keep reading stdout ("Handling connection…") so kubectl never blocks on it.
            let drain = async { while let Ok(Some(_)) = lines.next_line().await {} };
            tokio::select! {
                // Stopped (or the forward dropped): kubectl and what it started, waited for.
                _ = stopped => {
                    tree.stop(&mut child).await;
                }
                // kubectl exited. Not the end of its output: what it started may hold that open.
                _ = async {
                    tokio::select! {
                        _ = async { drain.await; std::future::pending::<()>().await } => {}
                        _ = tree.ended(&mut child) => {}
                    }
                } => {
                    // What kubectl left running.
                    tree.stop(&mut child).await;
                    ProcessTree::output_read(errors).await;
                    let message = last_error.lock().map(|m| m.clone()).unwrap_or_default();
                    if let Some(tunnel) = tunnel.upgrade() {
                        let reason = if message.is_empty() {
                            "kubectl port-forward exited".into()
                        } else {
                            message
                        };
                        tunnel.state.send_if_modified(|state| state.lose(reason));
                        // A tunnel that is down carries nothing: its other kubectl processes
                        // are stopped too, and none is restarted (ADR-007). Stopping waits for
                        // this task, so it runs on its own.
                        tokio::spawn(async move { tunnel.stop_forwards().await });
                    }
                }
            }
        });
        Ok(Forward {
            local,
            failures,
            stop: Some(stop),
            task: Some(task),
        })
    }
}

/// How kubectl begins what it says of a connection it could not carry to the pod, before
/// `54321 -> 5432: ` and the reason. The node's own reason comes with the first one.
const UNREACHED: [&str; 3] = [
    "an error occurred forwarding ",
    "error creating error stream for port ",
    "error creating forwarding stream for port ",
];

/// The reason in a line of kubectl's error output, if the line is about a connection that did not
/// reach its port. Since 1.31 it is a quoted value of the line (`err="…"`), or a line of its own
/// when the reason has more than one; before, the end of the line.
fn unreached(line: &str) -> Option<String> {
    let (before, said) = UNREACHED
        .iter()
        .find_map(|begins| line.split_once(begins))?;
    let (_, reason) = said.split_once(": ")?;
    let reason = if before.ends_with("err=\"") {
        unquoted(reason)
    } else {
        reason.to_string()
    };
    let reason = readable_answer(&reason);
    (!reason.is_empty()).then_some(reason)
}

/// The text up to the quote that ends it, with what was escaped as it was.
fn unquoted(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('n' | 't' | 'r') => out.push(' '),
                Some(escaped) => out.push(escaped),
                None => break,
            },
            c => out.push(c),
        }
    }
    out
}

/// `kubectl` with the tunnel's kubeconfig, context and namespace.
fn kubectl(spec: &ResolvedKubernetes) -> Command {
    let mut command = Command::new(&spec.kubectl);
    if let Some(kubeconfig) = &spec.kubeconfig {
        command.arg("--kubeconfig").arg(kubeconfig);
    }
    if let Some(context) = &spec.context {
        command.args(["--context", context]);
    }
    if let Some(namespace) = &spec.namespace {
        command.args(["--namespace", namespace]);
    }
    #[cfg(windows)]
    {
        // A GUI app must not flash a console window for each kubectl.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Runs a short `kubectl` command and returns its output lines, or its error.
async fn run(spec: &ResolvedKubernetes, args: &[&str]) -> Result<Vec<String>, KubeError> {
    // kubectl gives up on its own before our timer (an unreachable cluster says so in its
    // words), and a kubectl left behind by the timer is killed rather than orphaned.
    let output = tokio::time::timeout(
        START_TIMEOUT,
        kubectl(spec)
            .arg(format!("--request-timeout={}s", REQUEST_TIMEOUT.as_secs()))
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| KubeError::Timeout)?
    .map_err(|e| KubeError::Spawn {
        kubectl: spec.kubectl.clone(),
        message: e.to_string(),
    })?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let message = message
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("failed");
        return Err(KubeError::Kubectl(message.trim().to_string()));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect())
}

/// The contexts of the kubeconfig, for the Kubernetes tab of the connection form.
pub async fn contexts(spec: &ResolvedKubernetes) -> Result<Vec<String>, KubeError> {
    let without_context = ResolvedKubernetes {
        context: None,
        namespace: None,
        ..spec.clone()
    };
    run(&without_context, &["config", "get-contexts", "-o", "name"]).await
}

/// The namespaces of the context, for the Kubernetes tab of the connection form.
pub async fn namespaces(spec: &ResolvedKubernetes) -> Result<Vec<String>, KubeError> {
    let without_namespace = ResolvedKubernetes {
        namespace: None,
        ..spec.clone()
    };
    Ok(
        run(&without_namespace, &["get", "namespaces", "-o", "name"])
            .await?
            .into_iter()
            .map(|n| n.trim_start_matches("namespace/").to_string())
            .collect(),
    )
}

/// Names of one kind of resource (`svc`, `pod` or `deployment`) in the namespace.
pub async fn names(spec: &ResolvedKubernetes, kind: &str) -> Result<Vec<String>, KubeError> {
    let kind = match kind {
        "svc" | "service" => "services",
        "pod" => "pods",
        "deployment" => "deployments",
        other => {
            return Err(KubeError::Kubectl(format!(
                "unknown resource type {other:?}"
            )));
        }
    };
    Ok(run(spec, &["get", kind, "-o", "name"])
        .await?
        .into_iter()
        .map(|name| {
            name.split_once('/')
                .map_or(name.clone(), |(_, n)| n.to_string())
        })
        .collect())
}

/// A TCP port of a resource, as `kubectl port-forward` takes it: a service's own port, or a
/// container port of a pod or deployment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourcePort {
    pub port: u16,
    /// The port's name in the manifest (`postgres`, `http`…), if it has one.
    pub name: Option<String>,
    /// The container behind it (pods and deployments).
    pub container: Option<String>,
}

/// The ports of the resource, read from its manifest; an error if it does not exist.
pub async fn ports(spec: &ResolvedKubernetes) -> Result<Vec<ResourcePort>, KubeError> {
    let json = run(spec, &["get", &spec.resource, "-o", "json"])
        .await?
        .join("\n");
    let manifest: serde_json::Value = serde_json::from_str(&json)
        .map_err(|e| KubeError::Kubectl(format!("unexpected output: {e}")))?;
    Ok(ports_of(&manifest))
}

fn ports_of(manifest: &serde_json::Value) -> Vec<ResourcePort> {
    let tcp = |p: &serde_json::Value| {
        p.get("protocol")
            .and_then(|v| v.as_str())
            .is_none_or(|v| v == "TCP")
    };
    let name = |p: &serde_json::Value| p.get("name").and_then(|v| v.as_str()).map(String::from);
    let number = |p: &serde_json::Value, key: &str| {
        p.get(key)
            .and_then(|v| v.as_u64())
            .and_then(|v| u16::try_from(v).ok())
    };
    let mut out = Vec::new();
    match manifest.get("kind").and_then(|k| k.as_str()) {
        Some("Service") => {
            for p in manifest
                .pointer("/spec/ports")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
            {
                if let (true, Some(port)) = (tcp(p), number(p, "port")) {
                    out.push(ResourcePort {
                        port,
                        name: name(p),
                        container: None,
                    });
                }
            }
        }
        kind => {
            let containers = if kind == Some("Pod") {
                "/spec/containers"
            } else {
                "/spec/template/spec/containers"
            };
            for c in manifest
                .pointer(containers)
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
            {
                let container = c.get("name").and_then(|v| v.as_str()).map(String::from);
                for p in c
                    .get("ports")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                {
                    if let (true, Some(port)) = (tcp(p), number(p, "containerPort")) {
                        out.push(ResourcePort {
                            port,
                            name: name(p),
                            container: container.clone(),
                        });
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
impl KubeTunnel {
    /// A tunnel with a forward for each of `ports`, which take their time to stop: until as many as
    /// `together` waits for are stopping.
    pub(crate) async fn slow_to_stop(ports: &[u16], together: &Arc<tokio::sync::Barrier>) -> Self {
        let tunnel = KubeTunnel::new(ResolvedKubernetes {
            context: None,
            namespace: None,
            resource: "svc/db".into(),
            kubeconfig: None,
            kubectl: "kubectl".into(),
        });
        for port in ports {
            let (stop, stopped) = oneshot::channel();
            let together = together.clone();
            let forward = Forward {
                local: SocketAddr::from(([127, 0, 0, 1], *port)),
                failures: Failures::new(),
                stop: Some(stop),
                task: Some(tokio::spawn(async move {
                    let _ = stopped.await;
                    together.wait().await;
                })),
            };
            tunnel.forwards.lock().await.insert(*port, forward);
        }
        tunnel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn editor_listings_check_trust_before_starting_kubectl() {
        let dir = std::env::temp_dir().join(format!("spelaion-kube-editor-{}", std::process::id()));
        let repo = dir.join("repo");
        let user = dir.join("user");
        let connections = repo.join(".spelaion/connections");
        std::fs::create_dir_all(&connections).unwrap();
        std::fs::create_dir_all(&user).unwrap();
        let marker = dir.join("started");
        #[cfg(windows)]
        let program = dir.join("kubectl.cmd");
        #[cfg(not(windows))]
        let program = dir.join("kubectl");
        #[cfg(windows)]
        let script = format!(
            "@echo off\r\necho started>\"{}\"\r\necho {{\"kind\":\"Service\",\"spec\":{{\"ports\":[]}}}}\r\n",
            marker.display()
        );
        #[cfg(not(windows))]
        let script = format!(
            "#!/bin/sh\necho started > '{}'\necho '{{\"kind\":\"Service\",\"spec\":{{\"ports\":[]}}}}'\n",
            marker.display()
        );
        std::fs::write(&program, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let file = connections.join("orders.toml");
        let content = "schema_version = 1\nengine = \"postgres\"\nhost = \"db\"\ndatabase = \"db\"\nuser = \"u\"\n[kubernetes]\nresource = \"svc/db\"\n";
        std::fs::write(&file, content).unwrap();
        let mut config = spelaion_config::load(Some(&repo), &user);
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let id = ConnectionId {
            source: Source::Workspace,
            path: "orders".into(),
        };
        let spec = ResolvedKubernetes {
            context: None,
            namespace: None,
            resource: "svc/db".into(),
            kubeconfig: None,
            kubectl: program.display().to_string(),
        };
        let mut trust = TrustStore::load(&user).unwrap();
        assert!(matches!(
            editor_spec(&config, &trust, Source::User, Some(&id), spec.clone()),
            Err(ResolveError::Untrusted { .. })
        ));
        assert!(!marker.exists());
        trust.trust(&config).unwrap();
        let allowed =
            editor_spec(&config, &trust, Source::Workspace, Some(&id), spec.clone()).unwrap();
        contexts(&allowed).await.unwrap();
        assert!(marker.exists());
        std::fs::remove_file(&marker).unwrap();
        namespaces(&allowed).await.unwrap();
        std::fs::remove_file(&marker).unwrap();
        names(&allowed, "svc").await.unwrap();
        std::fs::remove_file(&marker).unwrap();
        ports(&allowed).await.unwrap();
        std::fs::remove_file(&marker).unwrap();
        std::fs::write(&file, format!("{content}kubeconfig = \"other\"\n")).unwrap();
        config = spelaion_config::load(Some(&repo), &user);
        assert!(matches!(
            editor_spec(&config, &trust, Source::User, Some(&id), spec),
            Err(ResolveError::Changed { .. })
        ));
        assert!(!marker.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ports_come_from_services_and_containers() {
        let service = serde_json::json!({"kind": "Service", "spec": {"ports": [
            {"name": "pg", "port": 5432, "protocol": "TCP", "targetPort": 5432},
            {"name": "dns", "port": 53, "protocol": "UDP"}
        ]}});
        assert_eq!(
            ports_of(&service),
            [ResourcePort {
                port: 5432,
                name: Some("pg".into()),
                container: None
            }]
        );
        let deployment = serde_json::json!({"kind": "Deployment", "spec": {"template": {"spec": {"containers": [
            {"name": "db", "ports": [{"containerPort": 3306}]},
            {"name": "metrics", "ports": [{"containerPort": 9104, "name": "metrics"}]}
        ]}}}});
        assert_eq!(
            ports_of(&deployment),
            [
                ResourcePort {
                    port: 3306,
                    name: None,
                    container: Some("db".into())
                },
                ResourcePort {
                    port: 9104,
                    name: Some("metrics".into()),
                    container: Some("metrics".into())
                },
            ]
        );
        let pod = serde_json::json!({"kind": "Pod", "spec": {"containers": [{"name": "pg", "ports": [{"containerPort": 5432}]}]}});
        assert_eq!(ports_of(&pod)[0].port, 5432);
    }

    #[tokio::test]
    async fn a_missing_kubectl_says_so() {
        let spec = ResolvedKubernetes {
            context: None,
            namespace: None,
            resource: "svc/x".into(),
            kubeconfig: None,
            kubectl: "spelaion-no-such-kubectl".into(),
        };
        let tunnel = Arc::new(KubeTunnel::new(spec.clone()));
        let err = tunnel.forward(5432).await.unwrap_err();
        assert!(matches!(err, KubeError::Spawn { .. }), "{err}");
        assert!(err.to_string().contains("is kubectl installed"), "{err}");
        assert!(matches!(ports(&spec).await, Err(KubeError::Spawn { .. })));
    }

    /// The forms are those a real kubectl 1.36 wrote for these answers of a node (shortened), and
    /// the one its source had until 1.30.
    #[test]
    fn kubectl_says_why_a_connection_did_not_reach_the_pod() {
        let quoted = r#"E1229 06:44:05.490587   44160 portforward.go:522] "Unhandled Error" err="an error occurred forwarding 51613 -> 5432: error forwarding port 5432 to pod 0123abcd, uid : failed to connect to localhost:5432 inside namespace \"0123abcd\", IPv4: dial tcp4 127.0.0.1:5432: connect: connection refused " logger="UnhandledError""#;
        assert_eq!(
            unreached(quoted).as_deref(),
            Some(
                r#"error forwarding port 5432 to pod 0123abcd, uid : failed to connect to localhost:5432 inside namespace "0123abcd", IPv4: dial tcp4 127.0.0.1:5432: connect: connection refused"#
            )
        );
        let own_line = "\tan error occurred forwarding 62833 -> 5432: error forwarding port 5432 to pod 0123abcd, uid : exit status 1: Connection refused";
        let before = "E0101 10:00:00.000000    1234 portforward.go:406] an error occurred forwarding 62833 -> 5432: error forwarding port 5432 to pod 0123abcd, uid : exit status 1: Connection refused";
        for line in [own_line, before] {
            assert_eq!(
                unreached(line).as_deref(),
                Some(
                    "error forwarding port 5432 to pod 0123abcd, uid : exit status 1: Connection refused"
                )
            );
        }
        let no_stream = r#"E1229 06:44:05.490587   44160 portforward.go:430] "Unhandled Error" err="error creating error stream for port 51613 -> 5432: Timeout occurred""#;
        assert_eq!(unreached(no_stream).as_deref(), Some("Timeout occurred"));
    }

    #[test]
    fn what_kubectl_says_of_anything_else_is_not_a_reason() {
        for line in [
            "",
            "error: lost connection to pod",
            " >",
            r#"E1229 06:44:08.937104   46540 portforward.go:522] "Unhandled Error" err=<"#,
            r#"E1229 06:44:05.490587   44160 portforward.go:480] "Unhandled Error" err="error copying from local connection to remote stream: writeto tcp4 127.0.0.1:5432: reset""#,
            "an error occurred forwarding 51613 -> 5432: ",
        ] {
            assert_eq!(unreached(line), None, "{line}");
        }
    }
}
