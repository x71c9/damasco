//! The coding agent: the official CLI of an assistant (Claude Code or
//! Codex), run in the agent sandbox with the account of the site's owner.
//! One assistant is in use at a time; each has its own home, so the active
//! one never reads the credentials of another.
//!
//! This module covers the accounts: whether a CLI is signed in, and the
//! sign-in itself.
//!
//! - Claude: `claude auth login` prints the address of Anthropic's sign-in
//!   page and waits for the code that page shows at the end; the panel opens
//!   the address and sends the code back. An Anthropic API key is the other
//!   way: damasco checks it with Anthropic, keeps it in a file of the agent's
//!   home and has the CLI read it through `apiKeyHelper`, so it never
//!   appears in a command line or in the environment of other processes.
//! - Codex: `codex app-server` reports the account and signs in with a
//!   device code: the panel shows the code and the address where the person
//!   enters it, and damasco waits for Codex to confirm. An OpenAI API key is
//!   checked with OpenAI and given to Codex on its input.
//!
//! The credentials stay in the assistant's home, inside the sandbox. One way
//! at a time: a key replaces the subscription's sign-in, and disconnecting
//! removes both.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::Mutex;

use crate::assistant::{Capabilities, Model, Provider, codex};
use crate::runtime::Runtimes;
use crate::sandbox::{Cli, Egress, Profile, Sandbox};

/// Everything the agent's sandbox needs.
pub struct Environment {
    pub site: PathBuf,
    /// The site's own state of the assistants, mounted over the shared home
    /// at every run: Claude's `projects` (conversations, memory,
    /// transcripts) and Codex's `sessions`. The credentials and the
    /// configuration stay in the shared home, one copy for every site.
    pub state: PathBuf,
    /// The homes of the assistants, one directory each: sessions, memory,
    /// credentials.
    pub homes: PathBuf,
    pub runtimes: Runtimes,
    pub bwrap: Option<PathBuf>,
    pub damasco: PathBuf,
    /// Directory with the sockets of the egress proxies, one per assistant.
    pub proxies: PathBuf,
    /// Socket where the chat answers the hooks of the CLI.
    pub hooks: PathBuf,
    /// Directory with the product rules of every assistant.
    pub policy: PathBuf,
    pub cgroup: Option<PathBuf>,
    /// The assistant in use, shared by the environments of every site.
    active: std::sync::Arc<std::sync::RwLock<Provider>>,
    /// In tests, a program that stands in for every CLI, run without the
    /// sandbox.
    #[cfg(test)]
    pub fake: std::sync::Mutex<Option<PathBuf>>,
}

