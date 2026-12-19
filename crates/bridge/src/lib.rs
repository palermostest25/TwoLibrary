//! C ABI for the native apps. See `include/twolibrary.h`.
//!
//! One JSON-in/JSON-out entry point keeps the surface small and versioned;
//! panics never cross the boundary.

use serde::Deserialize;
use serde_json::{json, Value};
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use twolibrary_app::config::Paths;
use twolibrary_app::sync::{self as appsync, Session};
use twolibrary_app::{switch, usb, AppError};
use twolibrary_core::model::Side;
use twolibrary_platform::sqlite::Passphrase;

pub const ABI_VERSION: u32 = 1;

#[derive(Deserialize, Default)]
struct Keys {
    rekordbox: Option<String>,
    onelibrary: Option<String>,
}

#[derive(Deserialize)]
struct Request {
    cmd: String,
    #[serde(default)]
    data_dir: Option<PathBuf>,
    #[serde(default)]
    keys: Keys,
    #[serde(default)]
    args: Value,
}

fn side(v: &Value) -> Result<Side, AppError> {
    match v.as_str() {
        Some("rekordbox") => Ok(Side::Rekordbox),
        Some("djay") => Ok(Side::Djay),
        _ => Err(AppError::Config(
            "side must be \"rekordbox\" or \"djay\"".into(),
        )),
    }
}

fn s(v: &Value, k: &str) -> Result<String, AppError> {
    v.get(k)
        .and_then(|x| x.as_str())
        .map(String::from)
        .ok_or_else(|| AppError::Config(format!("missing argument {k}")))
}

fn paths(r: &Request) -> Paths {
    r.data_dir
        .clone()
        .map(Paths::new)
        .unwrap_or_else(Paths::default_location)
}

fn session(r: &Request) -> Result<Session, AppError> {
    let mut sess = Session::open(paths(r))?;
    sess.rekordbox_key = r.keys.rekordbox.clone().map(Passphrase);
    Ok(sess)
}

fn usb_key(r: &Request) -> Option<Passphrase> {
    r.keys.onelibrary.clone().map(Passphrase)
}

