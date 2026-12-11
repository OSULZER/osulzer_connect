//! OSULZER Connect: a tabbed terminal with saved sessions (SSH, RDP, VNC,
//! FTP, SFTP, local shell), an SSH file browser, tunnels, macros and network tools.
//!
//! Options:
//!   --screenshot <file.png>   start, draw about 120 frames, save the window as PNG and exit
//!   --session <name>          open a saved session at start
//!   --debug                   write the debug log
//!   ctl <command> ...         control the running app from the command line
//!   mcp                       MCP server (stdio) for agents such as Claude Code
//!   ftp <command> ...         files on saved servers with an access key (see `ftp --help`)

// The released Windows program is a window program: no console window opens beside it. The
// development build keeps its console for what it prints.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ai;
mod app;
mod connui;
mod console;
mod control;
mod debuglog;
mod diag;
mod editor;
mod homeart;
mod backup;
mod ftp;
mod import;
mod importui;
mod keys;
mod marks;
mod monitor;
mod session;
mod sound;
mod settingsui;
mod sshlogin;
mod agent;
mod agentui;
mod store;
mod team;
mod teamui;
mod term;
mod theme;
mod pwui;
mod rdp;
mod remote;
mod vault;
mod ui;
mod update;
mod updateui;
mod i18n;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    // started with arguments from a console: what the command line modes print goes there
    if args.len() > 1 {
        console::attach_to_parent();
    }
    // Command line remote control and the MCP server talk to the running app; no window.
    match args.get(1).map(|s| s.as_str()) {
        Some("ctl") => std::process::exit(control::cli(&args[2..])),
        Some("mcp") => std::process::exit(control::mcp()),
        Some("ftp") => std::process::exit(agent::cli::run(&args[2..])),
        Some("rdp-probe") => std::process::exit(rdp::probe::run(&args[2..])),
        _ => {}
    }
    let mut screenshot: Option<std::path::PathBuf> = None;
    let mut open: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--screenshot" if i + 1 < args.len() => {
                screenshot = Some(std::path::PathBuf::from(&args[i + 1]));
                i += 1;
            }
            "--session" if i + 1 < args.len() => {
                open = Some(args[i + 1].clone());
                i += 1;
            }
            "--local" => open = Some("__local__".into()),
            // Checking aid: the UI language for this run only.
            "--lang" if i + 1 < args.len() => {
                // SAFETY: set before any other thread starts.
                unsafe { std::env::set_var("OSULZER_CONNECT_LANG", &args[i + 1]) };
                i += 1;
            }
            "--debug" => debuglog::set_enabled(true),
            "--help" | "-h" => {
                println!("osulzer-connect [--session <name>] [--lang en|de] [--screenshot <file.png>]");
                return Ok(());
            }
            _ => {}
        }
        i += 1;
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("OSULZER Connect")
        .with_inner_size([1123.0, 768.0])
        .with_min_inner_size([676.0, 360.0])
        .with_app_id("osulzer-connect")
        .with_icon(std::sync::Arc::new(crate::theme::app_icon()));
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions { viewport, ..Default::default() };
    #[cfg(target_os = "macos")]
    if screenshot.is_some() {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        options.event_loop_builder = Some(Box::new(|b| {
            b.with_activate_ignoring_other_apps(false);
        }));
    }
    options.run_and_return = true;
    eframe::run_native("OSULZER Connect", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, screenshot, open)))))
}