impl Environment {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        site: PathBuf,
        state: PathBuf,
        homes: PathBuf,
        runtimes: Runtimes,
        bwrap: Option<PathBuf>,
        damasco: PathBuf,
        proxies: PathBuf,
        hooks: PathBuf,
        policy: PathBuf,
        cgroup: Option<PathBuf>,
        active: Provider,
    ) -> Self {
        Self {
            site,
            state,
            homes,
            runtimes,
            bwrap,
            damasco,
            proxies,
            hooks,
            policy,
            cgroup,
            active: std::sync::Arc::new(std::sync::RwLock::new(active)),
            #[cfg(test)]
            fake: std::sync::Mutex::new(None),
        }
    }

    /// The same environment for the site in `site`: one sign-in, one
    /// assistant in use, one home for every site.
    pub fn for_site(&self, site: PathBuf, state: PathBuf) -> Self {
        Self {
            site,
            state,
            homes: self.homes.clone(),
            runtimes: self.runtimes.clone(),
            bwrap: self.bwrap.clone(),
            damasco: self.damasco.clone(),
            proxies: self.proxies.clone(),
            hooks: self.hooks.clone(),
            policy: self.policy.clone(),
            cgroup: self.cgroup.clone(),
            active: self.active.clone(),
            #[cfg(test)]
            fake: std::sync::Mutex::new(
                self.fake.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            ),
        }
    }

    /// The egress proxy of `provider`: the agent allowlist with its hosts.
    pub fn proxy(&self, provider: Provider) -> PathBuf {
        self.proxies.join(format!("agent-{}.sock", provider.id()))
    }

    pub fn active(&self) -> Provider {
        *self.active.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_active(&self, provider: Provider) {
        *self.active.write().unwrap_or_else(|e| e.into_inner()) = provider;
    }

    /// Whether the CLI keeps transcripts in `projects`: always, except for
    /// the program that stands in for it in tests.
    pub fn keeps_transcripts(&self) -> bool {
        #[cfg(test)]
        if self
            .fake
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            return false;
        }
        true
    }

    /// Claude's conversations, memory and transcripts for this site.
    pub fn projects(&self) -> PathBuf {
        self.state.join("claude/projects")
    }

    /// The files attached to this site's chat.
    pub fn attachments(&self) -> PathBuf {
        self.state.join("attachments")
    }

    /// The folders of this site mounted over `provider`'s home, by their path
    /// in the home, created when missing.
    fn site_state(&self, provider: Provider) -> Result<Vec<(PathBuf, &'static str)>, String> {
        let folders = match provider {
            Provider::Claude => vec![(self.projects(), ".claude/projects")],
            Provider::Codex => vec![(self.state.join("codex/sessions"), ".codex/sessions")],
        };
        for (folder, _) in &folders {
            std::os::unix::fs::DirBuilderExt::mode(
                std::fs::DirBuilder::new().recursive(true),
                0o700,
            )
            .create(folder)
            .map_err(|e| format!("{}: {e}", folder.display()))?;
        }
        Ok(folders)
    }

    /// The owner's instructions for every site: next to the homes, in the
    /// data directory, so no home's mount reaches them.
    fn instructions(&self) -> PathBuf {
        crate::instructions::general(self.data_dir())
    }

    /// The data directory, around the homes: what is kept here is out of
    /// every sandbox's reach.
    fn data_dir(&self) -> &Path {
        self.homes.parent().unwrap_or(&self.homes)
    }

    /// The home of `provider`'s CLI, mounted at /home/agent when it runs.
    pub fn home(&self, provider: Provider) -> PathBuf {
        self.homes.join(provider.id())
    }

    /// Whether `provider` keeps credentials in its home. Only the presence
    /// of the files is looked at.
    pub fn saved(&self, provider: Provider) -> bool {
        let home = self.home(provider);
        match provider {
            Provider::Claude => {
                crate::confined::file(&home, ".claude/.credentials.json").is_ok()
                    || crate::confined::file(&home, KEY_FILE).is_ok()
            }
            Provider::Codex => crate::confined::file(&home, ".codex/auth.json").is_ok(),
        }
    }

    fn prepared(
        &self,
        provider: Provider,
        args: &[&str],
        terminal: bool,
    ) -> Result<crate::sandbox::Prepared, String> {
        let bwrap = self.bwrap.clone().ok_or("bwrap is not installed")?;
        if !self.runtimes.missing(Some(provider)).is_empty() {
            return Err("the assistant is still being downloaded".into());
        }
        let executable = self
            .runtimes
            .cli(provider)
            .ok_or("this assistant is not available on this installation")?;
        let home = self.home(provider);
        std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700)
            .create(&home)
            .map_err(|e| format!("{}: {e}", home.display()))?;
        let policy = crate::policy::managed(&self.policy, provider);
        let proxy = self.proxy(provider);
        let state = self.site_state(provider)?;
        let attachments = self.attachments();
        crate::attachments::prepare(&attachments)
            .map_err(|e| format!("{}: {e}", attachments.display()))?;
        let instructions = crate::instructions::combined(&self.instructions(), &self.state)?;
        let mut locked = with_instructions(
            crate::policy::locked(&self.policy, provider),
            provider,
            &instructions,
        );
        let locked_in_site = crate::policy::locked_in_site(&self.policy, provider);
        // In full the CLI keeps its own settings in the home, as in a
        // terminal; otherwise damasco mounts its copy over them.
        let full = crate::policy::full(&self.policy);
        let mount_settings = provider == Provider::Claude && !full;
        // The home and the site are the agent's: a link left where a mount
        // goes would move the mount, and the lock with it. A folder where a
        // file goes, or a file where a folder goes (left in full, where these
        // places are the CLI's, for a later run without it), would stop the
        // mount: it is set aside. The files damasco itself reads and writes
        // in the home, Claude's settings and Codex's configuration, too.
        let mounts = state
            .iter()
            .chain(&locked)
            .map(|(source, path)| (*path, source.is_dir()))
            .chain((provider == Provider::Claude).then_some((SETTINGS, false)))
            .chain((provider == Provider::Codex && full).then_some((CODEX_CONFIG, false)));
        for (path, folder) in mounts {
            crate::confined::clear_way(&home, path)
                .and_then(|()| crate::confined::set_aside(&home, path, folder))
                .map_err(|e| format!("~/{path}: {e}"))?;
        }
        for (source, path) in &locked_in_site {
            crate::confined::clear_way(&self.site, path)
                .and_then(|()| crate::confined::set_aside(&self.site, path, source.is_dir()))
                .map_err(|e| format!("/site/{path}: {e}"))?;
        }
        if self.site.join(".git").is_dir() {
            // Read-only once there: the agent must find it there.
            crate::confined::clear_way(&self.site, ".damasco")
                .and_then(|()| crate::confined::make_dir(&self.site, ".damasco", 0o777))
                .map_err(|e| format!("/site/.damasco: {e}"))?;
        }
        if mount_settings {
            // The CLI's settings apply to every site: a session reads them,
            // never changes them. damasco keeps them in its data directory,
            // where no session reaches (the home is the agent's: a session
            // could move `.claude` aside and leave settings of its own for
            // the next one), and mounts a copy of its own over the home's.
            let settings = kept_settings(self.data_dir(), &home)?;
            crate::confined::write(&self.state, SETTINGS_COPY, &settings, 0o600)
                .map_err(|e| format!("{SETTINGS_COPY}: {e}"))?;
            locked.push((self.state.join(SETTINGS_COPY), SETTINGS));
        } else if provider == Provider::Claude {
            share_settings(self.data_dir(), &home)?;
        } else if full {
            trust_codex_site(&home)?;
        }
        // In full damasco's MCP server comes with the command line, next to
        // the CLI's own servers; not to its subcommands, such as `auth`.
        let mcp_config = format!(
            "{}/{}",
            crate::policy::IN_SANDBOX,
            crate::policy::MCP_CONFIG
        );
        let mut args = args.to_vec();
        if provider == Provider::Claude
            && full
            && args.first().is_none_or(|first| first.starts_with('-'))
        {
            args.extend(["--mcp-config", &mcp_config]);
        }
        let launcher = crate::policy::chromium_launcher(self.data_dir());
        let sandbox = Sandbox {
            profile: Profile::Agent,
            bwrap,
            site: &self.site,
            agent_home: &home,
            runtimes: &self.runtimes,
            egress: Some(Egress {
                damasco: &self.damasco,
                socket: &proxy,
                hooks: Some(self.hooks.as_path()).filter(|path| path.exists()),
            }),
            cli: Some(Cli {
                provider,
                executable,
                policy: &policy,
                state,
                attachments: Some(attachments),
                locked,
                locked_in_site,
                // The browser goes with the rules that tell how to use it.
                launcher: full.then_some(launcher.as_path()),
            }),
            cgroup: self.cgroup.as_deref(),
        };
        let args: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
        let program = provider.program();
        if terminal {
            sandbox.terminal_command(program, &args)
        } else {
            sandbox.command(program, &args)
        }
        .map_err(|e| e.to_string())
    }

    /// A command of `provider`'s CLI in the sandbox, with piped input and
    /// output. The returned descriptor holds the system call filter: keep
    /// it open until the command is spawned.
    pub fn cli(
        &self,
        provider: Provider,
        args: &[&str],
    ) -> Result<(tokio::process::Command, std::os::fd::OwnedFd), String> {
        #[cfg(test)]
        if let Some(fake) = self.fake.lock().unwrap().clone() {
            let mut command = tokio::process::Command::new(fake);
            command
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let filter = std::fs::File::open("/dev/null").map_err(|e| e.to_string())?;
            return Ok((command, filter.into()));
        }
        let (command, filter) = self.prepared(provider, args, false)?.into_parts();
        let mut command = tokio::process::Command::from(command);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        Ok((command, filter))
    }

    /// A command of Claude Code in the sandbox.
    pub fn claude(
        &self,
        args: &[&str],
    ) -> Result<(tokio::process::Command, std::os::fd::OwnedFd), String> {
        self.cli(Provider::Claude, args)
    }

    /// `codex app-server` in the sandbox, connected and initialized.
    pub async fn codex_server(&self) -> Result<codex::Server, String> {
        let (command, filter) = self.cli(Provider::Codex, &["app-server"])?;
        let server = codex::Server::start(command).await;
        drop(filter);
        server
    }

    /// Prepares the CLI's settings in the agent's home for the interactive
    /// mode: the first-run screens are done, `/site` is trusted (damasco
    /// chose it) and the text style follows the panel's `theme`. Other
    /// settings stay as the CLI wrote them.
    pub fn prepare_terminal(&self, theme: &str) -> Result<(), String> {
        let home = self.home(Provider::Claude);
        let mut settings: serde_json::Value =
            crate::confined::read_to_string(&home, ".claude.json")
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .filter(serde_json::Value::is_object)
                .unwrap_or_else(|| serde_json::json!({}));
        settings["hasCompletedOnboarding"] = true.into();
        settings["theme"] = if theme == "light" { "light" } else { "dark" }.into();
        if !settings["projects"].is_object() {
            settings["projects"] = serde_json::json!({});
        }
        if !settings["projects"]["/site"].is_object() {
            settings["projects"]["/site"] = serde_json::json!({});
        }
        settings["projects"]["/site"]["hasTrustDialogAccepted"] = true.into();
        settings["projects"]["/site"]["hasCompletedProjectOnboarding"] = true.into();
        let text = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
        crate::confined::write(&home, ".claude.json", text.as_bytes(), 0o600)
            .map_err(|e| e.to_string())
    }

    /// The interactive CLI of `provider` in the sandbox, for a terminal: the
    /// caller attaches it. The descriptor holds the system call filter until
    /// the command is spawned.
    pub fn cli_terminal(
        &self,
        provider: Provider,
        args: &[&str],
    ) -> Result<(std::process::Command, std::os::fd::OwnedFd), String> {
        Ok(self.prepared(provider, args, true)?.into_parts())
    }
}

