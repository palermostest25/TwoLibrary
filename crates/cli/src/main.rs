//! `twolibrary` — diagnostics, dry runs and controlled operations.
//!
//! Safe defaults: every command that could write is a two-step plan/apply, an
//! apply takes the exact plan id that was previewed, and anything not
//! validated stays read-only.

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde::Serialize;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use twolibrary_app::config::Paths;
use twolibrary_app::keys::{self, KeyName};
use twolibrary_app::sync::{self as appsync, Session};
use twolibrary_app::{doctor, switch, usb, AppError};
use twolibrary_core::model::Side;
use twolibrary_core::plan::Direction;

#[derive(Parser)]
#[command(
    name = "twolibrary",
    version,
    about = "Keep rekordbox and djay Pro libraries in step; convert OneLibrary sticks for legacy players."
)]
struct Cli {
    /// Print machine-readable JSON.
    #[arg(long, global = true)]
    json: bool,
    /// Use a different data directory (default: platform application data).
    #[arg(long, global = true, env = "TWOLIBRARY_HOME")]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Report installed apps, libraries, keys and what is supported.
    Doctor,
    /// Show or change settings.
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
    /// Manage SQLCipher passphrases (never shipped with TwoLibrary).
    Keys {
        #[command(subcommand)]
        cmd: KeysCmd,
    },
    /// Read both libraries (read-only) and reconcile tracks and playlists.
    Scan {
        /// Accepted for clarity; scanning is always read-only.
        #[arg(long)]
        read_only: bool,
    },
    /// Plan or apply a desktop sync.
    Sync {
        #[command(subcommand)]
        cmd: SyncCmd,
    },
    /// Show the current sync state.
    Status,
    /// Create small demo libraries in DIR and use them (try TwoLibrary
    /// without touching your real libraries).
    #[command(hide = true)]
    Demo { dir: PathBuf },
    /// List or resolve conflicts.
    Conflicts {
        #[command(subcommand)]
        cmd: ConflictCmd,
    },
    /// Wait for the other app to quit, sync, then open this one.
    Switch {
        #[arg(long, value_enum)]
        to: SideArg,
        #[arg(long, default_value_t = 600)]
        timeout_secs: u64,
        #[arg(long)]
        no_launch: bool,
    },
    /// Run the background agent in the foreground.
    Agent {
        #[arg(long, default_value_t = 3)]
        poll_secs: u64,
    },
    /// Derived rekordbox.xml export (never imported automatically).
    Xml {
        #[arg(long, value_enum)]
        from: SideArg,
        #[arg(long)]
        out: PathBuf,
    },
    /// USB: inspect, convert and verify Pioneer sticks.
    Usb {
        #[command(subcommand)]
        cmd: UsbCmd,
    },
    /// Classify unfinished desktop writes; optionally restore the backup.
    Recover {
        #[arg(long, value_enum)]
        side: SideArg,
        /// Restore the backup of an uncertain write (asks for --yes).
        #[arg(long)]
        restore: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Recent journal entries.
    Journal {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Compatibility registry and hardware profiles.
    Compat,
}

#[derive(Subcommand)]
enum ConfigCmd {
    Show,
    /// Keys: rekordbox-db, djay-db, auto-sync, direction, performance-lock,
    /// writes-consented, create-missing-playlists, start-at-login.
    Set {
        key: String,
        value: String,
    },
}

#[derive(Subcommand)]
enum KeysCmd {
    /// Read the passphrase from standard input and store it (owner-only file).
    Set {
        name: String,
    },
    Remove {
        name: String,
    },
    Status,
}

#[derive(Subcommand)]
enum SyncCmd {
    Plan {
        #[arg(long, value_enum, default_value_t = DirArg::Both)]
        direction: DirArg,
        /// Source for cue slots that differ before the first sync.
        #[arg(long, value_enum)]
        initial_cues: Option<SideArg>,
        /// Source for playlists that differ before the first sync.
        #[arg(long, value_enum)]
        initial_playlists: Option<SideArg>,
        /// Show every operation.
        #[arg(long)]
        verbose: bool,
    },
    Apply {
        #[arg(long)]
        plan: String,
    },
}

#[derive(Subcommand)]
enum ConflictCmd {
    List,
    Resolve {
        id: String,
        #[arg(long, value_enum)]
        keep: SideArg,
    },
}

#[derive(Subcommand)]
enum UsbCmd {
    Inspect(VolumeArg),
    Plan {
        #[command(flatten)]
        v: VolumeArg,
        #[arg(long, default_value = "onelibrary-to-legacy")]
        mode: String,
        #[arg(long, value_enum, default_value_t = ExistingArg::Ask)]
        existing: ExistingArg,
        #[arg(long, default_value = "xdj-rr")]
        profile: String,
        #[arg(long)]
        include_without_analysis: bool,
        #[arg(long)]
        verbose: bool,
    },
    Apply {
        #[arg(long)]
        plan: String,
    },
    Verify(VolumeArg),
    Recover {
        #[command(flatten)]
        v: VolumeArg,
        #[arg(long)]
        restore_backup: bool,
        #[arg(long)]
        yes: bool,
    },
    Eject(VolumeArg),
    Profiles,
}

#[derive(Args)]
struct VolumeArg {
    /// Mount point of the stick (e.g. /Volumes/USB or E:\).
    #[arg(long)]
    volume: PathBuf,
}

#[derive(Clone, Copy, ValueEnum)]
enum SideArg {
    Rekordbox,
    Djay,
}

impl From<SideArg> for Side {
    fn from(s: SideArg) -> Side {
        match s {
            SideArg::Rekordbox => Side::Rekordbox,
            SideArg::Djay => Side::Djay,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum DirArg {
    Both,
    RekordboxToDjay,
    DjayToRekordbox,
}

#[derive(Clone, Copy, ValueEnum)]
enum ExistingArg {
    Ask,
    Keep,
    Replace,
    Merge,
}

struct Out {
    json: bool,
}

impl Out {
    fn emit<T: Serialize>(&self, v: &T, text: impl FnOnce() -> String) {
        if self.json {
            println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
        } else {
            println!("{}", text());
        }
    }
}

fn parse_direction(v: &str) -> Result<Direction, AppError> {
    match v {
        "both" => Ok(Direction::Both),
        "rekordbox-to-djay" => Ok(Direction::RekordboxToDjay),
        "djay-to-rekordbox" => Ok(Direction::DjayToRekordbox),
        _ => Err(AppError::Config(
            "direction: both | rekordbox-to-djay | djay-to-rekordbox".into(),
        )),
    }
}

/// "ask" (no winner), "rekordbox" or "djay"; "merge" for playlists.
fn parse_winner(v: &str) -> Result<Option<Side>, AppError> {
    match v {
        "ask" => Ok(None),
        "rekordbox" => Ok(Some(Side::Rekordbox)),
        "djay" => Ok(Some(Side::Djay)),
        _ => Err(AppError::Config(
            "expected ask | rekordbox | djay (playlists also: merge)".into(),
        )),
    }
}

fn parse_bool(v: &str) -> Result<bool, AppError> {
    match v {
        "true" | "on" | "yes" | "1" => Ok(true),
        "false" | "off" | "no" | "0" => Ok(false),
        _ => Err(AppError::Config(format!("expected true/false, got {v:?}"))),
    }
}

fn run(cli: Cli) -> Result<(), AppError> {
    let out = Out { json: cli.json };
    let paths = cli
        .data_dir
        .clone()
        .map(Paths::new)
        .unwrap_or_else(Paths::default_location);
    match cli.cmd {
        Cmd::Doctor => {
            let store = paths.open_store()?;
            let cfg = twolibrary_app::Config::load(&store)?;
            let r = doctor::doctor(&paths, &cfg);
            out.emit(&r, || {
                let mut s = format!(
                    "TwoLibrary {} on {}\nData: {}\n",
                    r.version,
                    r.platform,
                    r.data_dir.display()
                );
                for (name, a) in [("rekordbox", &r.rekordbox), ("djay Pro", &r.djay)] {
                    s += &format!("\n{name}: ");
                    if a.installs.is_empty() {
                        s += "not found";
                    }
                    for i in &a.installs {
                        s += &format!(
                            "{} ({}) ",
                            i.version.as_deref().unwrap_or("version unknown"),
                            i.path.display()
                        );
                    }
                    s += &format!(
                        "\n  running: {}\n",
                        match &a.running {
                            Ok(b) => b.to_string(),
                            Err(e) => format!("unknown ({e})"),
                        }
                    );
                    for l in &a.libraries {
                        s += &format!(
                            "  {} {}{}{}\n",
                            if l.selected { "*" } else { "-" },
                            l.path.display(),
                            if !l.exists {
                                " (missing)".to_string()
                            } else {
                                format!(
                                    " ({} bytes{})",
                                    l.size_bytes.unwrap_or(0),
                                    if l.encrypted == Some(true) {
                                        ", encrypted"
                                    } else {
                                        ""
                                    }
                                )
                            },
                            match (&l.write_status, &l.error) {
                                (Some(w), _) => format!("\n      {w}"),
                                (_, Some(e)) => format!("\n      cannot read: {e}"),
                                _ => String::new(),
                            }
                        );
                    }
                }
                s += &format!(
                    "\nCompatibility registry entries: {}\nKeys: rekordbox {}, OneLibrary {}\n",
                    r.registry_entries,
                    yn(r.rekordbox_key),
                    yn(r.onelibrary_key)
                );
                for n in &r.notes {
                    s += &format!("\nNote: {n}");
                }
                s
            });
        }
        Cmd::Config { cmd } => {
            let mut sess = Session::open(paths)?;
            if let ConfigCmd::Set { key, value } = cmd {
                let c = &mut sess.config;
                match key.as_str() {
                    "rekordbox-db" => c.rekordbox_db = Some(PathBuf::from(&value)),
                    "djay-db" => c.djay_db = Some(PathBuf::from(&value)),
                    "auto-sync" => c.auto_sync = parse_bool(&value)?,
                    "performance-lock" => c.performance_lock = parse_bool(&value)?,
                    "writes-consented" => c.writes_consented = parse_bool(&value)?,
                    "experimental-writes" => c.experimental_writes = parse_bool(&value)?,
                    "create-missing-playlists" => c.create_missing_playlists = parse_bool(&value)?,
                    "start-at-login" => c.start_at_login = parse_bool(&value)?,
                    "direction" => c.direction = parse_direction(&value)?,
                    "playlist-direction" => c.playlist_direction = Some(parse_direction(&value)?),
                    "initial-cues" => c.initial_cues = parse_winner(&value)?,
                    "initial-playlists" => {
                        c.merge_playlists = value == "merge";
                        c.initial_playlists = if value == "merge" {
                            None
                        } else {
                            parse_winner(&value)?
                        };
                    }
                    _ => return Err(AppError::Config(format!("unknown setting {key}"))),
                }
                sess.save_config()?;
                sess.store
                    .journal("config.set", &serde_json::json!({"key": key}))?;
            }
            out.emit(&sess.config, || {
                serde_json::to_string_pretty(&sess.config).unwrap()
            });
        }
        Cmd::Keys { cmd } => match cmd {
            KeysCmd::Set { name } => {
                let k = KeyName::parse(&name)
                    .ok_or_else(|| AppError::Config("key name: rekordbox | onelibrary".into()))?;
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s)?;
                if s.trim().is_empty() {
                    return Err(AppError::Config("no passphrase on standard input".into()));
                }
                let p = keys::set(&paths, k, &s)?;
                out.emit(&serde_json::json!({"stored": p}), || {
                    format!("stored in {} (owner-only)", p.display())
                });
            }
            KeysCmd::Remove { name } => {
                let k = KeyName::parse(&name)
                    .ok_or_else(|| AppError::Config("key name: rekordbox | onelibrary".into()))?;
                keys::remove(&paths, k)?;
                out.emit(&serde_json::json!({"removed": name}), || "removed".into());
            }
            KeysCmd::Status => {
                let v = serde_json::json!({
                    "rekordbox": keys::get(&paths, KeyName::Rekordbox).is_some(),
                    "onelibrary": keys::get(&paths, KeyName::OneLibrary).is_some(),
                });
                out.emit(&v, || {
                    format!(
                        "rekordbox: {}\nonelibrary: {}",
                        yn(v["rekordbox"].as_bool().unwrap()),
                        yn(v["onelibrary"].as_bool().unwrap())
                    )
                });
            }
        },
        Cmd::Scan { .. } => {
            let mut sess = Session::open(paths)?;
            sess.config.check_lock()?;
            let s = appsync::scan(&mut sess)?;
            let r = s.report;
            out.emit(&r, || {
                let mut t = String::new();
                for x in [&r.rekordbox, &r.djay] {
                    t += &format!(
                        "{} {}: {} tracks, {} cues, {} playlists ({:?})\n  writes: {}\n",
                        x.app,
                        x.app_version.as_deref().unwrap_or("(version unknown)"),
                        x.tracks,
                        x.cues,
                        x.playlists,
                        x.availability,
                        x.write_status
                    );
                    for w in x.warnings.iter().take(10) {
                        t += &format!("  warning: {w}\n");
                    }
                }
                t += &format!(
                    "Matched {} tracks ({} ambiguous, {} suggestions to confirm); unmatched: {} rekordbox, {} djay; {} files hashed\nPlaylists paired: {}\n",
                    r.matched, r.ambiguous, r.suggestions, r.unmatched_rekordbox, r.unmatched_djay, r.files_hashed, r.playlists_paired
                );
                for n in r.notes.iter().take(20) {
                    t += &format!("  {n}\n");
                }
                t
            });
        }
        Cmd::Sync { cmd } => {
            let mut sess = Session::open(paths)?;
            match cmd {
                SyncCmd::Plan {
                    direction,
                    initial_cues,
                    initial_playlists,
                    verbose,
                } => {
                    let mut o = sess.config.sync_options();
                    o.direction = match direction {
                        DirArg::Both => Direction::Both,
                        DirArg::RekordboxToDjay => Direction::RekordboxToDjay,
                        DirArg::DjayToRekordbox => Direction::DjayToRekordbox,
                    };
                    o.initial_source_cues = initial_cues.map(Into::into);
                    o.initial_source_playlists = initial_playlists.map(Into::into);
                    let (p, _) = appsync::plan(&mut sess, o)?;
                    out.emit(&p, || {
                        let mut t = format!(
                            "Plan {}: {} operations, {} conflicts, {} blocked, {} held\n",
                            p.plan_id,
                            p.ops.len(),
                            p.conflicts.len(),
                            p.blocked.len(),
                            p.held.len()
                        );
                        let lim = if verbose { usize::MAX } else { 15 };
                        for op in p.ops.iter().take(lim) {
                            t += &format!("  -> {}: {}\n", op.target, op.action.summary());
                        }
                        for c in p.conflicts.iter().take(lim) {
                            t += &format!("  conflict {}: {}\n", c.conflict_id, c.description);
                        }
                        for b in p.blocked.iter().take(lim) {
                            t += &format!("  blocked ({}): {} — {}\n", b.target, b.summary, b.reason);
                        }
                        for n in p.notes.iter().take(lim) {
                            t += &format!("  note: {n}\n");
                        }
                        if !p.ops.is_empty() {
                            t += &format!("\nPreview only. Apply with: twolibrary sync apply --plan {}\n", p.plan_id);
                        } else {
                            t += &format!("\nNo writes needed. `twolibrary sync apply --plan {}` records the reconciled baseline.\n", p.plan_id);
                        }
                        t
                    });
                }
                SyncCmd::Apply { plan } => {
                    let r = appsync::apply(&mut sess, &plan)?;
                    out.emit(&r, || {
                        format!(
                            "Applied {} operations ({} failed); wrote: {}; backups: {}\nBaseline now covers {} entities.",
                            r.applied.len(),
                            r.failed.len(),
                            if r.sides_written.is_empty() { "nothing".into() } else { r.sides_written.join(", ") },
                            if r.backups.is_empty() { "-".into() } else { r.backups.join(", ") },
                            r.baseline_entities
                        )
                    });
                }
            }
        }
        Cmd::Demo { dir } => {
            let mut sess = Session::open(paths)?;
            twolibrary_app::demo::create(&mut sess, &dir)?;
            out.emit(&serde_json::json!({"dir": dir}), || {
                format!("demo libraries created in {}", dir.display())
            });
        }
        Cmd::Status => {
            let mut sess = Session::open(paths)?;
            let s = switch::status(&mut sess);
            out.emit(&s, || {
                format!(
                    "{:?}: {}\nrekordbox running: {:?}, djay running: {:?}",
                    s.state, s.message, s.rekordbox_running, s.djay_running
                )
            });
        }
        Cmd::Conflicts { cmd } => {
            let mut sess = Session::open(paths)?;
            match cmd {
                ConflictCmd::List => {
                    let c = sess.store.open_conflicts()?;
                    out.emit(&c, || {
                        if c.is_empty() {
                            return "No open conflicts.".into();
                        }
                        c.iter()
                            .map(|c| {
                                format!(
                                    "{}  {}\n    rekordbox: {}\n    djay: {}",
                                    c.conflict.conflict_id,
                                    c.conflict.description,
                                    c.conflict.rekordbox,
                                    c.conflict.djay
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    });
                }
                ConflictCmd::Resolve { id, keep } => {
                    appsync::resolve_conflict(&mut sess, &id, keep.into())?;
                    out.emit(&serde_json::json!({"resolved": id}), || {
                        "Resolved. Plan again to propagate the kept version.".into()
                    });
                }
            }
        }
        Cmd::Switch {
            to,
            timeout_secs,
            no_launch,
        } => {
            let mut sess = Session::open(paths)?;
            let r = switch::switch_to(
                &mut sess,
                to.into(),
                Duration::from_secs(timeout_secs),
                !no_launch,
            )?;
            out.emit(&r, || {
                format!(
                    "Switched to {} after {} ms; launched: {}\n{}",
                    r.to,
                    r.waited_ms,
                    r.launched,
                    r.notes.join("\n")
                )
            });
        }
        Cmd::Agent { poll_secs } => {
            let mut sess = Session::open(paths)?;
            let stop = std::sync::atomic::AtomicBool::new(false);
            let json = out.json;
            switch::run_agent(&mut sess, &stop, Duration::from_secs(poll_secs), |s| {
                if json {
                    println!("{}", serde_json::to_string(s).unwrap_or_default());
                } else {
                    println!("[{}] {:?}: {}", s.at, s.state, s.message);
                }
            })?;
        }
        Cmd::Xml { from, out: path } => {
            let sess = Session::open(paths)?;
            let n = appsync::export_xml(&sess, from.into(), &path)?;
            out.emit(&serde_json::json!({"tracks": n, "path": path}), || {
                format!(
                    "Wrote {} tracks to {} (not imported anywhere).",
                    n,
                    path.display()
                )
            });
        }
        Cmd::Usb { cmd } => {
            let store = paths.open_store()?;
            let cfg = twolibrary_app::Config::load(&store)?;
            match cmd {
                UsbCmd::Inspect(v) => {
                    let i = usb::inspect(&paths, &v.volume, None);
                    out.emit(&i, || {
                        let mut t = format!(
                            "{}  library folder: {}\n",
                            i.root.display(),
                            i.pioneer_dir.as_deref().unwrap_or("none")
                        );
                        if let Some(vol) = &i.volume {
                            t += &format!(
                                "  filesystem: {}, free: {} bytes\n",
                                vol.filesystem.as_deref().unwrap_or("?"),
                                vol.available_bytes.unwrap_or(0)
                            );
                        }
                        t += &format!(
                            "  OneLibrary: {}  legacy export.pdb: {}  ANLZ files: {}\n",
                            yn(i.has_onelibrary),
                            yn(i.has_legacy),
                            i.anlz_files
                        );
                        if let Some(o) = &i.onelibrary {
                            t += &format!(
                                "  OneLibrary: {} tracks, {} playlists\n",
                                o.tracks, o.playlists
                            );
                        }
                        if let Some(l) = &i.legacy {
                            t += &format!(
                                "  legacy: {} tracks, {} playlists\n",
                                l.tracks, l.playlists
                            );
                        }
                        if let Some(m) = &i.manifest {
                            t += &format!(
                                "  converted by {} on {} (plan {})\n",
                                m.generator, m.created_at, m.plan_id
                            );
                        }
                        for n in &i.notes {
                            t += &format!("  note: {n}\n");
                        }
                        t
                    });
                }
                UsbCmd::Plan {
                    v,
                    mode,
                    existing,
                    profile,
                    include_without_analysis,
                    verbose,
                } => {
                    if mode != "onelibrary-to-legacy" {
                        return Err(AppError::Blocked(format!(
                            "mode {mode} is not available; supported: onelibrary-to-legacy"
                        )));
                    }
                    let opts = twolibrary_usb::PlanOptions {
                        convert: twolibrary_usb::convert::ConvertOptions {
                            include_without_analysis,
                        },
                        existing: match existing {
                            ExistingArg::Ask => twolibrary_usb::ExistingPolicy::Ask,
                            ExistingArg::Keep => twolibrary_usb::ExistingPolicy::Keep,
                            ExistingArg::Replace => twolibrary_usb::ExistingPolicy::Replace,
                            ExistingArg::Merge => twolibrary_usb::ExistingPolicy::Merge,
                        },
                        profile: Some(profile),
                    };
                    let p = usb::plan(&paths, &store, &cfg, &v.volume, &opts, None)?;
                    out.emit(&p, || {
                        let mut t = format!("USB plan {} — {}\n", p.plan_id, p.summary());
                        t += &format!("  existing legacy library: {:?}\n", p.existing.kind);
                        let lim = if verbose { usize::MAX } else { 10 };
                        for s in p.skipped.iter().take(lim) {
                            t += &format!("  skip {:?}: {}\n", s.title, s.reason);
                        }
                        for pl in p.playlists.iter().take(lim) {
                            t += &format!("  {} {:?}: {} entries{}\n", if pl.is_folder { "folder" } else { "playlist" }, pl.path, pl.entries, if pl.dropped > 0 { format!(" ({} dropped)", pl.dropped) } else { String::new() });
                        }
                        for w in p.warnings.iter().take(lim) {
                            t += &format!("  warning: {w}\n");
                        }
                        t += "  status: EXPERIMENTAL — no physical XDJ-RR test is recorded; do not rely on this stick for a gig without testing it.\n";
                        if p.action == twolibrary_usb::plan::PlanAction::Write {
                            t += &format!("\nDry run only. Convert with: twolibrary usb apply --plan {}\n", p.plan_id);
                        }
                        t
                    });
                }
                UsbCmd::Apply { plan } => {
                    let r = usb::apply(&paths, &store, &cfg, &plan, None)?;
                    out.emit(&r, || {
                        format!(
                            "Converted: wrote {}; independent check read {} tracks and {} playlists back.{}",
                            r.wrote.join(", "),
                            r.verified_tracks,
                            r.verified_playlists,
                            r.backup_dir.as_ref().map(|b| format!("\nPrevious files saved in {b}")).unwrap_or_default()
                        )
                    });
                }
                UsbCmd::Verify(v) => {
                    let k = usb::key(&paths, None).ok();
                    let r = twolibrary_usb::verify_stick(&v.volume, k.as_ref());
                    let ok = r.ok();
                    out.emit(&r, || {
                        let mut t = format!(
                            "{}: legacy {} tracks / {} playlists; OneLibrary {:?} tracks\n",
                            if ok { "OK" } else { "PROBLEMS" },
                            r.legacy_tracks,
                            r.legacy_playlists,
                            r.onelibrary_tracks
                        );
                        for e in &r.errors {
                            t += &format!("  error: {e}\n");
                        }
                        for n in &r.notes {
                            t += &format!("  note: {n}\n");
                        }
                        t
                    });
                    if !ok {
                        return Err(AppError::Blocked("verification found problems".into()));
                    }
                }
                UsbCmd::Recover {
                    v,
                    restore_backup,
                    yes,
                } => {
                    let r = twolibrary_usb::recover(&v.volume)?;
                    if restore_backup {
                        if !yes {
                            return Err(AppError::Blocked("restoring replaces the legacy library with the backup; add --yes to confirm".into()));
                        }
                        twolibrary_usb::apply::restore_backup(&v.volume)?;
                    }
                    out.emit(&r, || {
                        format!(
                            "{r:?}{}",
                            if restore_backup {
                                "\nBackup restored."
                            } else {
                                ""
                            }
                        )
                    });
                }
                UsbCmd::Eject(v) => {
                    let msg = usb::eject(&v.volume)?;
                    out.emit(&serde_json::json!({"ejected": v.volume}), || {
                        format!("Ejected. {msg}")
                    });
                }
                UsbCmd::Profiles => {
                    let p = twolibrary_usb_device::profiles::all();
                    out.emit(&p, || serde_json::to_string_pretty(&p).unwrap());
                }
            }
        }
        Cmd::Recover { side, restore, yes } => {
            let sess = Session::open(paths)?;
            let side: Side = side.into();
            let db = match side {
                Side::Rekordbox => sess.config.rekordbox_db_or_err()?.to_path_buf(),
                Side::Djay => sess.config.djay_db_or_err()?.to_path_buf(),
            };
            let key = if side == Side::Rekordbox {
                sess.rb_key(&db)?
            } else {
                None
            };
            let r = twolibrary_platform::txn::recover_journal(
                &sess.paths.journal_dir(),
                &db,
                key.as_ref(),
            )?;
            if restore {
                if !yes {
                    return Err(AppError::Blocked("restoring replaces the library with the backup; quit the app and add --yes".into()));
                }
                let j = twolibrary_platform::txn::pending_journal(&sess.paths.journal_dir(), &db)
                    .ok_or_else(|| AppError::Blocked("no pending journal".into()))?;
                let safety = twolibrary_platform::txn::restore_backup(
                    appsync::dj_app(side),
                    sess.probe.as_ref(),
                    &db,
                    &j.backup,
                    &sess.paths.backups(side.as_str()).join("pre-restore"),
                )?;
                sess.store.journal("restore", &safety)?;
            }
            out.emit(&r, || format!("{r:?}"));
        }
        Cmd::Journal { limit } => {
            let store = paths.open_store()?;
            let j = store.recent_journal(limit)?;
            out.emit(&j, || {
                j.iter()
                    .map(|e| format!("{}  {}  {}", e.at, e.kind, e.json))
                    .collect::<Vec<_>>()
                    .join("\n")
            });
        }
        Cmd::Compat => {
            let reg = twolibrary_core::compat::CompatRegistry::embedded()?;
            let v = serde_json::json!({"registry": reg, "profiles": twolibrary_usb_device::profiles::all()});
            out.emit(&v, || {
                format!(
                    "Compatibility registry: {} validated app builds.{}\nUSB hardware profiles: {}",
                    reg.entries.len(),
                    if reg.entries.is_empty() {
                        " All desktop writes are disabled."
                    } else {
                        ""
                    },
                    twolibrary_usb_device::profiles::all()
                        .iter()
                        .map(|p| format!("{} ({})", p.name, p.status))
                        .collect::<Vec<_>>()
                        .join("; ")
                )
            });
        }
    }
    Ok(())
}

fn yn(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("TWOLIBRARY_LOG")
                .unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let json = cli.json;
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if json {
                println!("{}", serde_json::json!({"error": e.to_string()}));
            } else {
                eprintln!("twolibrary: {e}");
            }
            ExitCode::from(match e {
                AppError::PerformanceLock | AppError::Blocked(_) => 3,
                AppError::Config(_) => 2,
                _ => 1,
            })
        }
    }
}
