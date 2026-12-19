// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 whovian. Multiplayer code from Pocket Native, see LICENSE.
//! Download Play's copies: a host hands the child it built to one joining
//! with none, as a 3DS hands its child over, and the copy goes once the
//! child ends.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zakuro_core::folders::{self, Folders};

/// in a copy from a host, gone once its child ends. It says kept when the
/// ROM in roms was there before the copy, which then stays.
const TEMPORARY: &str = ".temporary";
/// the most a copy may be, MK7's is 117 MB.
const MAX: u64 = 1 << 30;

/// what this build is: a copy runs only on the same.
fn kind() -> String {
    format!("{} {}", env!("CARGO_PKG_VERSION"), std::env::consts::ARCH)
}

/// a child's files: its folder in Download Play's, its ROM in roms, and its
/// code.
#[derive(Clone)]
pub struct Child {
    pub dir: PathBuf,
    pub rom: PathBuf,
    pub code: PathBuf,
}

impl Child {
    /// the child id's, its code in its folder, or beside the code of the one
    /// running where the code lives apart from the games, as on Android.
    pub fn of(folders: &Folders, recompiled: &Path, id: u64) -> Self {
        let dir = folders.game(&folders::id(id));
        let code = if recompiled.file_name().is_some_and(|name| name == "title.so") { dir.join("title.so") } else { recompiled.with_file_name(format!("{id:016X}.so")) };
        Child { rom: folders.rom(&folders::id(id)), dir, code }
    }

    /// built here or copied, with its code there.
    pub fn built(&self) -> bool {
        self.rom.is_file() && self.code.is_file()
    }
}

/// hands the child out to the devices heard from, on the TCP port of the
/// number local wireless has. Answers the port.
pub fn serve(port: u16, id: u64, child: Child, allowed: Arc<Mutex<Vec<IpAddr>>>) -> std::io::Result<u16> {
    let listener = TcpListener::bind(("0.0.0.0", port))?;
    let port = listener.local_addr()?.port();
    std::thread::Builder::new().name("sugar glider".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let nearby = stream.peer_addr().is_ok_and(|peer| allowed.lock().unwrap().contains(&peer.ip()));
            let child = child.clone();
            let _ = std::thread::Builder::new().name("sugar glider".into()).spawn(move || {
                if let Err(error) = answer(stream, nearby, id, &child) {
                    log::warn!("download play: handing the child out, {error}");
                }
            });
        }
    })?;
    log::info!("download play: the child {id:016X} handed out on port {port}");
    Ok(port)
}

/// the files of a child as a copy takes them, by name.
fn files(child: &Child) -> Vec<(String, PathBuf)> {
    let mut files = vec![("title.so".to_owned(), child.code.clone()), ("game.3ds".to_owned(), child.rom.clone())];
    for name in ["name.txt", "icon.png"] {
        files.push((name.to_owned(), child.dir.join(name)));
    }
    for dir in ["vertex", "sysdata"] {
        for entry in std::fs::read_dir(child.dir.join(dir)).into_iter().flatten().flatten() {
            let name = format!("{dir}/{}", entry.file_name().to_string_lossy());
            if entry.path().is_file() && fits(&name) {
                files.push((name, entry.path()));
            }
        }
    }
    files.retain(|(_, path)| path.is_file());
    files
}

/// a name a copy may hold: its own files, and plain ones in vertex/ and sysdata/.
fn fits(name: &str) -> bool {
    let plain = |part: &str| !part.is_empty() && !part.starts_with('.') && part.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    match name.split_once('/') {
        Some(("vertex" | "sysdata", file)) => plain(file),
        Some(_) => false,
        None => ["title.so", "game.3ds", "name.txt", "icon.png"].contains(&name),
    }
}

fn answer(stream: TcpStream, nearby: bool, id: u64, child: &Child) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut line = String::new();
    BufReader::new(stream.try_clone()?).take(256).read_line(&mut line)?;
    let mut out = stream;
    let words: Vec<&str> = line.split_whitespace().collect();
    let (ask, theirs) = match words.as_slice() {
        ["PNDLP", "1", ask, want, theirs @ ..] if u64::from_str_radix(want, 16).ok() == Some(id) => (*ask, theirs.join(" ")),
        _ => return writeln!(out, "NO missing"),
    };
    let files = files(child);
    let total: u64 = files.iter().map(|(_, path)| path.metadata().map_or(0, |meta| meta.len())).sum();
    if !nearby {
        return writeln!(out, "NO refused");
    } else if theirs != kind() {
        return writeln!(out, "NO version");
    } else if !files.iter().any(|(name, _)| name == "title.so") || !files.iter().any(|(name, _)| name == "game.3ds") {
        return writeln!(out, "NO missing");
    }
    if ask != "GET" {
        return writeln!(out, "OK {total}");
    }
    log::info!("download play: the child {id:016X} goes to {}", out.peer_addr()?);
    writeln!(out, "OK {} {total}", files.len())?;
    for (name, path) in files {
        let mut file = std::fs::File::open(&path)?;
        let size = file.metadata()?.len();
        writeln!(out, "{size} {name}")?;
        let sent = std::io::copy(&mut (&mut file).take(size), &mut out)?;
        if sent != size {
            return Err(std::io::Error::other(format!("{} shrank", path.display())));
        }
    }
    out.flush()
}