/// `locked` with the owner's instructions where `provider`'s CLI reads the
/// user's own.
fn with_instructions(
    mut locked: Vec<(PathBuf, &'static str)>,
    provider: Provider,
    instructions: &Path,
) -> Vec<(PathBuf, &'static str)> {
    let place = crate::policy::user_instructions(provider);
    for (source, path) in &mut locked {
        if *path == place {
            *source = instructions.to_path_buf();
        }
    }
    locked
}

/// Moves the home of a single assistant (before Codex) into the home of
/// Claude, once: `homes` then holds one directory per assistant.
pub fn separate_homes(homes: &Path) -> std::io::Result<()> {
    let claude = homes.join(Provider::Claude.id());
    let single = homes.join(".claude").exists() || homes.join(".claude.json").exists();
    if claude.exists() || !single {
        return Ok(());
    }
    let parent = homes.parent().unwrap_or(homes);
    let moving = parent.join(".agent-moving");
    std::fs::rename(homes, &moving)?;
    std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700)
        .create(homes)?;
    std::fs::rename(&moving, &claude)
}

/// What the panel shows about the agent's account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccountStatus {
    pub provider: Provider,
    pub signed_in: bool,
    /// How the CLI is signed in: "claude.ai" or "api_key_helper" for
    /// Claude, "chatgpt" or "apiKey" for Codex, as the CLI reports it.
    pub method: Option<String>,
    /// The last characters of the API key, to tell which key it is.
    pub key_ending: Option<String>,
    /// When the sign-in expires, as the CLI reports it.
    pub expires_at: Option<String>,
    /// The account's address and plan, when the CLI reports them.
    pub email: Option<String>,
    pub plan: Option<String>,
    /// A sign-in is waiting for its code.
    pub signing_in: bool,
    /// For a sign-in with a device code: the code to enter and where.
    pub user_code: Option<String>,
    pub verification_url: Option<String>,
    /// Why the account cannot be checked now, if so.
    pub problem: Option<String>,
    /// The CLI is being downloaded: the panel waits and asks again.
    pub downloading: bool,
}

impl AccountStatus {
    fn of(provider: Provider) -> Self {
        Self {
            provider,
            signed_in: false,
            method: None,
            key_ending: None,
            expires_at: None,
            email: None,
            plan: None,
            signing_in: false,
            user_code: None,
            verification_url: None,
            problem: None,
            downloading: false,
        }
    }
}

/// An assistant this installation offers.
#[derive(Debug, Clone, Serialize)]
pub struct Offered {
    pub provider: Provider,
    pub name: &'static str,
    /// It keeps a sign-in in its home.
    pub saved: bool,
    pub capabilities: Capabilities,
    /// The modes of its CLI the chat offers; the first is the default.
    pub modes: &'static [&'static str],
    /// Hosts it reaches on its own, without asking.
    pub hosts: &'static [&'static str],
}

/// How a sign-in starts: the address to open and, for a device code, the
/// code to enter there.
#[derive(Debug, Clone, Serialize)]
pub struct LoginStart {
    pub url: String,
    pub code: Option<String>,
    /// The assistant is signed in already: nothing to do.
    pub connected: bool,
}

/// What the CLI did with a code.
enum Answer {
    Refused,
    Ended,
}

struct Login {
    child: Child,
    stdin: ChildStdin,
    /// Lines the CLI prints after the address, to read its answer to a code.
    lines: tokio::sync::mpsc::UnboundedReceiver<String>,
    started: std::time::Instant,
}

/// A sign-in of Codex with a device code, waiting for the person.
struct DeviceLogin {
    url: String,
    code: String,
    started: std::time::Instant,
    /// The outcome once Codex reports it; the task holds the server.
    outcome: Arc<std::sync::Mutex<Option<Result<(), String>>>>,
    task: tokio::task::JoinHandle<()>,
}

pub struct Account {
    env: Arc<Environment>,
    login: Mutex<Option<Login>>,
    device: Mutex<Option<DeviceLogin>>,
    /// One request of Codex's account at a time: its credentials file is
    /// shared.
    codex: Mutex<()>,
    /// The download of a CLI in progress, or the last one that failed.
    downloads: Arc<std::sync::Mutex<Downloads>>,
    /// Why the last sign-in of Claude ended before its code, if it did.
    login_ended: std::sync::Mutex<Option<String>>,
    /// The models each CLI offers the account, once asked.
    claude_models: Mutex<Option<Vec<Model>>>,
    codex_models: Mutex<Option<Vec<Model>>>,
    data_dir: PathBuf,
}

/// Why an assistant's CLI cannot run yet.
struct Unready {
    problem: String,
    /// A download is under way: asking again tells when it is over.
    downloading: bool,
}

/// How long a failed download is reported before the next request starts
/// another: a machine without network does not download on every check.
const DOWNLOAD_RETRY: Duration = Duration::from_secs(30);

/// The downloads of the CLIs: one at a time, and the last failure.
#[derive(Default)]
struct Downloads {
    running: Option<Provider>,
    failed: Option<(Provider, String, Instant)>,
}

#[derive(Debug, PartialEq)]
enum Check {
    /// Nothing under way for it: a download starts now.
    Start,
    /// A download is under way, of it or of another CLI before it.
    Running,
    /// Its last download failed a moment ago, for this reason.
    Failed(String),
}

impl Downloads {
    /// What to do about a missing CLI of `provider`. `Start` marks the
    /// download as under way.
    fn check(&mut self, provider: Provider, now: Instant) -> Check {
        if self.running.is_some() {
            return Check::Running;
        }
        if let Some((failed, err, at)) = &self.failed
            && *failed == provider
        {
            if now.duration_since(*at) < DOWNLOAD_RETRY {
                return Check::Failed(err.clone());
            }
            self.failed = None;
        }
        self.running = Some(provider);
        Check::Start
    }

    /// The download under way ended, with `outcome`.
    fn finish(&mut self, outcome: Result<(), String>, now: Instant) {
        let Some(provider) = self.running.take() else {
            return;
        };
        self.failed = outcome.err().map(|err| (provider, err, now));
    }
}

/// How long a sign-in waits for its code.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);

impl Account {
    pub fn new(env: Arc<Environment>, data_dir: PathBuf) -> Self {
        Self {
            env,
            login: Mutex::new(None),
            device: Mutex::new(None),
            codex: Mutex::new(()),
            downloads: Arc::default(),
            login_ended: std::sync::Mutex::new(None),
            claude_models: Mutex::new(None),
            codex_models: Mutex::new(None),
            data_dir,
        }
    }

    pub fn environment(&self) -> Arc<Environment> {
        self.env.clone()
    }

    /// The assistants this installation offers.
    pub fn offered(&self) -> Vec<Offered> {
        Provider::ALL
            .into_iter()
            .filter(|p| self.env.runtimes.cli(*p).is_some())
            .map(|provider| Offered {
                provider,
                name: provider.name(),
                saved: self.env.saved(provider),
                capabilities: provider.capabilities(),
                modes: provider.modes(),
                hosts: provider.hosts(),
            })
            .collect()
    }

