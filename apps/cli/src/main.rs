use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use transferry_core::{Backend, EntryKind, Error, RemotePath};
use transferry_sftp::{
    Auth, SftpBackend, SftpConfig, SshHost, agent_socket, default_ssh_config, expand_home, key_needs_passphrase,
    ssh_config_for,
};
use transferry_transfer::{ItemOutcome, OnConflict, Transfer, TransferEvent, Transfers};
use url::Url;

/// Transfer files over SFTP from the command line.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Private key used instead of a password.
    #[arg(short, long, global = true)]
    identity: Option<PathBuf>,

    /// Sign in with the keys of the running SSH agent.
    #[arg(short = 'A', long, global = true, conflicts_with = "identity")]
    agent: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List a remote directory, e.g. `transferry ls sftp://user@host/var/www`.
    Ls { url: String },
    /// Download a remote file or, with `-r`, a folder.
    Get {
        url: String,
        /// Where to save it, the name in the current folder if left out.
        local: Option<PathBuf>,
        /// Download a folder with everything inside it, except symlinks. Merges it into `local` if that exists.
        #[arg(short, long)]
        recursive: bool,
        /// Resume a partial download instead of starting over.
        #[arg(short = 'c', long = "continue")]
        resume: bool,
    },
    /// Upload a local file or, with `-r`, a folder.
    Put {
        local: PathBuf,
        /// Where to put it, including the name.
        url: String,
        /// Upload a folder with everything inside it, except symlinks. Merges it into the one at `url` if that exists.
        #[arg(short, long)]
        recursive: bool,
        /// Resume a partial upload instead of starting over.
        #[arg(short = 'c', long = "continue")]
        resume: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match &cli.command {
        Command::Ls { url } => {
            let (backend, path) = connect(url, &cli).await?;
            for entry in backend.list(&path).await? {
                let marker = if entry.metadata.kind == EntryKind::Directory {
                    "/"
                } else {
                    ""
                };
                let size = entry.metadata.size.map(|size| size.to_string()).unwrap_or_default();
                println!("{size:>12}  {}{marker}", entry.name);
            }
            backend.close().await?;
        }
        Command::Get {
            url,
            local,
            recursive,
            resume,
        } => {
            let (backend, remote) = connect(url, &cli).await?;
            let local = match local {
                Some(local) => local.clone(),
                None => PathBuf::from(remote.file_name().context("the URL must point to a file or folder")?),
            };
            transfer(backend, Transfer::Download { remote, local }, *recursive, *resume).await?;
        }
        Command::Put {
            local,
            url,
            recursive,
            resume,
        } => {
            let (backend, remote) = connect(url, &cli).await?;
            let upload = Transfer::Upload {
                local: local.clone(),
                remote,
            };
            transfer(backend, upload, *recursive, *resume).await?;
        }
    }
    Ok(())
}

/// How many files of a folder are transferred at once.
const CONCURRENCY: usize = 3;

async fn transfer(backend: SftpBackend, transfer: Transfer, recursive: bool, resume: bool) -> Result<()> {
    let label = &label(&transfer);
    let backend: Arc<dyn Backend> = Arc::new(backend);
    let (transfers, mut events) = Transfers::new(backend.clone(), CONCURRENCY);
    let on_conflict = if resume {
        OnConflict::Resume
    } else {
        OnConflict::Overwrite
    };
    if recursive {
        transfers.enqueue_recursive(transfer, on_conflict, None);
    } else {
        transfers.enqueue(transfer, on_conflict, None);
    }

    let show_progress = std::io::stderr().is_terminal();
    let result = loop {
        let Some(event) = events.recv().await else {
            bail!("the transfer stopped unexpectedly");
        };
        match event {
            // The CLI never pauses its transfer.
            TransferEvent::Queued { .. } | TransferEvent::Paused { .. } | TransferEvent::Resumed { .. } => {}
            TransferEvent::Started { offset, total, .. }
            | TransferEvent::Progress {
                transferred: offset,
                total,
                ..
            } => {
                if show_progress {
                    eprint!("\r{label}  {}", progress(offset, total));
                }
            }
            TransferEvent::Item { item, outcome, .. } => {
                if show_progress {
                    eprint!("\r\x1b[2K");
                }
                let item = self::label(&item);
                match outcome {
                    ItemOutcome::Finished { transferred } => println!("{item} ({transferred} bytes)"),
                    ItemOutcome::Skipped => eprintln!("skipped {item}: it already exists"),
                    ItemOutcome::NotAFile => eprintln!("skipped {item}: not a regular file or folder"),
                    ItemOutcome::Failed(error) => eprintln!("failed {item}: {error}"),
                }
            }
            TransferEvent::Incomplete { failed, .. } => {
                if show_progress {
                    eprint!("\r\x1b[2K");
                }
                break Err(anyhow::anyhow!("not everything was transferred: {failed} failed"));
            }
            TransferEvent::Finished { transferred, .. } => {
                if show_progress {
                    eprint!("\r\x1b[2K");
                }
                println!("{label} ({transferred} bytes)");
                break Ok(());
            }
            TransferEvent::Skipped { .. } => break Ok(()),
            TransferEvent::Failed { error, .. } => {
                if show_progress {
                    eprintln!();
                }
                break Err(match error {
                    Error::Unsupported(what) if !recursive => anyhow::anyhow!("{what} needs -r"),
                    error => error.into(),
                });
            }
            TransferEvent::Cancelled { .. } => break Err(anyhow::anyhow!("the transfer was cancelled")),
        }
    };
    backend.close().await?;
    result
}

