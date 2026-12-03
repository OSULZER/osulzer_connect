//! `osulzer-connect rdp-probe <host[:port]> <user> <out.png>`: one connection to check that RDP works
//! (risk check before the tab is built). The password is read from the console; it is only sent
//! to the server.

use super::driver::{start, RdpConfig, RdpEvent, RdpInput};
use std::io::{BufRead as _, Write as _};
use std::time::{Duration, Instant};

pub fn run(args: &[String]) -> i32 {
    let (Some(target), Some(user), Some(out)) = (args.first(), args.get(1), args.get(2)) else {
        eprintln!("rdp-probe <host[:port]> <user> <out.png>"); // i18n-ok
        return 2;
    };
    let (host, port) = match target.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), p.parse().unwrap_or(3389)),
        _ => (target.clone(), 3389),
    };
    let (user, domain) = super::map::split_user(user);
    print!("Password (visible while typing): "); // i18n-ok
    let _ = std::io::stdout().flush();
    let mut password = String::new();
    let _ = std::io::stdin().lock().read_line(&mut password);
    let password = password.trim_end_matches(['\r', '\n']).to_string();
    let h = start(RdpConfig { host, port, user, domain, password, size: (1280, 800), scale: 100 }, None, || {});
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut connected = false;
    while Instant::now() < deadline {
        match h.events.recv_timeout(Duration::from_millis(200)) {
            Ok(RdpEvent::AskCert { fingerprint, subject }) => {
                println!("certificate: {subject}\n  SHA-256 {fingerprint}\n  (accepted for this check)"); // i18n-ok
                let _ = h.input.send(RdpInput::TrustAnswer(true));
            }
            Ok(RdpEvent::Connected { width, height }) => {
                println!("connected {width}x{height}"); // i18n-ok
                connected = true;
            }
            Ok(RdpEvent::Failed(e)) => {
                println!("failed: {e:?}"); // i18n-ok
                return 1;
            }
            Ok(RdpEvent::Closed) => {
                println!("closed by the server"); // i18n-ok
                return 1;
            }
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return 1,
        }
        if connected {
            // wait for a picture with something on it (the first updates can be black)
            let fr = h.frame.lock().unwrap_or_else(|e| e.into_inner());
            let lit = fr.rgba.chunks_exact(4).filter(|p| p[0] > 16 || p[1] > 16 || p[2] > 16).count();
            if fr.dirty != crate::rdp::driver::Dirty::Clean && lit > fr.rgba.len() / 40 {
                let img = image::RgbaImage::from_raw(fr.width as u32, fr.height as u32, fr.rgba.clone());
                drop(fr);
                match img.map(|i| i.save(out)) {
                    Some(Ok(())) => println!("picture saved: {out}"), // i18n-ok
                    _ => println!("could not save the picture"), // i18n-ok
                }
                let _ = h.input.send(RdpInput::Close);
                std::thread::sleep(Duration::from_secs(1));
                return 0;
            }
        }
    }
    println!("no picture within 60 s"); // i18n-ok
    let _ = h.input.send(RdpInput::Close);
    1
}