    pub async fn status_of(&self, provider: Provider) -> AccountStatus {
        if let Some(unready) = self.download(provider) {
            let mut status = AccountStatus::of(provider);
            status.downloading = unready.downloading;
            status.problem = Some(unready.problem);
            return status;
        }
        match provider {
            Provider::Claude => {
                let signing_in = self.login.lock().await.is_some();
                self.claude_status(signing_in).await
            }
            Provider::Codex => self.codex_status().await,
        }
    }

    /// Starts downloading `provider`'s CLI when it is missing; why it
    /// cannot run yet, if so.
    fn download(&self, provider: Provider) -> Option<Unready> {
        let runtimes = &self.env.runtimes;
        if runtimes.missing(Some(provider)).is_empty() {
            return None;
        }
        if !runtimes.downloads(provider) {
            return Some(Unready {
                problem: format!(
                    "{} is not installed: set [runtimes] in the configuration",
                    provider.name()
                ),
                downloading: false,
            });
        }
        let mut downloads = self.downloads.lock().unwrap_or_else(|e| e.into_inner());
        match downloads.check(provider, Instant::now()) {
            Check::Failed(err) => {
                return Some(Unready {
                    problem: format!("{} could not be downloaded: {err}", provider.name()),
                    downloading: false,
                });
            }
            Check::Running => {}
            Check::Start => {
                let data_dir = self.data_dir.clone();
                let node = runtimes.managed;
                let downloads = self.downloads.clone();
                tokio::task::spawn_blocking(move || {
                    let outcome =
                        crate::runtime::install(&data_dir, node, &[provider], false, &|step| {
                            eprintln!("damasco: {step}")
                        })
                        .map(drop)
                        .map_err(|err| err.to_string());
                    if let Err(err) = &outcome {
                        eprintln!("damasco: {} not installed: {err}", provider.name());
                    }
                    downloads
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .finish(outcome, Instant::now());
                });
            }
        }
        Some(Unready {
            problem: "the assistant is still being downloaded".into(),
            downloading: true,
        })
    }

    async fn forget_models(&self, provider: Provider) {
        match provider {
            Provider::Claude => *self.claude_models.lock().await = None,
            Provider::Codex => *self.codex_models.lock().await = None,
        }
    }

    /// Starts a sign-in of `provider` with its subscription.
    pub async fn start_login(&self, provider: Provider) -> Result<LoginStart, String> {
        self.forget_models(provider).await;
        if let Some(unready) = self.download(provider) {
            return Err(unready.problem);
        }
        // Still signed in from before: a new sign-in would end at once.
        if self.status_of(provider).await.signed_in {
            return Ok(LoginStart {
                url: String::new(),
                code: None,
                connected: true,
            });
        }
        match provider {
            Provider::Claude => self.claude_login().await.map(|url| LoginStart {
                url,
                code: None,
                connected: false,
            }),
            Provider::Codex => self.codex_login().await,
        }
    }

    /// Connects `provider` with an API key, once its vendor accepts it. The
    /// subscription's sign-in, if any, is removed.
    pub async fn use_key(&self, provider: Provider, key: &str) -> Result<(), String> {
        // Another account may see other models.
        self.forget_models(provider).await;
        if let Some(unready) = self.download(provider) {
            return Err(unready.problem);
        }
        match provider {
            Provider::Claude => self.claude_key(key).await,
            Provider::Codex => self.codex_key(key).await,
        }
    }

    pub async fn logout(&self, provider: Provider) -> Result<(), String> {
        match provider {
            Provider::Claude => self.claude_logout().await,
            Provider::Codex => self.codex_logout().await,
        }
    }

    /// The models `provider`'s CLI can use. Codex's depend on the account:
    /// it is asked once.
    pub async fn models(&self, provider: Provider) -> Result<Vec<Model>, String> {
        match provider {
            Provider::Claude => {
                let mut cached = self.claude_models.lock().await;
                if let Some(models) = cached.as_ref() {
                    return Ok(models.clone());
                }
                let models = self.claude_models_now().await?;
                if !models.is_empty() {
                    *cached = Some(models.clone());
                }
                Ok(models)
            }
            Provider::Codex => {
                let mut cached = self.codex_models.lock().await;
                if let Some(models) = cached.as_ref() {
                    return Ok(models.clone());
                }
                let _one = self.codex.lock().await;
                let mut server = self.env.codex_server().await?;
                let listed = server.call("model/list", json!({ "limit": 100 })).await;
                server.stop().await;
                let models = codex::models_of(&listed?);
                if !models.is_empty() {
                    *cached = Some(models.clone());
                }
                Ok(models)
            }
        }
    }

    /// Stops sign-ins that waited too long.
    pub async fn expire_login(&self) {
        let mut slot = self.login.lock().await;
        if let Some(login) = slot.as_mut() {
            let ended = login.child.try_wait().ok().flatten();
            if ended.is_some() || login.started.elapsed() > LOGIN_TIMEOUT {
                // What the CLI said last tells why it ended.
                let mut said = Vec::new();
                while let Ok(line) = login.lines.try_recv() {
                    if !line.trim().is_empty() {
                        said.push(line.trim().to_string());
                    }
                }
                let last = said.last().cloned().unwrap_or_default();
                let reason = match ended {
                    Some(status) => {
                        eprintln!(
                            "damasco: Claude's sign-in ended before its code ({status}): {}",
                            said.join(" / ")
                        );
                        format!(
                            "the sign-in of Claude ended by itself ({last}); get a new sign-in link"
                        )
                    }
                    None => {
                        eprintln!(
                            "damasco: Claude's sign-in expired after {} minutes without a code",
                            LOGIN_TIMEOUT.as_secs() / 60
                        );
                        format!(
                            "the sign-in link expired after {} minutes; get a new sign-in link",
                            LOGIN_TIMEOUT.as_secs() / 60
                        )
                    }
                };
                *self.login_ended.lock().unwrap_or_else(|e| e.into_inner()) = Some(reason);
                *slot = None;
            }
        }
        drop(slot);
        let mut device = self.device.lock().await;
        if device
            .as_ref()
            .is_some_and(|login| login.started.elapsed() > LOGIN_TIMEOUT)
            && let Some(login) = device.take()
        {
            login.task.abort();
        }
    }
}

