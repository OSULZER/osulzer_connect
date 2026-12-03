# OSULZER Connect: Manual

English | [Deutsch](manual.de.md)

This manual describes what Connect can do and how to set it up. The short version is in the
[overview](../README.md).

## Contents

1. [Install and start](#1-install-and-start)
2. [The window](#2-the-window)
3. [Sessions](#3-sessions)
4. [Terminal](#4-terminal)
5. [Transferring files](#5-transferring-files)
6. [Passwords](#6-passwords)
7. [Team connections](#7-team-connections)
8. [Access for AI agents](#8-access-for-ai-agents)
9. [AI assistant](#9-ai-assistant)
10. [Backup and import](#10-backup-and-import)
11. [Settings](#11-settings)
12. [Updates](#12-updates)
13. [Command line](#13-command-line)
14. [Where your data is](#14-where-your-data-is)

## 1. Install and start

The files are on the [release page](https://github.com/OSULZER/osulzer_connect/releases/latest).

| System | File | Note |
|---|---|---|
| Windows | `OSULZER-Connect-<version>-Setup.exe` | Installs for your user account, without administrator rights, with a Start menu entry and an uninstaller |
| Windows, without a setup | `osulzer-connect.exe` | The whole program in one file |
| macOS | `OSULZER-Connect-<version>.dmg` | Open it and drag Connect to **Applications** |
| Linux | `osulzer-connect-linux-x86_64` | `chmod +x`, then start it; needs GTK 3 and `openssh-client` |

The builds are not code-signed yet. Windows SmartScreen therefore asks at the first start
(**More info** → **Run anyway**), and so does macOS (right-click → **Open**).

## 2. The window

- **On the left** is the session list with folders, a search field and a filter by kind of
  connection.
- **At the top** are the tabs. The **+** to the right of the tabs opens a menu with the local
  terminals of this computer (on Windows PowerShell, cmd and every installed WSL system), the text
  editor and "New connection".
- **In the middle** the active tab shows the terminal, the file view or the remote desktop.
- **Split view:** two or four terminals can be shown side by side.

## 3. Sessions

A session is a saved connection.

**Create one:** click **New** in the session list, choose the kind and enter server, user name and
password. **Save and connect** stores the session and opens it.

| Kind | What for |
|---|---|
| SSH | A terminal on a server; if you like with the server's files in the sidebar |
| SFTP, FTP, FTPS | A file view with local files on the left and server files on the right |
| RDP | Remote desktop inside the tab |
| VNC | The screen of another computer |
| Local terminal, WSL | A shell on your own computer |
| Web address, file, folder | Opens the target with the default program |

**Organise:**

- **Folder** creates a folder; sub-folders come from a folder's context menu.
- Sessions can be dragged into another folder. Ctrl or Shift marks several.
- Folders can have a colour (right-click the folder).

**Use:**

- A double click opens the session.
- A second, slow click on a marked session renames it in place.
- The right click offers run, edit, duplicate, delete and a desktop shortcut.

## 4. Terminal

- **Font size:** **Settings → Terminal** holds the default size for new terminals, with minus, plus
  and a preview. **Ctrl + plus** and **Ctrl + minus** change the size only in the terminal that is
  open.
- **Copy and paste:** "copy on select", "paste with a right click" and a warning before several
  lines are pasted can be switched on and off.
- **Display:** terminal type, cursor shape and the length of the scrollback.
- **Log:** the output of a terminal can be written to files.
- **Full screen:** F11.

## 5. Transferring files

SFTP and FTP sessions open a file view: your computer on the left, the server on the right.

- **Transfer:** drag to the other side, or use the context menu.
- **Queue:** transfers run over several connections at once and can be paused and resumed.
- **Folder history:** each of the two lists remembers the folders it has shown. The mouse's **back**
  and **forward** buttons step through the list under the pointer.
- **Edit:** a server file can be opened in the built-in editor; saving uploads it again.
- **In an SSH session:** the same server's files are in the sidebar, or terminal and files together
  with **Both**.

Limits for speed, simultaneous transfers and what happens with existing files are under
**Settings → Connections**.

## 6. Passwords

Passwords are kept in an encrypted vault (`passwords.vault`), apart from the sessions.

**Master password:** the first time a password is saved, Connect asks for a master password. It
cannot be recovered.

In the **password manager** you choose when it is asked for:

| Choice | Effect |
|---|---|
| at every startup | Connect shows the lock screen at start |
| only when a password is needed | The question comes at the first connection with a saved password |
| never (no master password) | The vault opens by itself; nothing is ever asked |

> **Without a master password the passwords are not protected.** Whoever gets at the computer, at
> the user account or at a copy of `passwords.vault` (also in a backup) can read them.

**More in the password manager:**

- **Save passwords of sessions:** always, never or ask.
- **Credentials:** a user name with a password under a name that several sessions can use.
- **Encrypted backup:** export a copy of the vault file, or import one. The import replaces the
  whole vault.
- **Plain-text CSV:** all passwords readable in a text file, after a warning.

## 7. Team connections

One computer shares connections, the others take them over and stay up to date. All it needs is a
place everyone reaches: a network drive or a cloud folder.

### Sharing

**Settings → Team → Share connections:**

1. **Team name:** the name of the folder at your colleagues.
2. **Team file:** where the file goes (ending `.octeam`).
3. **What is shared:** all connections, or only chosen folders with their sub-folders.
4. **Team password:** a password of its own for the team, at least eight characters.
5. **Share.**

From then on Connect writes the file anew whenever the shared connections or their passwords change.

### Taking over

**Settings → Team → Take over team connections:** enter the team file and the team password, then
**Take over**.

- The connections appear in a folder named after the team and carry a sign.
- They are synced at start, every five minutes and with **Sync now**.
- Team connections cannot be edited, renamed, deleted or moved here. **Duplicate** makes a copy of
  your own.
- Your own connections and passwords are not touched.
- If the place cannot be reached, the state taken over last stays.
- A computer can take over several teams.

### The passwords

| Password | Who knows it | What for |
|---|---|---|
| Team password | everyone in the team | Decrypts the team file; typed once |
| Master password | only the user of that computer | Protects the user's own vault, where the passwords taken over are kept |

> **Every computer that takes a team over gets the real passwords.** Whoever knows the team password
> and gets at the team file can read all shared passwords. Share only what all of them may use.

When the sharing computer drops a server, the connection and its password disappear at the others,
unless a connection of their own uses the same login. **Stop sharing** stops writing; what
colleagues took over already stays with them until they remove the team.

Sharing and taking over need the password vault to be open.

## 8. Access for AI agents

Claude Code, Claude Desktop and other MCP clients can work with your saved FTP, SFTP and SSH servers
without seeing the passwords.

1. Under **Settings → AI & agents**, give the key a name and choose **New key**. Connect shows the
   key once, together with the ready-to-copy setup.
2. Choose the servers this key may use, and the rights: read, upload, overwrite, rename, delete,
   change permissions.

Setup for Claude Code:

```sh
claude mcp add osulzer-connect --env OSULZER_CONNECT_KEY=<key> -- "<path to osulzer-connect>" mcp
```

The configuration for other clients is in the [overview](../README.md#access-for-agents). Without
MCP the same key works on the command line: `osulzer-connect ftp --help`.

Every access is written to the log. While an agent works in the open app you see what it does, and
it asks before it replaces or deletes something, unless you allowed that for good.

## 9. AI assistant

The assistant next to the terminal sees the recent output, proposes commands and runs them when you
agree. Set it up under **Settings → AI & agents**: an OpenAI-compatible API, the Anthropic API,
Claude Code or a local model. The API key can be saved in the vault.

What the assistant sees goes to the AI service you chose.

## 10. Backup and import

**Backup** (**Settings → Security**): a backup is a folder with `state.json` (sessions, folders,
settings) and `passwords.vault` (the encrypted vault). If you like, Connect makes one every time it
closes and keeps the chosen number. To restore, copy both files into the settings folder.

**Import:** the **Sessions** menu takes over servers from FileZilla and hosts from `~/.ssh/config`.

For several computers with the same connections, use [team connections](#7-team-connections), not
the backup.

## 11. Settings

The settings have a list of areas on the left and a search field at the top that looks through all
areas.

| Area | Contents |
|---|---|
| General | Language, updates, local terminals |
| Appearance | Light or dark theme, what the window shows |
| Terminal | Font size with a preview, input, display, log |
| Connections | SSH and file transfer |
| Security | Passwords and backups |
| AI & agents | The assistant and the access keys |
| Team | Sharing connections and taking them over |

## 12. Updates

Connect asks GitHub once a day for a new version. On Windows and Linux it replaces itself; on macOS
it points you to the download page. Every file is checked against a signature before it is
installed. The check can be switched off under **Settings → General**.

## 13. Command line

    osulzer-connect --session "<saved session name>"   open a saved session at start
    osulzer-connect --local                             open a local terminal at start
    osulzer-connect --lang en|de                        language for this run
    osulzer-connect --debug                             write the debug log
    osulzer-connect mcp                                 MCP server for agents (needs an access key)
    osulzer-connect ftp --help                          files on saved servers with an access key

## 14. Where your data is

| System | Folder |
|---|---|
| Windows | `%APPDATA%\osulzer-connect` |
| macOS | `~/Library/Application Support/osulzer-connect` |
| Linux | `~/.config/osulzer-connect` |

It holds `state.json` (sessions and settings) and `passwords.vault` (the passwords). Nothing is sent
anywhere, except to the servers you connect to, to GitHub for the update check and, if you set up
the AI assistant, to the AI service you chose.
