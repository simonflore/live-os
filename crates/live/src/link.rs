// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What the brain and the engine say to each other when they are two processes.
//!
//! Ours (2026-12-10): `lived` is the engine (the render loop, the plugin hosts, MIDI) and starts
//! `lived --brain` as its child (the set, the sounds, the screen's socket). The fast paths stay
//! what they were, lock-free rings and meters, now in memory both map (`lived`'s `Shared`). This
//! module is the slow path beside them: one socket on which the brain asks and the engine
//! answers, for what cannot ride in a ring: a plugin to start (a path and a saved sound), a
//! sample kit (audio), a song's parts, the names of the MIDI devices.
//!
//! One `Ask`, one `Tell`, in order: a JSON line each, and after a `Kit` line the audio of the
//! buffers it brings, raw. The brain waits for the answer, so a host it has just assigned reads
//! as loading, never as what the slot held before.
//!
//! A kit or a song's parts are built in the engine's process and go to the render loop as an
//! address there, a handle to the brain: it puts the handle in the ring where the address used
//! to go, and hands it back when the render loop retires it.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;

use engine::sampler::{Buf, Kit, Mode, Pad};
use serde::{Deserialize, Serialize};
use vst2::PluginState;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Ask {
    /// Start `plugin` on the slot with this sound. `adopt`: the brain has just started beside
    /// an engine that was already playing; a slot that runs exactly this is left as it is.
    Assign { slot: usize, plugin: PathBuf, state: PluginState, env: Option<Vec<(String, String)>>, adopt: bool },
    Release { slot: usize },
    /// The sound a restart of the slot's host comes back with.
    Remember { slot: usize, state: PluginState },
    Restart { slot: usize },
    /// The brain that started beside a playing engine has asked for all it plays now: the
    /// slots it did not ask for are let go.
    Adopted,
    /// A sample kit; the audio of `bufs` follows the line, in order.
    Kit(KitWire),
    Parts(Box<rig::parts::Parts>),
    /// A kit or parts the render loop has retired.
    FreeKit { handle: usize },
    FreeParts { handle: usize },
    /// The MIDI devices, and the USB audio input.
    Ports,
    Usb,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Tell {
    Done,
    /// `Assign` with `adopt`: the slot ran this already and was left alone.
    Kept(bool),
    /// `Remember`: the slot was to come back with this very sound already.
    Same(bool),
    Handle(usize),
    Ports { ports: Vec<PortWire>, gen: u64 },
    Usb { device: Option<(String, u32, u32)>, gen: u64 },
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortWire {
    pub id: u8,
    pub name: String,
    pub input: bool,
    pub output: bool,
    pub present: bool,
}

/// A kit without its audio: each pad names its buffer by number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KitWire {
    pub pads: Vec<PadWire>,
    pub sends: [f32; 2],
    pub gain: f32,
    /// The buffers this message brings: number, channels, samples. The engine keeps the ones a
    /// kit uses until a later kit does without them.
    pub bufs: Vec<(u64, u8, usize)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PadWire {
    pub buf: Option<u64>,
    pub gain: f32,
    pub speed: f32,
    pub pan: f32,
    pub mode: u8,
    pub choke: u8,
}

fn mode_code(m: Mode) -> u8 {
    match m {
        Mode::OneShot => 0,
        Mode::Hold => 1,
        Mode::Toggle => 2,
        Mode::Loop => 3,
    }
}

fn mode_of(c: u8) -> Mode {
    match c {
        1 => Mode::Hold,
        2 => Mode::Toggle,
        3 => Mode::Loop,
        _ => Mode::OneShot,
    }
}

/// The brain's side of the kits: which buffers the engine holds, by number.
#[derive(Default)]
pub struct KitSender {
    next: u64,
    /// By the buffer's address; the `Arc` is kept so the address stays its own.
    sent: HashMap<usize, (u64, Arc<Buf>)>,
}

impl KitSender {
    /// The kit for the wire, and the buffers the engine does not have yet.
    pub fn wire(&mut self, kit: &Kit) -> (KitWire, Vec<Arc<Buf>>) {
        let mut new = Vec::new();
        let mut now: HashMap<usize, (u64, Arc<Buf>)> = HashMap::new();
        let mut bufs = Vec::new();
        let pads = kit
            .pads
            .iter()
            .map(|p| {
                let buf = p.buf.as_ref().map(|b| {
                    let key = Arc::as_ptr(b) as usize;
                    if let Some((id, _)) = now.get(&key) {
                        return *id;
                    }
                    let id = match self.sent.get(&key) {
                        Some((id, _)) => *id,
                        None => {
                            self.next += 1;
                            bufs.push((self.next, b.chans, b.data.len()));
                            new.push(b.clone());
                            self.next
                        }
                    };
                    now.insert(key, (id, b.clone()));
                    id
                });
                PadWire { buf, gain: p.gain, speed: p.speed, pan: p.pan, mode: mode_code(p.mode), choke: p.choke }
            })
            .collect();
        self.sent = now;
        (KitWire { pads, sends: kit.sends, gain: kit.gain, bufs }, new)
    }
}

/// The engine's side of the kits: the buffers the last kit used.
#[derive(Default)]
pub struct KitReceiver {
    held: HashMap<u64, Arc<Buf>>,
}

impl KitReceiver {
    /// A buffer the wire brought never holds more than this (ten minutes of stereo).
    pub const MAX_SAMPLES: usize = 2 * 44100 * 600;

    /// The kit, from the wire and the audio that followed it. Err: a pad names a buffer the
    /// engine was never sent.
    pub fn build(&mut self, w: KitWire, audio: Vec<Buf>) -> Result<Box<Kit>, String> {
        for ((id, ..), b) in w.bufs.iter().zip(audio) {
            self.held.insert(*id, Arc::new(b));
        }
        let mut used: HashMap<u64, Arc<Buf>> = HashMap::new();
        let mut pads = Vec::with_capacity(w.pads.len());
        for p in &w.pads {
            let buf = match p.buf {
                None => None,
                Some(id) => {
                    let b = self.held.get(&id).ok_or_else(|| format!("kit names buffer {id}, which was never sent"))?.clone();
                    used.insert(id, b.clone());
                    Some(b)
                }
            };
            pads.push(Pad { buf, gain: p.gain, speed: p.speed, pan: p.pan, mode: mode_of(p.mode), choke: p.choke });
        }
        self.held = used;
        Ok(Box::new(Kit { pads, sends: w.sends, gain: w.gain }))
    }
}

fn bad(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

fn write_line<T: Serialize>(w: &mut impl Write, v: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(v).map_err(bad)?;
    line.push(b'\n');
    w.write_all(&line)
}

fn read_line<T: for<'d> Deserialize<'d>>(r: &mut impl BufRead) -> io::Result<Option<T>> {
    let mut line = String::new();
    if r.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    serde_json::from_str(&line).map(Some).map_err(bad)
}

fn write_audio(w: &mut impl Write, b: &Buf) -> io::Result<()> {
    let mut bytes = Vec::with_capacity(b.data.len() * 2);
    for s in &b.data {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    w.write_all(&bytes)
}

fn read_audio(r: &mut impl Read, chans: u8, samples: usize) -> io::Result<Buf> {
    if samples > KitReceiver::MAX_SAMPLES {
        return Err(bad(format!("a buffer of {samples} samples")));
    }
    let mut bytes = vec![0u8; samples * 2];
    r.read_exact(&mut bytes)?;
    Ok(Buf { chans, data: bytes.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect() })
}

/// The brain's end of the socket.
pub struct Client {
    w: UnixStream,
    r: BufReader<UnixStream>,
    kits: KitSender,
}

impl Client {
    pub fn new(s: UnixStream) -> io::Result<Client> {
        Ok(Client { r: BufReader::new(s.try_clone()?), w: s, kits: KitSender::default() })
    }

    pub fn ask(&mut self, a: &Ask) -> io::Result<Tell> {
        write_line(&mut self.w, a)?;
        read_line(&mut self.r)?.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "the engine closed the link"))
    }

    /// Sends a kit; the engine's handle for it.
    pub fn kit(&mut self, kit: &Kit) -> io::Result<Tell> {
        let (wire, new) = self.kits.wire(kit);
        write_line(&mut self.w, &Ask::Kit(wire))?;
        for b in &new {
            write_audio(&mut self.w, b)?;
        }
        read_line(&mut self.r)?.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "the engine closed the link"))
    }
}