fn dispatch(r: Request) -> Result<Value, AppError> {
    let a = &r.args;
    Ok(match r.cmd.as_str() {
        "version" => json!({"abi": ABI_VERSION, "version": env!("CARGO_PKG_VERSION")}),
        "doctor" => {
            let p = paths(&r);
            let store = p.open_store()?;
            let cfg = twolibrary_app::Config::load(&store)?;
            serde_json::to_value(twolibrary_app::doctor::doctor(&p, &cfg))?
        }
        "status" => serde_json::to_value(switch::status(&mut session(&r)?))?,
        "config_get" => serde_json::to_value(&session(&r)?.config)?,
        "config_set" => {
            let mut sess = session(&r)?;
            let mut cur = serde_json::to_value(&sess.config)?;
            if let (Some(obj), Some(patch)) = (cur.as_object_mut(), a.as_object()) {
                for (k, v) in patch {
                    obj.insert(k.clone(), v.clone());
                }
            }
            sess.config = serde_json::from_value(cur)?;
            sess.save_config()?;
            serde_json::to_value(&sess.config)?
        }
        "scan" => serde_json::to_value(appsync::scan(&mut session(&r)?)?.report)?,
        "sync_plan" => {
            let mut sess = session(&r)?;
            let mut o = sess.config.sync_options();
            if let Some(v) = a.get("initial_cues").filter(|v| !v.is_null()) {
                o.initial_source_cues = Some(side(v)?);
            }
            if let Some(v) = a.get("initial_playlists").filter(|v| !v.is_null()) {
                o.initial_source_playlists = Some(side(v)?);
            }
            let first_sync = {
                let b = sess.store.baseline()?;
                b.cues.is_empty() && b.playlists.is_empty()
            };
            let (p, rep) = appsync::plan(&mut sess, o)?;
            let ops_view: Vec<Value> = p
                .ops
                .iter()
                .map(|o| {
                    let (domain, kind) = match o.action {
                        twolibrary_core::plan::Action::RegisterTrack {
                            materialize_only, ..
                        } => (
                            "tracks",
                            if materialize_only {
                                "materialize"
                            } else {
                                "import"
                            },
                        ),
                        twolibrary_core::plan::Action::UpdateCues { .. } => ("cues", "cues"),
                        twolibrary_core::plan::Action::CreatePlaylist { .. } => {
                            ("playlists", "create")
                        }
                        twolibrary_core::plan::Action::RepairPlaylist { .. } => {
                            ("playlists", "repair")
                        }
                        twolibrary_core::plan::Action::SetPlaylistEntries { .. } => {
                            ("playlists", "update")
                        }
                        twolibrary_core::plan::Action::RenamePlaylist { .. } => {
                            ("playlists", "rename")
                        }
                        twolibrary_core::plan::Action::MovePlaylist { .. } => ("playlists", "move"),
                        twolibrary_core::plan::Action::DeletePlaylist { .. } => {
                            ("playlists", "delete")
                        }
                    };
                    json!({
                        "op_id": o.op_id,
                        "target": o.target,
                        "summary": o.display_summary(),
                        "reason": o.reason,
                        "domain": domain,
                        "kind": kind,
                        "repair": kind == "repair",
                    })
                })
                .collect();
            let permanent_limits = p
                .blocked
                .iter()
                .filter(|b| switch::is_permanent_limit(b))
                .count();
            let rb_running = sess.probe.is_running(appsync::dj_app(Side::Rekordbox)).ok();
            let dj_running = sess.probe.is_running(appsync::dj_app(Side::Djay)).ok();
            json!({
                "plan": p,
                "scan": rep,
                "ops_view": ops_view,
                "first_sync": first_sync,
                "direction": sess.config.direction,
                "playlist_direction": sess.config.playlist_direction(),
                "rekordbox_running": rb_running,
                "djay_running": dj_running,
                "performance_lock": sess.config.performance_lock,
                "permanent_limits": permanent_limits,
            })
        }
        "sync_apply" => {
            serde_json::to_value(appsync::apply(&mut session(&r)?, &s(a, "plan_id")?)?)?
        }
        "pair_tracks" => {
            let pairs: Vec<(String, String)> = a
                .get("pairs")
                .and_then(|v| v.as_array())
                .map(|l| {
                    l.iter()
                        .filter_map(|p| {
                            Some((
                                p.get("rekordbox")?.as_str()?.to_string(),
                                p.get("djay")?.as_str()?.to_string(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({"paired": appsync::pair_tracks(&mut session(&r)?, &pairs)?})
        }
        "conflicts" => serde_json::to_value(session(&r)?.store.open_conflicts()?)?,
        "resolve_conflict" => {
            appsync::resolve_conflict(&mut session(&r)?, &s(a, "conflict_id")?, side(&a["keep"])?)?;
            json!({"resolved": true})
        }
        // {"choices": [{"conflict_id": "...", "keep": "rekordbox"|"djay"}, ...]}
        "resolve_conflicts" => {
            let mut choices = Vec::new();
            for c in a
                .get("choices")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
            {
                choices.push((s(&c, "conflict_id")?, side(&c["keep"])?));
            }
            appsync::resolve_conflicts(&mut session(&r)?, &choices)?;
            json!({"resolved": choices.len()})
        }
        "reset_decisions" => {
            let sess = session(&r)?;
            let empty: std::collections::BTreeMap<String, Side> = Default::default();
            sess.store.set_setting("initial_decisions", &empty)?;
            json!({"reset": true})
        }
        "switch" => {
            let secs = a
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(600);
            let launch = a.get("launch").and_then(|v| v.as_bool()).unwrap_or(true);
            serde_json::to_value(switch::switch_to(
                &mut session(&r)?,
                side(&a["to"])?,
                Duration::from_secs(secs),
                launch,
            )?)?
        }
        "xml_export" => {
            let n = appsync::export_xml(
                &session(&r)?,
                side(&a["from"])?,
                &PathBuf::from(s(a, "out")?),
            )?;
            json!({"tracks": n})
        }
        "diagnostics" => json!({"text": twolibrary_app::diagnostics::report(&mut session(&r)?)}),
        "usb_volumes" => serde_json::to_value(usb::list_volumes())?,
        "usb_convert" => {
            let p = paths(&r);
            let store = p.open_store()?;
            let cfg = twolibrary_app::Config::load(&store)?;
            let opts: twolibrary_usb::PlanOptions = match a.get("options") {
                Some(o) if !o.is_null() => serde_json::from_value(o.clone())?,
                _ => twolibrary_usb::PlanOptions {
                    profile: Some("xdj-rr".into()),
                    ..Default::default()
                },
            };
            let (plan, report) = usb::convert(
                &p,
                &store,
                &cfg,
                &PathBuf::from(s(a, "volume")?),
                &opts,
                usb_key(&r),
            )?;
            json!({"plan": plan, "report": report})
        }
        "library_browse" => serde_json::to_value(twolibrary_app::browse::browse(
            &session(&r)?,
            side(&a["side"])?,
        )?)?,
        "backups" => serde_json::to_value(twolibrary_app::browse::list_backups(&session(&r)?))?,
        "backup_restore" => {
            let sess = session(&r)?;
            let safety = twolibrary_app::browse::restore(
                &sess,
                side(&a["side"])?,
                &PathBuf::from(s(a, "dir")?),
            )?;
            json!({"restored": true, "previous_files_saved_in": safety})
        }
        "library_candidates" => json!({
            "rekordbox": twolibrary_platform::apps::rekordbox_db_candidates().into_iter().filter(|p| p.is_file()).collect::<Vec<_>>(),
            "djay": twolibrary_platform::apps::djay_db_candidates().into_iter().filter(|p| p.is_file()).collect::<Vec<_>>(),
            "rekordbox_installed": twolibrary_platform::apps::find_rekordbox(),
            "djay_installed": twolibrary_platform::apps::find_djay(),
        }),
        "usb_inspect" => serde_json::to_value(usb::inspect(
            &paths(&r),
            &PathBuf::from(s(a, "volume")?),
            usb_key(&r),
        ))?,
        "usb_plan" => {
            let p = paths(&r);
            let store = p.open_store()?;
            let cfg = twolibrary_app::Config::load(&store)?;
            let opts: twolibrary_usb::PlanOptions = match a.get("options") {
                Some(o) if !o.is_null() => serde_json::from_value(o.clone())?,
                _ => twolibrary_usb::PlanOptions {
                    profile: Some("xdj-rr".into()),
                    ..Default::default()
                },
            };
            serde_json::to_value(usb::plan(
                &p,
                &store,
                &cfg,
                &PathBuf::from(s(a, "volume")?),
                &opts,
                usb_key(&r),
            )?)?
        }
        "usb_apply" => {
            let p = paths(&r);
            let store = p.open_store()?;
            let cfg = twolibrary_app::Config::load(&store)?;
            serde_json::to_value(usb::apply(
                &p,
                &store,
                &cfg,
                &s(a, "plan_id")?,
                usb_key(&r),
            )?)?
        }
        "usb_verify" => {
            let k = usb::key(&paths(&r), usb_key(&r)).ok();
            let v = twolibrary_usb::verify_stick(&PathBuf::from(s(a, "volume")?), k.as_ref());
            json!({"ok": v.ok(), "report": v})
        }
        "usb_recover" => {
            serde_json::to_value(twolibrary_usb::recover(&PathBuf::from(s(a, "volume")?))?)?
        }
        "usb_eject" => json!({"message": usb::eject(&PathBuf::from(s(a, "volume")?))?}),
        "journal" => {
            let n = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
            serde_json::to_value(paths(&r).open_store()?.recent_journal(n)?)?
        }
        "profiles" => serde_json::to_value(twolibrary_usb_device::profiles::all())?,
        other => return Err(AppError::Config(format!("unknown command {other}"))),
    })
}

thread_local! {
    static LAST_PANIC: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Handle a JSON request; used by the C ABI and by tests.
pub fn call_json(request: &str) -> String {
    // Record where a panic happened so the message can say so.
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let msg = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_default();
            let at = info
                .location()
                .map(|l| format!("{}:{}", l.file(), l.line()))
                .unwrap_or_default();
            LAST_PANIC.with(|p| *p.borrow_mut() = format!("{msg} at {at}"));
            eprintln!("TwoLibrary panic: {msg} at {at}");
        }));
    });
    let res = std::panic::catch_unwind(|| match serde_json::from_str::<Request>(request) {
        Ok(r) => dispatch(r).map_err(|e| e.to_string()),
        Err(e) => Err(format!("bad request: {e}")),
    });
    let v = match res {
        Ok(Ok(v)) => json!({"ok": true, "result": v}),
        Ok(Err(e)) => json!({"ok": false, "error": e}),
        Err(_) => {
            let detail = LAST_PANIC.with(|p| p.borrow().clone());
            json!({"ok": false, "error": format!("TwoLibrary hit an internal error. Please send this message to the developer: {detail}")})
        }
    };
    v.to_string()
}

fn to_c(s: String) -> *mut c_char {
    CString::new(s.replace('\0', ""))
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "C" fn tl_abi_version() -> u32 {
    ABI_VERSION
}

/// # Safety
/// `request` must be a valid NUL-terminated UTF-8 string or NULL.
#[no_mangle]
pub unsafe extern "C" fn tl_call(request: *const c_char) -> *mut c_char {
    if request.is_null() {
        return to_c(json!({"ok": false, "error": "null request"}).to_string());
    }
    let req = unsafe { CStr::from_ptr(request) }
        .to_string_lossy()
        .into_owned();
    to_c(call_json(&req))
}

/// # Safety
/// `s` must come from `tl_call` and must not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn tl_free(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

struct Agent {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct SendPtr(*mut c_void);
unsafe impl Send for SendPtr {}

/// # Safety
/// `request` as for `tl_call`; `callback` must be safe to call from another
/// thread with `context` until `tl_agent_stop` returns.
#[no_mangle]
pub unsafe extern "C" fn tl_agent_start(
    request: *const c_char,
    callback: Option<extern "C" fn(*const c_char, *mut c_void)>,
    context: *mut c_void,
) -> *mut c_void {
    let req = if request.is_null() {
        "{\"cmd\":\"agent\"}".to_string()
    } else {
        unsafe { CStr::from_ptr(request) }
            .to_string_lossy()
            .into_owned()
    };
    let Ok(r) = serde_json::from_str::<Request>(&req) else {
        return std::ptr::null_mut();
    };
    let Ok(mut sess) = session(&r) else {
        return std::ptr::null_mut();
    };
    let poll = r
        .args
        .get("poll_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(3);
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let ctx = SendPtr(context);
    let thread = std::thread::spawn(move || {
        let ctx = ctx;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let res = switch::run_agent(&mut sess, &stop2, Duration::from_secs(poll), |st| {
                if let Some(cb) = callback {
                    if let Ok(c) = CString::new(serde_json::to_string(st).unwrap_or_default()) {
                        cb(c.as_ptr(), ctx.0);
                    }
                }
            });
            if let (Err(e), Some(cb)) = (res, callback) {
                if let Ok(c) =
                    CString::new(json!({"state": "blocked", "message": e.to_string()}).to_string())
                {
                    cb(c.as_ptr(), ctx.0);
                }
            }
        }));
    });
    Box::into_raw(Box::new(Agent {
        stop,
        thread: Some(thread),
    })) as *mut c_void
}

/// # Safety
/// `handle` must come from `tl_agent_start` and is invalid afterwards.
#[no_mangle]
pub unsafe extern "C" fn tl_agent_stop(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    let mut a = unsafe { Box::from_raw(handle as *mut Agent) };
    a.stop.store(true, Ordering::Relaxed);
    if let Some(t) = a.thread.take() {
        let _ = t.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_calls() {
        let d = tempfile::tempdir().unwrap();
        let dd = d.path().to_string_lossy();
        let v: Value = serde_json::from_str(&call_json(r#"{"cmd":"version"}"#)).unwrap();
        assert_eq!(v["result"]["abi"], 1);
        let v: Value = serde_json::from_str(&call_json(&format!(
            r#"{{"cmd":"config_set","data_dir":{dd:?},"args":{{"auto_sync":true}}}}"#
        )))
        .unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["result"]["auto_sync"], true);
        let v: Value = serde_json::from_str(&call_json(&format!(
            r#"{{"cmd":"status","data_dir":{dd:?}}}"#
        )))
        .unwrap();
        assert_eq!(
            v["result"]["state"], "blocked",
            "no libraries configured: {v}"
        );
        let v: Value = serde_json::from_str(&call_json("not json")).unwrap();
        assert_eq!(v["ok"], false);
        let v: Value = serde_json::from_str(&call_json(r#"{"cmd":"nope"}"#)).unwrap();
        assert_eq!(v["ok"], false);
    }

    #[test]
    fn usb_convert_and_volumes() {
        let stick = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        twolibrary_usb::testkit::make_onelibrary_stick(stick.path(), &Default::default()).unwrap();
        let req = json!({
            "cmd": "usb_convert",
            "data_dir": home.path(),
            "keys": {"onelibrary": twolibrary_usb::testkit::TEST_PASSPHRASE},
            "args": {"volume": stick.path()},
        });
        let v: Value = serde_json::from_str(&call_json(&req.to_string())).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["result"]["report"]["verified_tracks"], 4);
        assert_eq!(v["result"]["plan"]["tracks"][0]["title"], "Tone 1");
        let again: Value = serde_json::from_str(&call_json(&req.to_string())).unwrap();
        assert_eq!(again["result"]["plan"]["action"], "up_to_date");
        assert!(again["result"]["report"].is_null());
        let v: Value = serde_json::from_str(&call_json(r#"{"cmd":"usb_volumes"}"#)).unwrap();
        assert_eq!(v["ok"], true);
        let s = twolibrary_app::usb::summarize_volume(stick.path());
        assert!(s.has_onelibrary && s.has_legacy && s.converted);
    }

    #[test]
    fn c_abi_round_trip() {
        let req = CString::new(r#"{"cmd":"version"}"#).unwrap();
        unsafe {
            let out = tl_call(req.as_ptr());
            let s = CStr::from_ptr(out).to_string_lossy().into_owned();
            tl_free(out);
            assert!(s.contains("\"abi\":1"));
            tl_free(std::ptr::null_mut());
            let null = tl_call(std::ptr::null());
            tl_free(null);
        }
        assert_eq!(tl_abi_version(), 1);
    }

    #[test]
    fn sync_plan_fields_direction_off_and_reset_decisions() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("data");
        {
            let mut sess = Session::open(Paths::new(data.clone())).unwrap();
            twolibrary_app::demo::create(&mut sess, &d.path().join("demo")).unwrap();
        }
        let req = json!({
            "cmd": "sync_plan",
            "data_dir": data,
            "args": {},
        });
        let v: Value = serde_json::from_str(&call_json(&req.to_string())).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        let res = &v["result"];
        assert!(res["playlist_direction"].is_string());
        assert!(res["performance_lock"].is_boolean());
        let ops = res["ops_view"].as_array().unwrap();
        assert!(!ops.is_empty(), "{res}");
        assert!(ops[0]["kind"].is_string());
        assert!(ops[0]["repair"].is_boolean());
        assert!(ops
            .iter()
            .any(|o| o["summary"].as_str().unwrap_or("").contains("Warm Up")));
        assert!(ops
            .iter()
            .any(|o| o["domain"] == "tracks" && o["kind"] == "import"));

        // Turn both cues and playlists Off via config_set -> sync_plan yields 0 ops.
        let off = json!({
            "cmd": "config_set",
            "data_dir": data,
            "args": {"direction": "off", "playlist_direction": "off"},
        });
        let v: Value = serde_json::from_str(&call_json(&off.to_string())).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        let v: Value = serde_json::from_str(&call_json(&req.to_string())).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert!(v["result"]["ops_view"].as_array().unwrap().is_empty());

        // reset_decisions succeeds cleanly.
        let reset = json!({
            "cmd": "reset_decisions",
            "data_dir": data,
            "args": {},
        });
        let v: Value = serde_json::from_str(&call_json(&reset.to_string())).unwrap();
        assert_eq!(v["ok"], true, "{v}");
    }
}