fn label(transfer: &Transfer) -> String {
    match transfer {
        Transfer::Upload { local, remote } => format!("{} -> {remote}", local.display()),
        Transfer::Download { remote, local } => format!("{remote} -> {}", local.display()),
    }
}

fn progress(transferred: u64, total: Option<u64>) -> String {
    match total {
        Some(total) if total > 0 => format!(
            "{:>3}%  {} / {}",
            transferred * 100 / total,
            human_size(transferred),
            human_size(total)
        ),
        _ => human_size(transferred),
    }
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

async fn connect(url: &str, cli: &Cli) -> Result<(SftpBackend, RemotePath)> {
    let url = Url::parse(url).with_context(|| format!("invalid URL {url}"))?;
    if url.scheme() != "sftp" {
        bail!("unsupported scheme {}://, only sftp:// is available yet", url.scheme());
    }
    let alias = url.host_str().context("the URL needs a host")?;
    // ~/.ssh/config fills in what the URL leaves out, as with `ssh`.
    let ssh_host = match default_ssh_config() {
        Some(path) => ssh_config_for(&path, alias).with_context(|| format!("could not read {}", path.display()))?,
        None => SshHost::default(),
    };
    let host = ssh_host.host_name.unwrap_or_else(|| alias.to_owned());
    let username = match (url.username(), ssh_host.user) {
        ("", Some(user)) => user,
        ("", None) => std::env::var("USER").context("the URL needs a user, e.g. sftp://user@host/")?,
        (user, _) => user.to_owned(),
    };
    let port = url.port().or(ssh_host.port).unwrap_or(22);
    let identity = match (&cli.identity, ssh_host.identity_file) {
        (Some(path), _) => Some(path.clone()),
        (None, Some(file)) if !cli.agent => Some(expand_home(&file).context("could not find the home directory")?),
        _ => None,
    };
    let auth = match identity {
        _ if cli.agent => Auth::Agent {
            socket: match &ssh_host.identity_agent {
                Some(value) => agent_socket(value)?,
                None => None,
            },
        },
        Some(path) => Auth::PrivateKey {
            passphrase: if key_needs_passphrase(&path)? {
                Some(rpassword::prompt_password(format!(
                    "Passphrase for {}: ",
                    path.display()
                ))?)
            } else {
                None
            },
            path,
        },
        None => Auth::Password(match std::env::var("TRANSFERRY_PASSWORD") {
            Ok(password) => password,
            Err(_) => rpassword::prompt_password(format!("Password for {username}@{host}: "))?,
        }),
    };
    let config = SftpConfig {
        port,
        host,
        username,
        auth,
        known_hosts: SftpConfig::default_known_hosts().context("could not find the home directory")?,
        trusted_fingerprint: None,
        replace_fingerprint: None,
        keepalive: Some(SftpConfig::DEFAULT_KEEPALIVE),
    };
    let path = RemotePath::parse(&percent_decode(url.path()))?;

    let backend = match SftpBackend::connect(config.clone()).await {
        Err(Error::UnknownHostKey { fingerprint }) => {
            if !confirm_new_host(&config.host, &fingerprint)? {
                bail!("host key not trusted");
            }
            SftpBackend::connect(SftpConfig {
                trusted_fingerprint: Some(fingerprint),
                ..config
            })
            .await?
        }
        Err(Error::HostKeyChanged {
            fingerprint,
            trusted_at,
        }) => {
            if !confirm_changed_host(&config.host, &fingerprint, &trusted_at)? {
                bail!("host key changed and was not replaced");
            }
            SftpBackend::connect(SftpConfig {
                replace_fingerprint: Some(fingerprint),
                ..config
            })
            .await?
        }
        result => result?,
    };
    Ok((backend, path))
}

fn confirm_new_host(host: &str, fingerprint: &str) -> Result<bool> {
    eprintln!("The authenticity of host '{host}' can't be established.");
    eprintln!("Key fingerprint is {fingerprint}.");
    let answer = ask("Trust this host and remember it in known_hosts? [y/N] ")?;
    Ok(matches!(answer.as_str(), "y" | "yes"))
}

fn confirm_changed_host(host: &str, fingerprint: &str, trusted_at: &str) -> Result<bool> {
    eprintln!("WARNING: the host key of '{host}' has changed!");
    eprintln!("This is expected after a reinstall or a recreated container,");
    eprintln!("but it can also mean someone is intercepting the connection.");
    eprintln!("Trusted key: {trusted_at}");
    eprintln!("New key fingerprint: {fingerprint}");
    Ok(ask("Type 'replace' to replace the trusted key: ")? == "replace")
}

fn ask(question: &str) -> Result<String> {
    eprint!("{question}");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim().to_lowercase())
}

fn percent_decode(path: &str) -> String {
    percent_encoding::percent_decode_str(path)
        .decode_utf8_lossy()
        .into_owned()
}