/// why a copy didn't come, as Download Play's page says it.
fn why(answer: &str) -> &'static str {
    match answer {
        "NO version" => "The host has another version",
        "NO missing" => "The host has no copy to send",
        "NO refused" => "The host didn't send it",
        _ => "Download failed",
    }
}

fn ask(host: SocketAddr, id: u64, what: &str) -> Result<(BufReader<TcpStream>, Vec<u64>), &'static str> {
    let mut stream = TcpStream::connect_timeout(&host, Duration::from_secs(3)).map_err(|_| "Can't reach the host")?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    writeln!(stream, "PNDLP 1 {what} {id:016X} {}", kind()).map_err(|_| "Can't reach the host")?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    (&mut reader).take(256).read_line(&mut line).map_err(|_| "Download failed")?;
    let line = line.trim();
    let numbers = line.strip_prefix("OK ").ok_or_else(|| why(line))?.split(' ').map(str::parse).collect::<Result<Vec<u64>, _>>().map_err(|_| "Download failed")?;
    Ok((reader, numbers))
}

/// how big the host's copy of the child is.
pub fn size(host: SocketAddr, id: u64) -> Result<u64, &'static str> {
    match ask(host, id, "INFO")? {
        (_, numbers) if numbers.len() == 1 && numbers[0] <= MAX => Ok(numbers[0]),
        _ => Err("Download failed"),
    }
}

/// the host's copy of the child into its folder, marked as one to go once
/// it ends, its ROM and code where the child's go. progress has the bytes
/// come, and stops it with false.
pub fn get(host: SocketAddr, id: u64, to: &Child, progress: &dyn Fn(u64, u64) -> bool) -> Result<(), &'static str> {
    let (child, code) = (to.dir.as_path(), to.code.as_path());
    let (mut reader, numbers) = ask(host, id, "GET")?;
    let [count, total] = numbers[..] else { return Err("Download failed") };
    if total > MAX || count > 4096 {
        return Err("Download failed");
    }
    let part = child.with_extension("part");
    let _ = std::fs::remove_dir_all(&part);
    let inside = code.starts_with(child);
    let code_part = if inside { part.join("title.so") } else { code.with_extension("part") };
    let outcome = (|| -> Result<(), &'static str> {
        let failed = |_| "Download failed";
        std::fs::create_dir_all(&part).map_err(failed)?;
        std::fs::write(part.join(TEMPORARY), b"").map_err(failed)?;
        let mut done = 0;
        for _ in 0..count {
            let mut line = String::new();
            (&mut reader).take(256).read_line(&mut line).map_err(failed)?;
            let (size, name) = line.trim_end().split_once(' ').ok_or("Download failed")?;
            let size: u64 = size.parse().map_err(|_| "Download failed")?;
            if !fits(name) || done + size > total {
                return Err("Download failed");
            }
            let to = if name == "title.so" { code_part.clone() } else { part.join(name) };
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir).map_err(failed)?;
            }
            let mut file = std::fs::File::create(&to).map_err(failed)?;
            let mut left = size;
            let mut buffer = vec![0u8; 1 << 16];
            while left > 0 {
                let got = reader.read(&mut buffer[..left.min(1 << 16) as usize]).map_err(failed)?;
                if got == 0 {
                    return Err("Download failed");
                }
                file.write_all(&buffer[..got]).map_err(failed)?;
                (left, done) = (left - got as u64, done + got as u64);
                if !progress(done, total) {
                    return Err("Cancelled");
                }
            }
        }
        if !runs_here(&code_part) || !part.join("game.3ds").is_file() {
            return Err("The host's copy doesn't run here");
        }
        // Android runs code only from read-only files
        let mut read_only = std::fs::metadata(&code_part).map_err(failed)?.permissions();
        read_only.set_readonly(true);
        std::fs::set_permissions(&code_part, read_only).map_err(failed)?;
        // a ROM already in roms is never written over, nor gone with the copy
        if to.rom.exists() {
            std::fs::write(part.join(TEMPORARY), b"kept\n").map_err(failed)?;
            std::fs::remove_file(part.join("game.3ds")).map_err(failed)?;
        }
        let _ = std::fs::remove_dir_all(child);
        std::fs::rename(&part, child).map_err(failed)?;
        if !inside {
            std::fs::rename(&code_part, code).map_err(failed)?;
        }
        if !to.rom.exists() {
            std::fs::create_dir_all(to.rom.parent().unwrap_or(Path::new("."))).and_then(|()| std::fs::rename(child.join("game.3ds"), &to.rom)).map_err(failed)?;
        }
        Ok(())
    })();
    if outcome.is_err() {
        let _ = std::fs::remove_dir_all(&part);
        let _ = std::fs::remove_file(&code_part);
    }
    outcome
}