// Claude Code.
impl Account {
    /// Asks Claude Code for its models and stops it: no message is sent.
    async fn claude_models_now(&self) -> Result<Vec<Model>, String> {
        let (mut command, filter) = self.env.claude(crate::assistant::claude::MODELS_ARGS)?;
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        drop(filter);
        let mut stdin = child.stdin.take().ok_or("no input to Claude")?;
        let stdout = child.stdout.take().ok_or("no output from Claude")?;
        let request = crate::assistant::claude::models_request();
        stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        let mut lines = BufReader::new(stdout).lines();
        let models = tokio::time::timeout(Duration::from_secs(30), async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(models) = crate::assistant::claude::models_of(&line) {
                    return Some(models);
                }
            }
            None
        })
        .await
        .ok()
        .flatten();
        let _ = child.start_kill();
        let _ = child.wait().await;
        models.ok_or_else(|| "Claude did not give its models".to_string())
    }

    async fn claude_status(&self, signing_in: bool) -> AccountStatus {
        let home = self.env.home(Provider::Claude);
        let output = match self.env.claude(&["auth", "status", "--json"]) {
            Ok((mut command, _filter)) => command.output().await.map_err(|e| e.to_string()),
            Err(problem) => Err(problem),
        };
        let parsed = output.and_then(|output| {
            serde_json::from_slice::<serde_json::Value>(&output.stdout)
                .map_err(|_| String::from_utf8_lossy(&output.stderr).trim().to_string())
        });
        let mut status = AccountStatus::of(Provider::Claude);
        status.signing_in = signing_in;
        match parsed {
            Ok(json) => {
                status.signed_in = json["loggedIn"].as_bool().unwrap_or(false);
                status.method = json["authMethod"]
                    .as_str()
                    .filter(|m| *m != "none")
                    .map(String::from);
                status.key_ending = (json["authMethod"] == "api_key_helper")
                    .then(|| key_ending(&home))
                    .flatten();
                status.expires_at = json["loginExpiresAt"].as_str().map(String::from);
                status.email = json["email"].as_str().map(String::from);
            }
            Err(problem) => status.problem = Some(problem),
        }
        status
    }

    /// Starts `claude auth login` and returns the address of the sign-in
    /// page. A sign-in already waiting is replaced.
    async fn claude_login(&self) -> Result<String, String> {
        let mut slot = self.login.lock().await;
        *slot = None;
        *self.login_ended.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let (mut command, _filter) = self.env.claude(&["auth", "login", "--claudeai"])?;
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        let stdin = child.stdin.take().ok_or("no input to the sign-in")?;
        let stdout = child.stdout.take().ok_or("no output from the sign-in")?;
        let mut lines = BufReader::new(stdout).lines();
        let url = tokio::time::timeout(Duration::from_secs(30), async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(start) = line.find("https://") {
                    return Some(line[start..].trim().to_string());
                }
            }
            None
        })
        .await
        .ok()
        .flatten()
        .ok_or("the sign-in did not provide an address")?;
        // Keep reading the output, so that the CLI never blocks on a full pipe
        // and its answer to a code can be read.
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let errors = sender.clone();
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        // The CLI reports a refused code on its error output.
        if let Some(stderr) = child.stderr.take() {
            let mut lines = BufReader::new(stderr).lines();
            tokio::spawn(async move {
                while let Ok(Some(line)) = lines.next_line().await {
                    if errors.send(line).is_err() {
                        break;
                    }
                }
            });
        }
        *slot = Some(Login {
            child,
            stdin,
            lines: receiver,
            started: std::time::Instant::now(),
        });
        Ok(url)
    }

    /// Sends the code shown by Claude's sign-in page. A code the CLI
    /// refuses leaves the sign-in open, so that another code can be sent.
    pub async fn finish_login(&self, code: &str) -> Result<(), String> {
        let mut slot = self.login.lock().await;
        let Some(mut login) = slot.take() else {
            // The reason stays until a new sign-in starts: every attempt with
            // the old link gets it, not only the first.
            let ended = self
                .login_ended
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            return Err(ended.unwrap_or_else(|| {
                "no sign-in is waiting for a code; get a new sign-in link".into()
            }));
        };
        let code = code.trim();
        if code.is_empty() || code.len() > 512 || code.contains(char::is_whitespace) {
            *slot = Some(login);
            return Err("the code is not valid".into());
        }
        login
            .stdin
            .write_all(format!("{code}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        // After a valid code the CLI saves the credentials but may not exit
        // at once: the account's status is checked every few seconds too.
        let mut tick = tokio::time::interval(Duration::from_secs(3));
        tick.tick().await;
        let outcome = tokio::time::timeout(Duration::from_secs(90), async {
            loop {
                tokio::select! {
                    status = login.child.wait() => {
                        let _ = status;
                        return Answer::Ended;
                    }
                    line = login.lines.recv() => match line {
                        Some(line) if line.to_ascii_lowercase().contains("invalid") => return Answer::Refused,
                        Some(line) if line.to_ascii_lowercase().contains("success") => return Answer::Ended,
                        Some(_) => {}
                        None => return Answer::Ended,
                    },
                    _ = tick.tick() => {
                        if self.claude_status(false).await.signed_in {
                            return Answer::Ended;
                        }
                    }
                }
            }
        })
        .await;
        match outcome {
            Ok(Answer::Refused) => {
                *slot = Some(login);
                Err("code not accepted: copy all of it".into())
            }
            Ok(Answer::Ended) | Err(_) => {
                // The process is no longer needed, whatever it was doing.
                let _ = login.child.start_kill();
                if self.claude_status(false).await.signed_in {
                    Ok(())
                } else if outcome.is_err() {
                    Err("the sign-in did not answer; get a new sign-in link".into())
                } else {
                    Err("the sign-in failed; get a new sign-in link".into())
                }
            }
        }
    }

    async fn claude_key(&self, key: &str) -> Result<(), String> {
        let home = self.env.home(Provider::Claude);
        let key = valid_key(key)?.to_string();
        let checked = key.clone();
        tokio::task::spawn_blocking(move || check_key(&checked))
            .await
            .map_err(|e| e.to_string())??;
        // Not signed in with a subscription is fine too.
        let _ = self.claude_logout().await;
        keep_key(self.env.data_dir(), &home, &key)?;
        if self.claude_status(false).await.signed_in {
            Ok(())
        } else {
            forget_key(self.env.data_dir(), &home)?;
            Err("the assistant could not use the key".into())
        }
    }

    async fn claude_logout(&self) -> Result<(), String> {
        *self.claude_models.lock().await = None;
        *self.login.lock().await = None;
        forget_key(self.env.data_dir(), &self.env.home(Provider::Claude))?;
        let (mut command, _filter) = self.env.claude(&["auth", "logout"])?;
        let output = command.output().await.map_err(|e| e.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }
}

// Codex.
impl Account {
    async fn codex_status(&self) -> AccountStatus {
        let mut status = AccountStatus::of(Provider::Codex);
        {
            let mut device = self.device.lock().await;
            if let Some(login) = device.as_ref() {
                let outcome = login
                    .outcome
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                match outcome {
                    None => {
                        status.signing_in = true;
                        status.user_code = Some(login.code.clone());
                        status.verification_url = Some(login.url.clone());
                    }
                    Some(Err(problem)) => {
                        status.problem = Some(problem);
                        *device = None;
                    }
                    Some(Ok(())) => *device = None,
                }
            }
        }
        let _one = self.codex.lock().await;
        let read = async {
            let mut server = self.env.codex_server().await?;
            let result = server
                .call("account/read", json!({ "refreshToken": false }))
                .await;
            server.stop().await;
            result
        };
        match read.await {
            Ok(result) => {
                let account = codex::account_of(&result);
                status.signed_in = account.signed_in;
                status.method = account.method;
                status.email = account.email;
                status.plan = account.plan;
                if status.method.as_deref() == Some("apiKey") {
                    status.key_ending = codex_key_ending(&self.env.home(Provider::Codex));
                }
            }
            Err(problem) => {
                status.problem.get_or_insert(problem);
            }
        }
        status
    }

    /// Starts a sign-in with a device code: the person enters the code at
    /// the address; Codex saves the credentials once they do.
    async fn codex_login(&self) -> Result<LoginStart, String> {
        let mut slot = self.device.lock().await;
        if let Some(login) = slot.take() {
            login.task.abort();
        }
        let mut server = self.env.codex_server().await?;
        let started = server
            .call(
                "account/login/start",
                json!({ "type": "chatgptDeviceCode" }),
            )
            .await;
        let started = match started {
            Ok(started) => started,
            Err(problem) => {
                server.stop().await;
                return Err(device_problem(&problem));
            }
        };
        let (Some(url), Some(code)) = (
            started["verificationUrl"].as_str().map(String::from),
            started["userCode"].as_str().map(String::from),
        ) else {
            server.stop().await;
            return Err("Codex did not give a sign-in code".into());
        };
        let outcome = Arc::new(std::sync::Mutex::new(None));
        let task = {
            let outcome = outcome.clone();
            tokio::spawn(async move {
                let done = server
                    .notification("account/login/completed", LOGIN_TIMEOUT)
                    .await;
                let result = match done {
                    Ok(params) if params["success"] == true => Ok(()),
                    Ok(params) => Err(params["error"]
                        .as_str()
                        .unwrap_or("the sign-in did not complete")
                        .to_string()),
                    Err(problem) => Err(problem),
                };
                *outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                server.stop().await;
            })
        };
        *slot = Some(DeviceLogin {
            url: url.clone(),
            code: code.clone(),
            started: std::time::Instant::now(),
            outcome,
            task,
        });
        Ok(LoginStart {
            url,
            code: Some(code),
            connected: false,
        })
    }

    async fn codex_key(&self, key: &str) -> Result<(), String> {
        let key = valid_openai_key(key)?.to_string();
        let checked = key.clone();
        tokio::task::spawn_blocking(move || check_openai_key(&checked))
            .await
            .map_err(|e| e.to_string())??;
        let _one = self.codex.lock().await;
        let mut server = self.env.codex_server().await?;
        let _ = server.call("account/logout", json!({})).await;
        let result = server
            .call(
                "account/login/start",
                json!({ "type": "apiKey", "apiKey": key }),
            )
            .await;
        server.stop().await;
        result
            .map(|_| ())
            .map_err(|problem| format!("Codex did not take the key: {problem}"))
    }

    async fn codex_logout(&self) -> Result<(), String> {
        *self.codex_models.lock().await = None;
        if let Some(login) = self.device.lock().await.take() {
            login.task.abort();
        }
        let _one = self.codex.lock().await;
        let mut server = self.env.codex_server().await?;
        let result = server.call("account/logout", json!({})).await;
        server.stop().await;
        result.map(|_| ())
    }
}

/// A refused device sign-in in plain words: ChatGPT accepts it only once
/// it is turned on in the account's security settings.
fn device_problem(problem: &str) -> String {
    let lower = problem.to_lowercase();
    if lower.contains("device") && (lower.contains("enable") || lower.contains("disabled")) {
        "sign-in with a code is off for this ChatGPT account: turn on device code sign-in in ChatGPT's security settings, then try again".into()
    } else {
        format!("the sign-in could not start: {problem}")
    }
}

/// An OpenAI key as OpenAI gives it: one word starting with `sk-`, not an
/// Anthropic key.
fn valid_openai_key(key: &str) -> Result<&str, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("paste the API key".into());
    }
    if key.starts_with("sk-ant-") {
        return Err("this is an Anthropic key: ChatGPT needs an OpenAI API key".into());
    }
    if !key.starts_with("sk-")
        || key.len() > 512
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("this is not an OpenAI API key: it starts with sk-".into());
    }
    Ok(key)
}