/// The engine's end of the socket: one brain at a time.
pub struct Server {
    w: UnixStream,
    r: BufReader<UnixStream>,
}

impl Server {
    pub fn new(s: UnixStream) -> io::Result<Server> {
        Ok(Server { r: BufReader::new(s.try_clone()?), w: s })
    }

    /// The next question, with the audio a `Kit` brings. None: the brain is gone.
    pub fn next(&mut self) -> io::Result<Option<(Ask, Vec<Buf>)>> {
        let Some(a) = read_line::<Ask>(&mut self.r)? else { return Ok(None) };
        let mut audio = Vec::new();
        if let Ask::Kit(k) = &a {
            for &(_, chans, samples) in &k.bufs {
                audio.push(read_audio(&mut self.r, chans, samples)?);
            }
        }
        Ok(Some((a, audio)))
    }

    pub fn tell(&mut self, t: &Tell) -> io::Result<()> {
        write_line(&mut self.w, t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(n: i16) -> Arc<Buf> {
        Arc::new(Buf { chans: 1, data: vec![n, n + 1, -n] })
    }

    fn kit_of(bufs: &[Option<Arc<Buf>>]) -> Kit {
        let mut k = Kit::default();
        for (i, b) in bufs.iter().enumerate() {
            k.pads[i] = Pad { buf: b.clone(), gain: 0.5, speed: 2.0, pan: -1.0, mode: Mode::Loop, choke: 3 };
        }
        k.sends = [0.1, 0.2];
        k.gain = 0.7;
        k
    }

    #[test]
    fn a_kit_crosses_the_socket_with_its_audio() {
        let (a, b) = UnixStream::pair().unwrap();
        let (mut client, mut server) = (Client::new(a).unwrap(), Server::new(b).unwrap());
        let shared = buf(7);
        let kit = kit_of(&[Some(shared.clone()), None, Some(shared.clone()), Some(buf(100))]);
        let engine = std::thread::spawn(move || {
            let mut rx = KitReceiver::default();
            let (ask, audio) = server.next().unwrap().unwrap();
            let Ask::Kit(w) = ask else { panic!("not a kit") };
            assert_eq!(audio.len(), 2, "a buffer two pads share crosses once");
            let built = rx.build(w, audio).unwrap();
            server.tell(&Tell::Handle(1)).unwrap();
            built
        });
        assert_eq!(client.kit(&kit).unwrap(), Tell::Handle(1));
        let built = engine.join().unwrap();
        assert_eq!(*built, kit);
        assert!(Arc::ptr_eq(built.pads[0].buf.as_ref().unwrap(), built.pads[2].buf.as_ref().unwrap()), "and is shared there too");
    }

    #[test]
    fn a_buffer_the_engine_holds_is_not_sent_again_and_one_no_kit_uses_is_let_go() {
        let (mut tx, mut rx) = (KitSender::default(), KitReceiver::default());
        let (a, b, c) = (buf(1), buf(2), buf(3));
        let (w1, new1) = tx.wire(&kit_of(&[Some(a.clone()), Some(b.clone())]));
        assert_eq!(new1.len(), 2);
        rx.build(w1, new1.iter().map(|x| (**x).clone()).collect()).unwrap();
        let second = kit_of(&[Some(b.clone()), Some(c.clone())]);
        let (w2, new2) = tx.wire(&second);
        assert_eq!(new2.len(), 1, "only the new one");
        assert_eq!(*rx.build(w2, new2.iter().map(|x| (**x).clone()).collect()).unwrap(), second);
        // `a` was in the first kit only: both sides forgot it, so it crosses again.
        let third = kit_of(&[Some(a.clone())]);
        let (w3, new3) = tx.wire(&third);
        assert_eq!(new3.len(), 1);
        assert_eq!(*rx.build(w3, new3.iter().map(|x| (**x).clone()).collect()).unwrap(), third);
    }

    #[test]
    fn a_kit_that_names_a_buffer_never_sent_is_refused() {
        let mut rx = KitReceiver::default();
        let w = KitWire { pads: vec![PadWire { buf: Some(9), gain: 1.0, speed: 1.0, pan: 0.0, mode: 0, choke: 0 }], sends: [0.0; 2], gain: 1.0, bufs: vec![] };
        assert!(rx.build(w, vec![]).is_err());
    }

    #[test]
    fn questions_and_answers_cross_in_order() {
        let (a, b) = UnixStream::pair().unwrap();
        let (mut client, mut server) = (Client::new(a).unwrap(), Server::new(b).unwrap());
        let state = PluginState { program: 2, chunk: Some(vec![1, 2, 3]), params: vec![(0, 0.5)] };
        let asks = [
            Ask::Assign { slot: 3, plugin: "/p/x".into(), state: state.clone(), env: Some(vec![("K".into(), "V".into())]), adopt: true },
            Ask::Remember { slot: 3, state },
            Ask::Parts(Box::default()),
            Ask::Ports,
        ];
        let want = asks.clone();
        let engine = std::thread::spawn(move || {
            for w in &want {
                let (got, audio) = server.next().unwrap().unwrap();
                assert_eq!(&got, w);
                assert!(audio.is_empty());
                server.tell(&Tell::Done).unwrap();
            }
            assert!(server.next().unwrap().is_none(), "the brain went");
        });
        for a in &asks {
            assert_eq!(client.ask(a).unwrap(), Tell::Done);
        }
        drop(client);
        engine.join().unwrap();
    }
}
