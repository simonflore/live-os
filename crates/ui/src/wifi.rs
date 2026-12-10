// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Wi-Fi through connman, the unit's own network service (the stock MPC app uses it too), over
//! the system D-Bus. Seen 2026-12-08: connmand and wpa_supplicant run on the unit, saved
//! networks are in /var/lib/connman, which is the /data partition. Listing and scanning write
//! nothing; joining a new network or forgetting one makes connman write there, as the stock app
//! does. Ours: 2026-12-08.
//!
//! Every call blocks: run them off the UI thread.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

/// Joining and forgetting networks write to /data (connman's saved networks), as the stock app
/// does. Ours: on (2026-12-08).
pub const JOIN_ALLOWED: bool = true;

/// A network as connman lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Net {
    /// connman's service path, to connect or forget.
    pub path: String,
    pub name: String,
    /// "idle", "association", "configuration", "ready", "online", "failure", "disconnect".
    pub state: String,
    /// 0..100.
    pub strength: u8,
    /// Needs a password.
    pub secured: bool,
    /// connman knows it (saved): it joins without a password.
    pub saved: bool,
}

impl Net {
    pub fn connected(&self) -> bool {
        self.state == "ready" || self.state == "online"
    }
}

fn manager(c: &Connection) -> Result<Proxy<'_>, String> {
    Proxy::new(c, "net.connman", "/", "net.connman.Manager").map_err(|e| e.to_string())
}

fn system() -> Result<Connection, String> {
    Connection::system().map_err(|e| format!("Wi-Fi not available here ({e})"))
}

/// The Wi-Fi networks in reach and saved, strongest first (connman's order: connected first).
pub fn networks() -> Result<Vec<Net>, String> {
    let c = system()?;
    let services: Vec<(OwnedObjectPath, HashMap<String, OwnedValue>)> = manager(&c)?.call("GetServices", &()).map_err(|e| e.to_string())?;
    Ok(services.into_iter().filter_map(|(p, props)| parse(p.as_str(), &props)).collect())
}

fn parse(path: &str, props: &HashMap<String, OwnedValue>) -> Option<Net> {
    let s = |k: &str| props.get(k).and_then(|v| String::try_from(v.clone()).ok()).unwrap_or_default();
    if s("Type") != "wifi" {
        return None;
    }
    let name = s("Name");
    if name.is_empty() {
        return None; // a hidden network
    }
    let strength = props.get("Strength").and_then(|v| u8::try_from(v.clone()).ok()).unwrap_or(0);
    let saved = props.get("Favorite").and_then(|v| bool::try_from(v.clone()).ok()).unwrap_or(false);
    let security: Vec<String> = props.get("Security").and_then(|v| Vec::<String>::try_from(v.clone()).ok()).unwrap_or_default();
    let secured = security.iter().any(|x| x != "none");
    Some(Net { path: path.to_string(), name, state: s("State"), strength, secured, saved })
}

/// Asks the Wi-Fi to look for networks again (a few seconds).
pub fn scan() -> Result<(), String> {
    let c = system()?;
    let p = Proxy::new(&c, "net.connman", "/net/connman/technology/wifi", "net.connman.Technology").map_err(|e| e.to_string())?;
    p.call::<_, _, ()>("Scan", &()).map_err(|e| e.to_string())
}

/// connman asks its agent for what a network needs: we answer with the password given.
struct Agent {
    passphrase: Arc<Mutex<Option<String>>>,
}

#[zbus::interface(name = "net.connman.Agent")]
impl Agent {
    fn release(&self) {}
    fn report_error(&self, _service: OwnedObjectPath, _error: String) {}
    fn cancel(&self) {}
    fn request_input(&self, _service: OwnedObjectPath, fields: HashMap<String, OwnedValue>) -> zbus::fdo::Result<HashMap<String, OwnedValue>> {
        let mut out = HashMap::new();
        if fields.contains_key("Passphrase") {
            let Some(p) = self.passphrase.lock().unwrap().take() else { // once: a wrong password must not loop
                return Err(zbus::fdo::Error::Failed("no password".into()));
            };
            out.insert("Passphrase".to_string(), OwnedValue::try_from(Value::from(p)).map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?);
        }
        Ok(out)
    }
}