/// what a download in the background says.
pub enum Fetched {
    Size(u64),
    Progress(u64, u64),
    Done,
    Failed(&'static str),
}

/// the host's copy's size asked for, or the whole copy, in the background;
/// dropping the receiver stops it.
pub fn fetch(host: SocketAddr, id: u64, child: Child, whole: bool) -> std::sync::mpsc::Receiver<Fetched> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("sugar glider".into()).spawn(move || {
        let said = if whole {
            get(host, id, &child, &|done, size| sender.send(Fetched::Progress(done, size)).is_ok()).map(|()| Fetched::Done)
        } else {
            size(host, id).map(Fetched::Size)
        };
        let _ = sender.send(said.unwrap_or_else(Fetched::Failed));
    });
    receiver
}

/// a game hosting Download Play, its child handed out once it hosts.
#[derive(Default)]
pub struct Host {
    allowed: Arc<Mutex<Vec<IpAddr>>>,
    tried: bool,
}

impl Host {
    /// the devices nearby, the ones a copy may go to, and the child handed
    /// out the first time the game hosts.
    pub fn update(&mut self, system: &zakuro_core::System, folders: &Folders) {
        use zakuro_core::services::{dlp, uds};
        let Some(id) = dlp::hosting(system) else { return };
        *self.allowed.lock().unwrap() = uds::found(system).iter().map(|found| found.address.ip()).collect();
        let (Some(port), false) = (uds::port(system), self.tried) else { return };
        self.tried = true;
        let child = Child::of(folders, &PathBuf::from(std::env::var_os("ZAKURO_RECOMPILED").unwrap_or_default()), id);
        if !child.built() {
            log::info!("download play: no child {id:016X} here to hand out");
        } else if let Err(error) = serve(port, id, child, self.allowed.clone()) {
            log::warn!("download play: can't hand the child out, {error}");
        }
    }
}

/// a child copied from a host ended: the copy goes, its log kept in
/// Download Play's saves.
pub fn ended(folders: &Folders, id: u64, data: &Path, recompiled: &Path) {
    let child = Child::of(folders, recompiled, id);
    if !folders::is_child(&folders::id(id)) || !child.dir.join(TEMPORARY).exists() {
        return;
    }
    let kept = folders.saves(folders::DOWNLOAD_PLAY);
    let _ = std::fs::create_dir_all(&kept).and_then(|()| std::fs::copy(data.join("log.txt"), kept.join("child-log.txt")));
    forget(&child);
}

/// whether code is a library for this processor.
fn runs_here(code: &Path) -> bool {
    let mut head = [0u8; 20];
    let machine = match std::env::consts::ARCH {
        "aarch64" => 183,
        "x86_64" => 62,
        _ => return false,
    };
    std::fs::File::open(code).and_then(|mut file| file.read_exact(&mut head)).is_ok() && head[..4] == *b"\x7FELF" && u16::from_le_bytes([head[18], head[19]]) == machine
}

/// a copy from a host gone, once its child ended or was left: its code, its
/// ROM unless one was there before, and its folder, the mark last. A child
/// built here stays, and so do its saves.
pub fn forget(child: &Child) {
    let marked = child.dir.join(TEMPORARY);
    let Ok(mark) = std::fs::read(&marked) else { return };
    log::info!("download play: the copy of {} goes", child.dir.display());
    let _ = std::fs::remove_file(&child.code);
    if !mark.starts_with(b"kept") {
        let _ = std::fs::remove_file(&child.rom);
    }
    for entry in std::fs::read_dir(&child.dir).into_iter().flatten().flatten().filter(|entry| entry.path() != marked) {
        let _ = if entry.path().is_dir() { std::fs::remove_dir_all(entry.path()) } else { std::fs::remove_file(entry.path()) };
    }
    let _ = std::fs::remove_file(&marked);
    let _ = std::fs::remove_dir(&child.dir);
}

