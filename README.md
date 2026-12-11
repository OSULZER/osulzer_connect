# OSULZER Connect

![OSULZER Connect: all your servers in one window](docs/images/hero.png)

English | [Deutsch](README.de.md)

Connect is a tabbed terminal with saved sessions for SSH, SFTP, FTP, remote desktop and local shells.
It transfers files next to the terminal, keeps your passwords in an encrypted vault and gives AI agents
such as Claude Code access to your servers, but only as far as you allow, and every access is written
to a log.

A free tool by [OSULZER](https://www.osulzer.at) for Windows, macOS and Linux.

Everything in detail: the [manual](docs/manual.md).

## Features

- **Sessions in tabs:** SSH, local terminal, WSL, SFTP, FTP and FTPS, remote desktop (RDP, shown in
  the tab), VNC, web addresses, files and folders
- **Session manager** with folders and subfolders, colours, drag and drop, a filter by kind and
  renaming in place
- **File transfer:** local and server files side by side, a transfer queue with several connections,
  pause and resume, and the server's files in the sidebar of an SSH session
- **Password manager:** an encrypted vault with a master password; a connection takes its password
  from it, or you type it when you create the connection
- **Access keys for agents:** Claude Code, Claude Desktop and other MCP clients work with your saved
  FTP, SFTP and SSH servers. Each key has its own servers and rights (read, upload, overwrite, rename,
  delete, change permissions), and every access is written to the log
- **Team connections:** one computer shares session folders (or all sessions) through an encrypted
  file on a network drive or in a cloud folder; the others take them over with a team password and
  stay in sync
- **AI assistant** next to the terminal: it sees the recent output, proposes commands and runs them
  when you agree (any OpenAI-compatible API, Anthropic, or Claude Code)
- **Split view** and a built-in text editor with syntax colours and search
- **New tab in one click:** the "+" offers PowerShell, cmd and every installed WSL system on Windows,
  and the installed shells elsewhere
- Import of servers from FileZilla and from your SSH configuration, backups of sessions, settings and
  the vault, signed automatic updates from GitHub, light and dark theme, English and German

<img src="docs/images/screenshot-terminal.png" width="800" alt="An SSH session in a tab: the terminal on the right, the server's files in the sidebar on the left">

## Install

Download the file for your system from the [latest release](https://github.com/OSULZER/osulzer_connect/releases/latest).
The builds are not code-signed yet.

### Windows

1. Download `OSULZER-Connect-<version>-Setup.exe` and run it. It installs Connect for your user
   account, without administrator rights, with an entry in the Start menu and an uninstaller.
2. Windows SmartScreen may warn that the app is unknown: click **More info** → **Run anyway**.

Without a setup: `osulzer-connect.exe` is the whole program in one file. Put it into a folder of
your choice and start it.

SSH sessions use the OpenSSH client that comes with Windows 10 and 11.

### macOS

1. Download `OSULZER-Connect-<version>.dmg`, open it and drag Connect to **Applications**.
2. The app is not notarized by Apple. On first start right-click it and choose **Open**, or allow it
   under **System Settings → Privacy & Security**.

### Linux

1. Download `osulzer-connect-linux-x86_64` (a single program without a setup), then
   `chmod +x osulzer-connect-linux-x86_64` and start it.
2. It needs GTK 3 and the OpenSSH client (`openssh-client`). Optional: `tigervnc-viewer` for VNC,
   `freerdp3-x11` for remote desktop in its own window instead of the tab.

On Windows and Linux Connect updates itself; on macOS it points you to the download page. Every
update is checked against a signature before it is installed.

## First steps

1. Click **New** in the session list, choose the kind of connection and enter server, user name and
   password. **Save and connect** stores the session and opens it in a tab.
2. The first time a password is saved, Connect asks for a **master password**. It protects the vault;
   without it nobody can read the saved passwords, and it cannot be recovered. If you would rather
   never be asked, choose **never (no master password)** in the password manager: the passwords are
   then always available, but no longer protected.
3. Sort sessions into folders: **Folder** creates one, and sessions can be dragged into another
   folder. A double click opens a session, a second slow click renames it.

<img src="docs/images/screenshot-connection.png" width="800" alt="The window for a new connection: the kinds of connection on the left, server, user name, password and folder on the right">

## Files

SFTP and FTP sessions open a file view with your computer on the left and the server on the right.
Transfers go into a queue, run over several connections and can be paused. An SSH session shows the
same server's files in the sidebar, or terminal and files together with **Both**.

<img src="docs/images/screenshot-files.png" width="800" alt="The file view: local files and server files side by side, below them the transfer queue with an upload in progress">

## Team connections

Under **Settings → Team** one computer shares connections: choose a name for the team, a place for
the team file that everyone reaches, a team password, and either all connections or certain
folders. Connect keeps that file up to date. On the other computers enter the file and the team
password under **Take over team connections**: the team's connections appear in a folder of their
own and are synced at start and every five minutes. They cannot be changed there; your own
connections stay untouched.

The **team password** is shared and only opens the team file; it is typed once on each computer.
The passwords taken over then lie in that computer's own vault, protected by its user's own master
password. Nobody needs anyone else's master password.

Every computer that takes a team over gets the real passwords into its own vault. Share only what
all of them may use.

<img src="docs/images/screenshot-team.png" width="800" alt="The settings area Team: a team name, the team file on a network drive, the folders to share and the warning that every computer gets the real passwords">

## Access for agents

Under **Settings → Agents**, give the key a name and click **New key**. Connect shows the key once,
together with the ready-to-copy setup. Then choose the servers this key may use and what it may do
there.

Claude Code:

```sh
claude mcp add osulzer-connect --env OSULZER_CONNECT_KEY=<key> -- "<path to osulzer-connect>" mcp
```

Other clients (Claude Desktop, Cursor …):

```json
{
  "mcpServers": {
    "osulzer-connect": {
      "command": "<path to osulzer-connect>",
      "args": ["mcp"],
      "env": { "OSULZER_CONNECT_KEY": "<key>" }
    }
  }
}
```

Without MCP, the same key works on the command line: `osulzer-connect ftp --help`.

A key only reaches the servers you gave it, with the rights you gave it. Passwords come from the
vault and are never shown to the agent. While an agent works in the open app you see what it does,
and it asks before it replaces or deletes something, unless you allowed that for good.

<img src="docs/images/screenshot-agents.png" width="800" alt="An agent tab: the agent Claude Code asks to upload a file and replace the existing one, with the buttons Allow, Allow all and Deny">

## Where your data is

Sessions and settings are in `state.json`, the passwords in the encrypted `passwords.vault`:

- Windows: `%APPDATA%\osulzer-connect`
- macOS: `~/Library/Application Support/osulzer-connect`
- Linux: `~/.config/osulzer-connect`

Nothing is sent anywhere, except to the servers you connect to, to GitHub for the update check and,
if you set up the AI assistant, to the AI service you chose.

## Command line

    osulzer-connect --session "<saved session name>"   open a saved session at start
    osulzer-connect --local                             open a local terminal at start
    osulzer-connect --lang en|de                        language for this run
    osulzer-connect --debug                             write the debug log
    osulzer-connect mcp                                 MCP server for agents (needs an access key)
    osulzer-connect ftp --help                          files on saved servers with an access key

## Building

Requirements: Rust (stable). On Linux also:

```sh
sudo apt install build-essential pkg-config libssl-dev libgtk-3-dev libxkbcommon-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libasound2-dev
```

```sh
cargo test
cargo build --release
```

On a Mac `bash macos/build-mac.sh` builds the app and the disk image. The release files are built by
GitHub Actions, see [.github/workflows/release.yml](.github/workflows/release.yml) and
[docs/RELEASING.md](docs/RELEASING.md).

## License

Apache License 2.0 with the **Commons Clause**: you may use (also commercially), modify and share the
software, but you may not sell it or a service whose value derives substantially from it. The name
"OSULZER" and the OSULZER logo are not licensed and may not be used for modified versions. See
[LICENSE](LICENSE) and [NOTICE](NOTICE). Third-party licenses are listed in `THIRD-PARTY-LICENSES.html`
in every release.

---

Made by [OSULZER](https://www.osulzer.at).