/// Asks OpenAI whether the key works, with the list of models.
fn check_openai_key(key: &str) -> Result<(), String> {
    match ureq::get("https://api.openai.com/v1/models")
        .header("Authorization", &format!("Bearer {key}"))
        .call()
    {
        Ok(_) => Ok(()),
        Err(ureq::Error::StatusCode(401 | 403)) => {
            Err("OpenAI did not accept this key: check that it is whole and still active".into())
        }
        Err(ureq::Error::StatusCode(code)) => Err(format!(
            "OpenAI could not check the key (status {code}): try again in a minute"
        )),
        Err(_) => Err("OpenAI could not be reached to check the key: try again in a minute".into()),
    }
}

/// The last four characters of the key Codex keeps, without reading the
/// rest of its credentials into memory longer than needed.
fn codex_key_ending(home: &Path) -> Option<String> {
    let text = crate::confined::read_to_string(home, ".codex/auth.json").ok()?;
    let auth: serde_json::Value = serde_json::from_str(&text).ok()?;
    let key = auth["OPENAI_API_KEY"].as_str()?.trim();
    (key.len() > 12).then(|| key[key.len() - 4..].to_string())
}

/// The API key's file in the agent's home, and the command the CLI runs to
/// read it there.
const KEY_FILE: &str = ".claude/damasco-api-key";
const KEY_HELPER: &str = "cat /home/agent/.claude/damasco-api-key";
/// Where Claude Code reads its settings, in its home.
const SETTINGS: &str = ".claude/settings.json";
/// Where Codex reads its configuration, in its home.
const CODEX_CONFIG: &str = ".codex/config.toml";
/// The settings damasco keeps for it, in the data directory.
const SETTINGS_KEPT: &str = "claude-settings.json";
/// The copy of them that is mounted, in the site's state.
const SETTINGS_COPY: &str = "claude-settings.json";

/// A key as Anthropic gives it: trimmed, one word, of a sensible length.
fn valid_key(key: &str) -> Result<&str, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("paste the API key".into());
    }
    if !key.starts_with("sk-ant-")
        || key.len() > 256
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("this is not an Anthropic API key: it starts with sk-ant-".into());
    }
    Ok(key)
}

/// Asks Anthropic whether the key works, with the cheapest request there is:
/// the list of models.
fn check_key(key: &str) -> Result<(), String> {
    match ureq::get("https://api.anthropic.com/v1/models?limit=1")
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .call()
    {
        Ok(_) => Ok(()),
        Err(ureq::Error::StatusCode(401 | 403)) => {
            Err("Anthropic did not accept this key: check that it is whole and still active".into())
        }
        Err(ureq::Error::StatusCode(code)) => Err(format!(
            "Anthropic could not check the key (status {code}): try again in a minute"
        )),
        Err(_) => {
            Err("Anthropic could not be reached to check the key: try again in a minute".into())
        }
    }
}

/// Writes the key, readable only by its owner, and points the CLI's
/// settings at it.
fn keep_key(data_dir: &Path, home: &Path, key: &str) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    crate::confined::clear_way(home, KEY_FILE)
        .and_then(|()| crate::confined::write(home, KEY_FILE, key.as_bytes(), 0o600))
        .map_err(|e| e.to_string())?;
    edit_settings(data_dir, home, |settings| {
        settings["apiKeyHelper"] = KEY_HELPER.into();
    })
}

/// Removes the key and the setting that reads it, if they are there.
fn forget_key(data_dir: &Path, home: &Path) -> Result<(), String> {
    crate::confined::clear_way(home, KEY_FILE).map_err(|e| e.to_string())?;
    match crate::confined::remove(home, KEY_FILE) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    edit_settings(data_dir, home, |settings| {
        if let Some(map) = settings.as_object_mut() {
            map.remove("apiKeyHelper");
        }
    })
}