/// the copies a child that never ended left, and the ones cut short.
pub fn sweep(folders: &Folders, recompiled: &Path) {
    let folder = folders.download_play();
    for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(id) = name.strip_suffix(".part").and_then(|id| u64::from_str_radix(id, 16).ok()) {
            let _ = std::fs::remove_dir_all(&path);
            let _ = std::fs::remove_file(Child::of(folders, recompiled, id).code.with_extension("part"));
        } else if let Some(id) = u64::from_str_radix(&name, 16).ok().filter(|&id| folders::is_child(&folders::id(id))) {
            forget(&Child::of(folders, recompiled, id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elf() -> Vec<u8> {
        let mut head = b"\x7FELF".to_vec();
        head.resize(20, 0);
        let machine: u16 = if cfg!(target_arch = "aarch64") { 183 } else { 62 };
        head[18..20].copy_from_slice(&machine.to_le_bytes());
        head.extend([7u8; 1000]);
        head
    }

    /// a host's child copied to one joining nearby, read only, and gone once
    /// forgotten; one not nearby gets nothing.
    #[test]
    fn a_child_is_copied_to_one_nearby_and_goes_after() {
        let dir = std::env::temp_dir().join(format!("dlp-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (host, joiner) = (Folders::new(dir.join("host")), Folders::new(dir.join("joiner")));
        let id = 0x0004_0001_0003_0800;
        let child = Child::of(&host, &host.game("0004000000030800").join("title.so"), id);
        assert_eq!(child.dir, host.root().join("games").join("download-play").join("0004000100030800"));
        std::fs::create_dir_all(child.dir.join("vertex")).unwrap();
        std::fs::create_dir_all(host.roms()).unwrap();
        std::fs::write(&child.code, elf()).unwrap();
        std::fs::write(&child.rom, b"game").unwrap();
        std::fs::write(child.dir.join("vertex").join("vertex.txt"), b"shaders").unwrap();
        std::fs::write(child.dir.join("vertex").join("..hidden"), b"no").unwrap();
        let allowed = Arc::new(Mutex::new(Vec::new()));
        let port = serve(0, id, child.clone(), allowed.clone()).unwrap();
        let at: SocketAddr = ([127, 0, 0, 1], port).into();
        assert_eq!(size(at, id), Err("The host didn't send it"));
        allowed.lock().unwrap().push([127, 0, 0, 1].into());
        assert_eq!(size(at, id + 1), Err("The host has no copy to send"));
        assert_eq!(size(at, id), Ok(1020 + 4 + 7));

        let copy = Child::of(&joiner, &joiner.game("0004000000030800").join("title.so"), id);
        let seen = Mutex::new(0);
        get(at, id, &copy, &|done, _| {
            *seen.lock().unwrap() = done;
            true
        })
        .unwrap();
        assert_eq!(*seen.lock().unwrap(), 1031);
        assert_eq!(std::fs::read(copy.dir.join("vertex").join("vertex.txt")).unwrap(), b"shaders");
        assert_eq!(std::fs::read(&copy.rom).unwrap(), b"game");
        assert!(!copy.dir.join("vertex").join("..hidden").exists() && !copy.dir.join("game.3ds").exists());
        assert!(copy.built() && std::fs::metadata(&copy.code).unwrap().permissions().readonly());

        // the child's log goes to Download Play's saves, its own saves stay
        let data = joiner.saves("0004000100030800");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("log.txt"), b"log").unwrap();
        forget(&child);
        assert!(child.dir.exists() && child.rom.exists(), "a child built here stays");
        ended(&joiner, id, &data, &joiner.game("0004000000030800").join("title.so"));
        assert!(!copy.dir.exists() && !copy.rom.exists() && data.join("log.txt").exists());
        assert_eq!(std::fs::read(joiner.saves("download-play").join("child-log.txt")).unwrap(), b"log");

        // the code apart from the games, as on Android
        let apart = Child::of(&joiner, &joiner.root().join("code").join("0004000000030800.so"), id);
        assert_eq!(get(at, id, &apart, &|_, _| false), Err("Cancelled"));
        assert!(!apart.dir.exists() && !apart.dir.with_extension("part").exists() && !apart.rom.exists());
        get(at, id, &apart, &|_, _| true).unwrap();
        assert!(apart.built() && !apart.dir.join("title.so").exists());
        sweep(&joiner, &joiner.root().join("code").join("0004000000030800.so"));
        assert!(!apart.dir.exists() && !apart.code.exists() && !apart.rom.exists());

        // a ROM there before the copy is kept, and stays when the copy goes
        std::fs::write(&apart.rom, b"mine").unwrap();
        get(at, id, &apart, &|_, _| true).unwrap();
        assert_eq!(std::fs::read(&apart.rom).unwrap(), b"mine");
        forget(&apart);
        assert!(!apart.dir.exists() && !apart.code.exists() && apart.rom.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_holds_only_its_own_names() {
        assert!(fits("title.so") && fits("vertex/vertex.txt") && fits("sysdata/shared_font.bin"));
        assert!(!fits("../title.so") && !fits("vertex/../x") && !fits("data/save.bin") && !fits("vertex/.x") && !fits("/etc/passwd"));
    }
}