const AGENT_PATH: &str = "/mpc/live/agent";

/// Joins `path`, with `passphrase` when connman asks for one (a new secured network). Saved
/// networks need none. Writes connman's saved networks (/data): only with `JOIN_ALLOWED`.
pub fn connect(path: &str, passphrase: Option<String>) -> Result<(), String> {
    if !JOIN_ALLOWED {
        return Err("Joining networks from Live OS is not switched on yet".into());
    }
    let c = system()?;
    let pass = Arc::new(Mutex::new(passphrase));
    c.object_server().at(AGENT_PATH, Agent { passphrase: pass }).map_err(|e| e.to_string())?;
    let m = manager(&c)?;
    let agent = zbus::zvariant::ObjectPath::try_from(AGENT_PATH).map_err(|e| e.to_string())?;
    m.call::<_, _, ()>("RegisterAgent", &(&agent,)).map_err(|e| e.to_string())?;
    let svc = Proxy::new(&c, "net.connman", path.to_string(), "net.connman.Service").map_err(|e| e.to_string())?;
    let r = svc.call::<_, _, ()>("Connect", &()).map_err(|e| friendly(&e.to_string()));
    let _ = m.call::<_, _, ()>("UnregisterAgent", &(&agent,));
    std::thread::sleep(Duration::from_millis(50));
    r
}

/// Forgets a saved network (connman removes it from /data). Only with `JOIN_ALLOWED`.
pub fn forget(path: &str) -> Result<(), String> {
    if !JOIN_ALLOWED {
        return Err("Forgetting networks from Live OS is not switched on yet".into());
    }
    let c = system()?;
    let svc = Proxy::new(&c, "net.connman", path.to_string(), "net.connman.Service").map_err(|e| e.to_string())?;
    svc.call::<_, _, ()>("Remove", &()).map_err(|e| e.to_string())
}

fn friendly(e: &str) -> String {
    if e.contains("invalid-key") || e.contains("InvalidArguments") {
        "Wrong password".into()
    } else if e.contains("AlreadyConnected") {
        "Already connected".into()
    } else if e.contains("Timeout") || e.contains("timed out") {
        "No answer from the network".into()
    } else {
        format!("Could not join: {e}")
    }
}

/// Bars for a strength, 0..4.
pub fn bars(strength: u8) -> i32 {
    match strength {
        0..=19 => 0,
        20..=39 => 1,
        40..=59 => 2,
        60..=79 => 3,
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(kind: &str, name: &str, strength: u8, fav: bool, sec: &[&str]) -> HashMap<String, OwnedValue> {
        let mut m = HashMap::new();
        m.insert("Type".into(), OwnedValue::try_from(Value::from(kind.to_string())).unwrap());
        m.insert("Name".into(), OwnedValue::try_from(Value::from(name.to_string())).unwrap());
        m.insert("State".into(), OwnedValue::try_from(Value::from("idle".to_string())).unwrap());
        m.insert("Strength".into(), OwnedValue::from(strength));
        m.insert("Favorite".into(), OwnedValue::from(fav));
        let sec: Vec<String> = sec.iter().map(|s| s.to_string()).collect();
        m.insert("Security".into(), OwnedValue::try_from(Value::from(sec)).unwrap());
        m
    }

    #[test]
    fn connman_services_become_networks_and_hidden_or_wired_ones_stay_out() {
        let n = parse("/net/connman/service/wifi_x", &props("wifi", "Home", 73, true, &["psk"])).unwrap();
        assert_eq!((n.name.as_str(), n.strength, n.saved, n.secured), ("Home", 73, true, true));
        assert!(!parse("/s", &props("wifi", "Cafe", 40, false, &["none"])).unwrap().secured);
        assert_eq!(parse("/s", &props("wifi", "", 40, false, &["psk"])), None, "hidden");
        assert_eq!(parse("/s", &props("ethernet", "Wired", 0, true, &[])), None);
        assert_eq!((bars(10), bars(45), bars(73), bars(95)), (0, 2, 3, 4));
    }
}