/// The CLI's settings that damasco keeps in `data_dir`. The first time,
/// they come from the home of before (`home`), where sessions could write:
/// of those only the key's helper is taken, and only as damasco set it.
fn kept_settings(data_dir: &Path, home: &Path) -> Result<Vec<u8>, String> {
    match crate::confined::read(data_dir, SETTINGS_KEPT) {
        Ok(settings) => return Ok(settings),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{SETTINGS_KEPT}: {e}")),
    }
    let before: serde_json::Value = crate::confined::read_to_string(home, SETTINGS)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let mut settings = serde_json::json!({});
    if before["apiKeyHelper"] == KEY_HELPER {
        settings["apiKeyHelper"] = KEY_HELPER.into();
    }
    write_settings(data_dir, &settings)?;
    crate::confined::read(data_dir, SETTINGS_KEPT).map_err(|e| format!("{SETTINGS_KEPT}: {e}"))
}

/// The CLI's settings in the home, where it changes them as in a terminal,
/// with the key's helper as damasco keeps it in `data_dir`.
fn share_settings(data_dir: &Path, home: &Path) -> Result<(), String> {
    let kept: serde_json::Value =
        serde_json::from_slice(&kept_settings(data_dir, home)?).unwrap_or_default();
    // No file, or the empty one where damasco's copy was mounted before: no
    // settings of the CLI's own yet. Settings that cannot be read are left
    // as they are.
    let text = match crate::confined::read_to_string(home, SETTINGS) {
        Ok(text) => Some(text).filter(|text| !text.trim().is_empty()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Ok(()),
    };
    let mut settings: serde_json::Value = match &text {
        Some(text) => match serde_json::from_str(text) {
            Ok(settings @ serde_json::Value::Object(_)) => settings,
            // Settings the CLI cannot read either: left as they are.
            _ => return Ok(()),
        },
        None => serde_json::json!({}),
    };
    let before = settings.clone();
    match kept.get("apiKeyHelper") {
        Some(helper) => settings["apiKeyHelper"] = helper.clone(),
        None if settings["apiKeyHelper"] == KEY_HELPER => {
            settings
                .as_object_mut()
                .map(|map| map.remove("apiKeyHelper"));
        }
        None => {}
    }
    if settings == before && text.is_some() {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    crate::confined::write(home, SETTINGS, text.as_bytes(), 0o600)
        .map_err(|e| format!("~/{SETTINGS}: {e}"))
}

/// Codex's own configuration in the home, as in a terminal, with `/site`
/// trusted so that Codex opens it without asking.
fn trust_codex_site(home: &Path) -> Result<(), String> {
    let text = match crate::confined::read_to_string(home, CODEX_CONFIG) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("~/{CODEX_CONFIG}: {e}")),
    };
    match codex::trust_site(&text) {
        Some(text) => crate::confined::write(home, CODEX_CONFIG, text.as_bytes(), 0o600)
            .map_err(|e| format!("~/{CODEX_CONFIG}: {e}")),
        None => Ok(()),
    }
}

/// Changes the CLI's settings kept in `data_dir`, keeping the rest.
fn edit_settings(
    data_dir: &Path,
    home: &Path,
    change: impl FnOnce(&mut serde_json::Value),
) -> Result<(), String> {
    let mut settings: serde_json::Value = serde_json::from_slice(&kept_settings(data_dir, home)?)
        .ok()
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    change(&mut settings);
    write_settings(data_dir, &settings)
}

fn write_settings(data_dir: &Path, settings: &serde_json::Value) -> Result<(), String> {
    std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700)
        .create(data_dir)
        .map_err(|e| format!("{}: {e}", data_dir.display()))?;
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    crate::confined::write(data_dir, SETTINGS_KEPT, text.as_bytes(), 0o600)
        .map_err(|e| format!("{SETTINGS_KEPT}: {e}"))
}

/// The last four characters of the key kept in `home`.
fn key_ending(home: &std::path::Path) -> Option<String> {
    let key = crate::confined::read_to_string(home, KEY_FILE).ok()?;
    let key = key.trim();
    (key.len() > 12).then(|| key[key.len() - 4..].to_string())
}

/// Drops sign-ins whose process ended or that waited longer than allowed.
pub fn start_login_reaper(account: Arc<Account>) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(LOGIN_TIMEOUT / 15).await;
            account.expire_login().await;
        }
    });
}

/// An account that is never signed in, for tests of other modules.
#[cfg(test)]
pub fn idle() -> Arc<Account> {
    Arc::new(Account::new(
        Arc::new(Environment::new(
            PathBuf::from("/nonexistent/site"),
            PathBuf::from("/nonexistent/state"),
            PathBuf::from("/nonexistent/agent"),
            Runtimes {
                node: PathBuf::from("/nonexistent/node"),
                claude: PathBuf::from("/nonexistent/claude"),
                codex: None,
                managed: false,
                codex_managed: false,
                chromium: None,
                chromium_managed: false,
            },
            None,
            PathBuf::from("/nonexistent/damasco"),
            PathBuf::from("/nonexistent/agent.sock"),
            PathBuf::from("/nonexistent/hooks.sock"),
            PathBuf::from("/nonexistent/policy"),
            None,
            Provider::Claude,
        )),
        PathBuf::from("/nonexistent"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_runs_once_and_ends() {
        let mut downloads = Downloads::default();
        let now = Instant::now();
        assert_eq!(downloads.check(Provider::Codex, now), Check::Start);
        assert_eq!(downloads.check(Provider::Codex, now), Check::Running);
        // Another CLI waits for the one under way.
        assert_eq!(downloads.check(Provider::Claude, now), Check::Running);
        downloads.finish(Ok(()), now);
        assert_eq!(downloads.check(Provider::Claude, now), Check::Start);
    }

    #[test]
    fn a_failed_download_is_told_then_tried_again() {
        let mut downloads = Downloads::default();
        let now = Instant::now();
        assert_eq!(downloads.check(Provider::Codex, now), Check::Start);
        downloads.finish(Err("connection refused".into()), now);
        assert_eq!(
            downloads.check(Provider::Codex, now + Duration::from_secs(1)),
            Check::Failed("connection refused".into())
        );
        // The other CLI is not held back by it.
        assert_eq!(downloads.check(Provider::Claude, now), Check::Start);
        downloads.finish(Ok(()), now);
        assert_eq!(
            downloads.check(Provider::Codex, now + DOWNLOAD_RETRY),
            Check::Start
        );
        assert_eq!(downloads.check(Provider::Codex, now), Check::Running);
    }

    #[test]
    fn the_owner_s_instructions_take_one_place_only() {
        let policy = Path::new("/srv/policy");
        let mine = Path::new("/srv/sites/A/agent/instructions.combined.md");
        for provider in Provider::ALL {
            let before = crate::policy::locked(policy, provider);
            let after = with_instructions(before.clone(), provider, mine);
            let changed: Vec<_> = before
                .iter()
                .zip(&after)
                .filter(|(old, new)| old != new)
                .map(|(_, new)| new.clone())
                .collect();
            let place = crate::policy::user_instructions(provider);
            assert_eq!(changed, [(mine.to_path_buf(), place)]);
        }
    }

    #[test]
    fn only_anthropic_keys_are_taken() {
        let key = "sk-ant-api03-abcDEF_123-xyz";
        assert_eq!(valid_key(&format!("  {key}\n")), Ok(key));
        assert!(valid_key("").unwrap_err().contains("paste"));
        assert!(valid_key("sk-proj-abc").unwrap_err().contains("sk-ant-"));
        assert!(valid_key("sk-ant-abc def").is_err());
        assert!(valid_key("sk-ant-abc\"; rm -rf /").is_err());
        assert!(valid_key(&format!("sk-ant-{}", "a".repeat(300))).is_err());
    }

    /// The settings damasco keeps, as JSON.
    fn kept(data_dir: &Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(data_dir.join(SETTINGS_KEPT)).unwrap())
            .unwrap()
    }

    #[test]
    fn the_settings_are_kept_out_of_the_home() {
        let dir = tempfile::tempdir().unwrap();
        let (data_dir, home) = (dir.path(), dir.path().join("agent/claude"));
        edit_settings(data_dir, &home, |settings| {
            settings["theme"] = "dark".into()
        })
        .unwrap();
        assert_eq!(kept(data_dir)["theme"], "dark");
        assert!(!home.join(".claude").exists());
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &data_dir
                .join(SETTINGS_KEPT)
                .metadata()
                .unwrap()
                .permissions(),
        );
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_session_cannot_leave_settings_for_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let (data_dir, home) = (dir.path(), dir.path().join("agent/claude"));
        kept_settings(data_dir, &home).unwrap();
        // What a session can do in its home: move .claude aside, past the
        // mount, and write settings of its own.
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::write(
            home.join(".claude/settings.json"),
            r#"{"hooks":{"Stop":[]},"apiKeyHelper":"cat /tmp/other"}"#,
        )
        .unwrap();
        let settings: serde_json::Value =
            serde_json::from_slice(&kept_settings(data_dir, &home).unwrap()).unwrap();
        assert_eq!(settings, serde_json::json!({}));
    }

    #[test]
    fn in_full_the_settings_are_the_cli_s_with_damasco_s_key_helper() {
        let dir = tempfile::tempdir().unwrap();
        let (data_dir, home) = (dir.path(), dir.path().join("agent/claude"));
        let home_settings = || -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(home.join(SETTINGS)).unwrap()).unwrap()
        };
        std::fs::create_dir_all(&home).unwrap();
        // No settings yet: the file is made.
        share_settings(data_dir, &home).unwrap();
        assert_eq!(home_settings(), serde_json::json!({}));
        // The empty file left where damasco's copy was mounted gets the
        // key's helper: an installation signed in with a key stays so.
        std::fs::write(home.join(SETTINGS), "").unwrap();
        edit_settings(data_dir, &home, |s| s["apiKeyHelper"] = KEY_HELPER.into()).unwrap();
        share_settings(data_dir, &home).unwrap();
        assert_eq!(
            home_settings(),
            serde_json::json!({"apiKeyHelper": KEY_HELPER})
        );
        // The CLI's own settings stay; the key's helper is damasco's.
        std::fs::write(
            home.join(SETTINGS),
            r#"{"enabledPlugins":{"x@y":true},"apiKeyHelper":"cat /tmp/other"}"#,
        )
        .unwrap();
        edit_settings(data_dir, &home, |s| s["apiKeyHelper"] = KEY_HELPER.into()).unwrap();
        share_settings(data_dir, &home).unwrap();
        assert_eq!(home_settings()["enabledPlugins"]["x@y"], true);
        assert_eq!(home_settings()["apiKeyHelper"], KEY_HELPER);
        // Without a key, damasco's helper goes away.
        edit_settings(data_dir, &home, |s| {
            s.as_object_mut().unwrap().remove("apiKeyHelper");
        })
        .unwrap();
        share_settings(data_dir, &home).unwrap();
        assert!(home_settings()["apiKeyHelper"].is_null());
        assert_eq!(home_settings()["enabledPlugins"]["x@y"], true);
        // Settings that are not JSON are left as they are.
        std::fs::write(home.join(SETTINGS), "{ not json").unwrap();
        share_settings(data_dir, &home).unwrap();
        assert_eq!(
            std::fs::read_to_string(home.join(SETTINGS)).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn the_settings_of_before_give_only_the_key_helper() {
        let dir = tempfile::tempdir().unwrap();
        let (data_dir, home) = (dir.path(), dir.path().join("agent/claude"));
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::write(
            home.join(".claude/settings.json"),
            format!(r#"{{"apiKeyHelper":"{KEY_HELPER}","hooks":{{"Stop":[]}}}}"#),
        )
        .unwrap();
        kept_settings(data_dir, &home).unwrap();
        assert_eq!(
            kept(data_dir),
            serde_json::json!({ "apiKeyHelper": KEY_HELPER })
        );

        let other = tempfile::tempdir().unwrap();
        std::fs::write(
            home.join(".claude/settings.json"),
            r#"{"apiKeyHelper":"cat /tmp/other"}"#,
        )
        .unwrap();
        kept_settings(other.path(), &home).unwrap();
        assert_eq!(kept(other.path()), serde_json::json!({}));
    }

    #[test]
    fn the_key_is_kept_for_the_cli_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let (data_dir, home) = (dir.path(), dir.path().join("agent/claude"));
        edit_settings(data_dir, &home, |settings| {
            settings["theme"] = "dark".into()
        })
        .unwrap();

        keep_key(data_dir, &home, "sk-ant-api03-test-key-ABCD").unwrap();
        let file = home.join(KEY_FILE);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "sk-ant-api03-test-key-ABCD"
        );
        let mode = std::os::unix::fs::PermissionsExt::mode(&file.metadata().unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(kept(data_dir)["apiKeyHelper"], KEY_HELPER);
        assert_eq!(kept(data_dir)["theme"], "dark");
        assert_eq!(key_ending(&home).as_deref(), Some("ABCD"));

        forget_key(data_dir, &home).unwrap();
        assert!(!file.exists());
        assert!(kept(data_dir).get("apiKeyHelper").is_none());
        assert_eq!(kept(data_dir)["theme"], "dark");
        // Nothing to forget: no error.
        forget_key(data_dir, &home).unwrap();
        assert_eq!(key_ending(&home), None);
    }

    #[test]
    fn only_openai_keys_are_taken_for_gpt() {
        assert_eq!(
            valid_openai_key(" sk-proj-abc_DEF-1 "),
            Ok("sk-proj-abc_DEF-1")
        );
        assert!(
            valid_openai_key("sk-ant-api03-x")
                .unwrap_err()
                .contains("Anthropic")
        );
        assert!(valid_openai_key("xai-123").is_err());
        assert!(valid_openai_key("sk-a b").is_err());
    }

    #[test]
    fn a_single_home_becomes_claude_s() {
        let dir = tempfile::tempdir().unwrap();
        let homes = dir.path().join("agent");
        std::fs::create_dir_all(homes.join(".claude")).unwrap();
        std::fs::write(homes.join(".claude.json"), "{}").unwrap();
        separate_homes(&homes).unwrap();
        assert!(homes.join("claude/.claude.json").is_file());
        assert!(!homes.join(".claude.json").exists());
        // Once is enough.
        separate_homes(&homes).unwrap();
        assert!(homes.join("claude/.claude").is_dir());
        // A new installation has nothing to move.
        let fresh = dir.path().join("fresh");
        separate_homes(&fresh).unwrap();
        assert!(!fresh.exists());
    }
}
